//! simply_versioned rows for `Assignment` (`simply_versioned keep: 5,
//! versioned_associations: [:attachment_associations]`) and
//! `AssignmentOverride` (`keep: 10`).
//!
//! A version's yaml is `attributes.except(*exclude).to_yaml` plus the
//! versioned associations: every column in table order, then the virtual
//! `lti_resource_link_*` / `line_item_*` attributes, then
//! `attachment_associations`. Times are `ActiveSupport::TimeWithZone`s
//! sharing one `Etc/UTC` zone. Attributes the saving code touched before it
//! loaded the rest come first (`leading`).

use canvas_core::yaml::{self, Date as YamlDate, RubyValue as R, Time as YamlTime, Value as Yaml};
use chrono::{Datelike, NaiveDate, NaiveDateTime, Timelike};
use sqlx::{PgPool, Postgres, Transaction};

/// The `versions` partition Rails inserts into: canvas_partman's
/// `infer_partition_table_name` with `partitioning_field = versionable_id`
/// and `partition_size = 5_000_000` (config/initializers/simply_versioned.rb).
/// Reads may keep using `versions`, which the partitions inherit.
pub fn versions_table(versionable_id: i64) -> String {
    format!("versions_{}", versionable_id / 5_000_000)
}

/// `simply_versioned_options[:keep]` for assignments.
pub const KEEP: i32 = 5;

/// Virtual attributes `Assignment#attributes` lists after the columns.
const VIRTUAL_NIL_ATTRS: &[&str] = &[
    "lti_resource_link_custom_params",
    "lti_resource_link_lookup_uuid",
    "lti_resource_link_url",
    "lti_resource_link_title",
    "line_item_resource_id",
    "line_item_tag",
];

/// Database or ActiveRecord column decoding failure.
#[derive(Debug)]
pub enum VersionError {
    Db(sqlx::Error),
    Unsupported(ColumnError),
}

/// Keep the value for ActiveRecord's SerializationTypeMismatch message.
/// Database-only callers can still use this as a protocol error string.
#[derive(Debug)]
pub enum ColumnError {
    Yaml(yaml::Error),
    Mismatch { column: &'static str, expected: &'static str, value: Yaml },
}

impl From<ColumnError> for String {
    fn from(error: ColumnError) -> Self {
        match error {
            ColumnError::Yaml(e) => e.to_string(),
            ColumnError::Mismatch { column, expected, .. } => format!("{column} is not a {expected}"),
        }
    }
}

impl From<yaml::Error> for VersionError {
    fn from(error: yaml::Error) -> Self {
        Self::Unsupported(ColumnError::Yaml(error))
    }
}

impl From<sqlx::Error> for VersionError {
    fn from(e: sqlx::Error) -> Self {
        VersionError::Db(e)
    }
}

/// A row's attributes, in column order, as Ruby would load them.
#[derive(Clone, Debug)]
pub struct RowAttrs {
    pub id: i64,
    table: &'static str,
    attrs: Vec<(String, Yaml)>,
    /// A `serialize`d column written out as its stored yaml (`quiz_data`):
    /// Psych re-dumps the loaded objects as they were stored, anchors first.
    raw: Option<RawColumn>,
    /// `versioned_associations: [:attachment_associations]`, each row's
    /// `slice(*AttachmentAssociation.versioned_fields)`.
    associations: Option<Vec<Vec<(String, Yaml)>>>,
    /// `(from, to)`: the save assigned `to` the same time object as `from`,
    /// which Psych anchors and aliases.
    same_time: Option<(&'static str, &'static str)>,
    /// `Time.zone` when it isn't UTC: its tzinfo name and each time's local
    /// wall clock (`TimeWithZone#time`).
    zone: Option<(String, Vec<(YamlTime, YamlTime)>)>,
    /// Virtual attributes a save assigned (`lti_resource_link_custom_params`).
    virtuals: Vec<(String, Yaml)>,
}

#[derive(Clone, Debug, PartialEq)]
struct RawColumn {
    name: String,
    body: String,
    anchors: u32,
}

/// `serialize :col` yaml as it sits under `col:` in an enclosing document.
fn raw_column(name: &str, stored: &str) -> Option<RawColumn> {
    let anchors = stored
        .split(|c: char| c == ' ' || c == '\n')
        .filter_map(|w| w.strip_prefix('&')?.parse::<u32>().ok())
        .max()
        .unwrap_or(0);
    // `--- value` on one line stays inline; a block sequence sits under the
    // key unindented. Anything else (a block mapping) isn't spliced here.
    let body = if let Some(rest) = stored.strip_prefix("---\n") {
        if !rest.starts_with("- ") || rest.lines().any(|l| !l.starts_with("- ") && !l.starts_with("  ")) {
            return None;
        }
        format!("\n{rest}")
    } else {
        let v = stored.strip_prefix("--- ")?;
        if v.trim_end().contains('\n') {
            return None;
        }
        format!(" {v}")
    };
    Some(RawColumn { name: name.to_string(), body, anchors })
}

/// An `assignments` row.
pub type AssignmentAttrs = RowAttrs;

impl RowAttrs {
    /// Ordered ActiveRecord attributes, before version-specific associations.
    pub fn into_attributes(self) -> Vec<(String, Yaml)> {
        self.attrs
    }

    /// The save assigned `to` the very time object it assigned `from`
    /// (`submitted_at = assessed_at`); they alias in the yaml when equal.
    pub fn alias_time(&mut self, from: &'static str, to: &'static str) {
        self.same_time = Some((from, to));
    }

    /// Write times as `TimeWithZone`s in `zone` (a tzinfo name), `to_local`
    /// giving each UTC time's wall clock there.
    pub fn in_zone(&mut self, zone: &str, to_local: impl Fn(NaiveDateTime) -> NaiveDateTime) {
        let locals = self
            .attrs
            .iter()
            .filter_map(|(_, v)| match v {
                Yaml::Time(t) => {
                    let clock = crate::civil_date::WideTime::clock_year(t.year.into());
                    let utc = NaiveDate::from_ymd_opt(clock, t.month.into(), t.day.into())?
                        .and_hms_nano_opt(u32::from(t.hour), u32::from(t.min), u32::from(t.sec), t.nsec)?;
                    let Yaml::Time(mut local) = yaml_time(to_local(utc)) else { return None };
                    local.year += t.year - utc.year();
                    Some((*t, local))
                }
                _ => None,
            })
            .collect();
        self.zone = Some((zone.to_string(), locals));
    }

    /// Replace one attribute (the value a save assigned).
    pub fn set(&mut self, name: &str, value: Yaml) {
        if let Some(slot) = self.attrs.iter_mut().find(|(k, _)| k == name) {
            slot.1 = value;
        } else if self.table == "assignments" && VIRTUAL_NIL_ATTRS.contains(&name) {
            self.virtuals.retain(|(k, _)| k != name);
            self.virtuals.push((name.to_string(), value));
        }
    }

    pub fn get(&self, name: &str) -> Option<&Yaml> {
        self.attrs.iter().find(|(k, _)| k == name).map(|(_, v)| v)
    }

    /// Whether a save changed anything worth a version (`changes - updated_at`).
    pub fn same_except_updated_at(&self, other: &RowAttrs) -> bool {
        self.raw == other.raw
            && self.attrs.len() == other.attrs.len()
            && self.attrs.iter().zip(other.attrs.iter()).all(|((k, a), (_, b))| k == "updated_at" || a == b)
    }

    /// The version yaml, with `leading` attributes first.
    pub fn version_yaml(&self, leading: &[&str]) -> String {
        self.yaml(leading, false)
    }

    /// A new record's version yaml: `created_at` and `updated_at` were set
    /// from one `Time`, which Psych writes once and aliases.
    pub fn new_record_version_yaml(&self) -> String {
        self.yaml(&[], true)
    }

    fn yaml(&self, leading: &[&str], shared_timestamps: bool) -> String {
        let mut entries: Vec<(String, Yaml)> = self.attrs.clone();
        let mut ordered = Vec::with_capacity(entries.len() + VIRTUAL_NIL_ATTRS.len() + 1);
        for name in leading {
            if let Some(i) = entries.iter().position(|(k, _)| k == name) {
                ordered.push(entries.remove(i));
            }
        }
        ordered.extend(entries);
        if self.table == "assignments" {
            for name in VIRTUAL_NIL_ATTRS {
                let v = self.virtuals.iter().find(|(k, _)| k == name).map_or(Yaml::Nil, |(_, v)| v.clone());
                ordered.push(((*name).to_string(), v));
            }
        }
        let shared = shared_timestamps
            && matches!((self.get("created_at"), self.get("updated_at")), (Some(Yaml::Time(a)), Some(Yaml::Time(b))) if a == b);

        let mut z = Zones { next_anchor: self.raw.as_ref().map_or(0, |r| r.anchors), zone: None, utc: None, named: self.zone.as_ref() };
        let same_time = self.same_time.filter(|(from, to)| {
            matches!((self.get(from), self.get(to)), (Some(Yaml::Time(a)), Some(Yaml::Time(b))) if a == b)
        });
        let mut shared_object: Option<u32> = None;
        let mut out: Vec<(R, R)> = ordered
            .into_iter()
            .map(|(k, v)| {
                let v = match v {
                    Yaml::Time(_) if same_time.is_some_and(|(_, to)| to == k) && shared_object.is_some() => {
                        R::Alias(shared_object.unwrap_or_default())
                    }
                    Yaml::Time(t) if same_time.is_some_and(|(from, _)| from == k) => {
                        z.next_anchor += 1;
                        let a = z.next_anchor;
                        shared_object = Some(a);
                        R::Anchor(a, Box::new(z.time_with_zone(R::Time(t), t)))
                    }
                    Yaml::Time(t) => {
                        let utc = match (shared, k.as_str(), z.utc) {
                            (true, "created_at", _) => {
                                z.next_anchor += 1;
                                z.utc = Some(z.next_anchor);
                                R::Anchor(z.next_anchor, Box::new(R::Time(t)))
                            }
                            (true, "updated_at", Some(a)) => R::Alias(a),
                            _ => R::Time(t),
                        };
                        z.time_with_zone(utc, t)
                    }
                    other => R::from(other),
                };
                (R::Str(k), v)
            })
            .collect();
        if let Some(assocs) = &self.associations {
            // `assoc.slice(*versioned_fields)`: HashWithIndifferentAccess rows
            let rows = assocs
                .iter()
                .map(|row| {
                    R::HashWithIndifferentAccess(
                        row.iter()
                            .map(|(k, v)| {
                                let v = match v {
                                    Yaml::Time(t) => z.time_with_zone(R::Time(*t), *t),
                                    other => R::from(other.clone()),
                                };
                                (R::Str(k.clone()), v)
                            })
                            .collect(),
                    )
                })
                .collect();
            out.push((R::Str("attachment_associations".into()), R::Array(rows)));
        }
        let text = yaml::encode_ruby(&R::Hash(out));
        match &self.raw {
            Some(r) => text.replacen(&format!("\n{}: {RAW_SENTINEL}\n", r.name), &format!("\n{}:{}", r.name, r.body), 1),
            None => text,
        }
    }
}

/// StreamItem#generate_data dumps the row and its virtual attributes
/// using the same TimeWithZone objects as simply_versioned.
pub fn stream_item_yaml(
    attrs: Vec<(String, Yaml)>, zone: &str, to_local: impl Fn(NaiveDateTime) -> NaiveDateTime,
) -> String {
    let mut row = RowAttrs {
        id: 0, table: "stream_items", attrs, raw: None, associations: None,
        same_time: None, zone: None, virtuals: vec![],
    };
    row.in_zone(zone, to_local);
    row.version_yaml(&[])
}

/// Psych anchors, numbered in the order it meets repeated objects: every
/// time shares `Time.zone`.
struct Zones<'a> {
    next_anchor: u32,
    zone: Option<u32>,
    utc: Option<u32>,
    named: Option<&'a (String, Vec<(YamlTime, YamlTime)>)>,
}

impl Zones<'_> {
    fn time_with_zone(&mut self, utc: R, t: YamlTime) -> R {
        let name = self.named.map_or("Etc/UTC", |(n, _)| n.as_str()).to_string();
        let local = self.named.and_then(|(_, l)| l.iter().find(|(u, _)| *u == t).map(|(_, l)| *l)).unwrap_or(t);
        let zone = match self.zone {
            Some(a) => R::Alias(a),
            None => {
                self.next_anchor += 1;
                self.zone = Some(self.next_anchor);
                R::Anchor(
                    self.next_anchor,
                    Box::new(R::Object {
                        class: "ActiveSupport::TimeZone".into(),
                        ivars: vec![(R::Str("name".into()), R::Str(name))],
                    }),
                )
            }
        };
        R::Object {
            class: "ActiveSupport::TimeWithZone".into(),
            ivars: vec![
                (R::Str("utc".into()), utc),
                (R::Str("zone".into()), zone),
                (R::Str("time".into()), R::Time(local)),
            ],
        }
    }
}

const RAW_SENTINEL: &str = "RAW_COLUMN_SENTINEL";

/// The `attachment_associations` `context_type` of a model that versions them.
fn attachment_context(table: &str) -> Option<&'static str> {
    match table {
        "assignments" => Some("Assignment"),
        "quizzes" => Some("Quizzes::Quiz"),
        _ => None,
    }
}

/// A Ruby `Time` for a UTC timestamp.
pub fn yaml_time(t: NaiveDateTime) -> Yaml {
    Yaml::Time(YamlTime {
        year: t.year(),
        month: t.month() as u8,
        day: t.day() as u8,
        hour: t.hour() as u8,
        min: t.minute() as u8,
        sec: t.second() as u8,
        nsec: t.nanosecond(),
        utc: true,
        utc_offset: 0,
    })
}

/// A `serialize :col, type: Array|Hash` column: blank is the empty value.
fn serialized(column: &'static str, raw: Option<&str>, want_hash: bool) -> Result<Yaml, VersionError> {
    let value = match raw.filter(|s| !s.trim().is_empty()) {
        Some(s) => yaml::decode(s)?,
        None => Yaml::Nil,
    };
    match value {
        Yaml::Nil => Ok(if want_hash { Yaml::Hash(vec![]) } else { Yaml::Array(vec![]) }),
        Yaml::Hash(_) | Yaml::HashWithIndifferentAccess(_) if want_hash => Ok(value),
        Yaml::Array(_) if !want_hash => Ok(value),
        _ => Err(VersionError::Unsupported(ColumnError::Mismatch {
            column, expected: if want_hash { "Hash" } else { "Array" }, value,
        })),
    }
}

/// Load an assignment and its versioned attachment associations.
pub async fn load_attrs(pool: &PgPool, assignment_id: i64) -> Result<AssignmentAttrs, VersionError> {
    load_row_attrs(&mut *pool.acquire().await?, "assignments", assignment_id).await
}

/// [`load_attrs`] for an `assignment_overrides` row.
pub async fn load_override_attrs(pool: &PgPool, override_id: i64) -> Result<RowAttrs, VersionError> {
    load_row_attrs(&mut *pool.acquire().await?, "assignment_overrides", override_id).await
}

/// Any table's row as Ruby would load it, for a `simply_versioned` model
/// whose columns are all plain types.
pub async fn load_table_attrs(pool: &PgPool, table: &'static str, id: i64) -> Result<RowAttrs, VersionError> {
    load_row_attrs(&mut *pool.acquire().await?, table, id).await
}

/// Read the values being versioned on the connection that saved them.
pub(crate) async fn load_row_attrs(
    conn: &mut sqlx::PgConnection,
    table: &'static str,
    id: i64,
) -> Result<RowAttrs, VersionError> {
    let assignment_id = id;
    let is_assignment = table == "assignments";
    let context_type = attachment_context(table).unwrap_or("");
    let cols: Vec<(String, String)> = sqlx::query_as(
        "SELECT column_name::text, udt_name::text FROM information_schema.columns \
         WHERE table_schema = current_schema() AND table_name = $1 ORDER BY ordinal_position",
    )
    .bind(table)
    .fetch_all(&mut *conn)
    .await?;
    if cols.is_empty() {
        return Err(sqlx::Error::Protocol(format!("no columns for {table}")).into());
    }
    // PostgreSQL's array text format quotes and escapes delimiters and
    // distinguishes NULL from "NULL". Let PostgreSQL encode those as JSON
    // flow sequences instead of splitting a comma-delimited string.
    let list = cols.iter().map(|(c, udt)| {
        if udt == "_varchar" {
            format!("array_to_json(a.\"{c}\")::text")
        } else {
            format!("a.\"{c}\"::text")
        }
    }).collect::<Vec<_>>().join(", ");
    let row: Option<(Vec<Option<String>>, bool)> = sqlx::query_as(&format!(
        "SELECT ARRAY[{list}]::text[], \
           EXISTS(SELECT 1 FROM attachment_associations aa WHERE aa.context_type = $2 AND aa.context_id = a.id) \
         FROM {table} a WHERE a.id = $1"
    ))
    .bind(assignment_id)
    .bind(context_type)
    .fetch_optional(&mut *conn)
    .await?;
    let Some((values, has_associations)) = row else {
        return Err(sqlx::Error::RowNotFound.into());
    };
    if values.len() != cols.len() {
        return Err(sqlx::Error::Protocol(format!("column count changed for {table}")).into());
    }
    let bad = |reason: &'static str| VersionError::Db(sqlx::Error::Decode(reason.into()));
    let mut attrs = Vec::with_capacity(cols.len());
    let mut raw = None;
    for ((name, udt), v) in cols.iter().zip(values.iter()) {
        let y = match (name.as_str(), udt.as_str(), v.as_deref()) {
            ("allowed_extensions", _, v) if is_assignment => serialized("allowed_extensions", v, false)?,
            ("turnitin_settings", _, v) if is_assignment => serialized("turnitin_settings", v, true)?,
            ("integration_data", _, v) if is_assignment => serialized("integration_data", v, true)?,
            (_, _, None) => Yaml::Nil,
            // `Quizzes::Quiz` `serialize :quiz_data`
            ("quiz_data", _, Some(s)) if table == "quizzes" => {
                if let Some(column) = raw_column(name, s) {
                    raw = Some(column);
                    Yaml::Str(RAW_SENTINEL.into())
                } else {
                    yaml::decode(s)?
                }
            }
            (_, "jsonb" | "_varchar", Some(s)) => yaml::decode(s)?,
            // Rubric and RubricAssessment serialize :data
            ("data", _, Some(s)) if matches!(table, "rubrics" | "rubric_assessments") => {
                yaml::decode(s)?
            }
            (_, "timestamp", Some(s)) => {
                let dt = crate::civil_date::WideTime::from_pg_text(s).ok_or_else(|| bad("assignment version timestamp"))?;
                let mut value = yaml_time(dt.representative);
                if let Yaml::Time(ref mut t) = value {
                    t.year = dt.year as i32;
                }
                value
            }
            (_, "date", Some(s)) => {
                let d = crate::civil_date::CivilDate::from_pg_text(s).ok_or_else(|| bad("assignment version date"))?;
                Yaml::Date(YamlDate { year: d.year(), month: d.month() as u8, day: d.day() as u8 })
            }
            (_, "float8", Some(s)) => Yaml::Float(s.parse().map_err(|_| bad("assignment version float"))?),
            (_, "int8" | "int4", Some(s)) => Yaml::Int(s.parse().map_err(|_| bad("assignment version int"))?),
            (_, "bool", Some(s)) => Yaml::Bool(s == "true"),
            (_, "uuid", Some(s)) if table == "collaborations" => Yaml::Str(s.to_string()),
            (_, "varchar" | "text", Some(s)) => Yaml::Str(s.to_string()),
            _ => return Err(bad("assignment version column type")),
        };
        attrs.push((name.clone(), y));
    }
    let associations = match context_type {
        "" => None,
        _ if !has_associations => Some(vec![]),
        _ => Some(attachment_association_rows(conn, context_type, assignment_id).await?),
    };
    Ok(RowAttrs { id: assignment_id, table, attrs, raw, associations, same_time: None, zone: None, virtuals: Vec::new() })
}

/// `capture_associations_for_version(:attachment_associations)`: each of the
/// model's rows, `slice(*AttachmentAssociation.versioned_fields)`, in the order
/// Postgres returns them (Rails' association load has no `ORDER BY`).
pub async fn attachment_association_rows<'e, E>(
    exec: E,
    context_type: &str,
    id: i64,
) -> Result<Vec<Vec<(String, Yaml)>>, sqlx::Error>
where
    E: sqlx::Executor<'e, Database = Postgres>,
{
    let rows: Vec<(Option<i64>, Option<String>, Option<i64>, Option<String>, Option<NaiveDateTime>, Option<i64>, Option<i64>)> =
        sqlx::query_as(
            "SELECT attachment_id, context_concern, context_id, context_type, created_at, root_account_id, user_id \
             FROM attachment_associations WHERE context_type = $1 AND context_id = $2",
        )
        .bind(context_type)
        .bind(id)
        .fetch_all(exec)
        .await?;
    let int = |v: Option<i64>| v.map_or(Yaml::Nil, Yaml::Int);
    let text = |v: Option<String>| v.map_or(Yaml::Nil, Yaml::Str);
    Ok(rows
        .into_iter()
        .map(|(a, cc, ci, ct, at, ra, u)| {
            vec![
                ("attachment_id".to_string(), int(a)),
                ("context_concern".to_string(), text(cc)),
                ("context_id".to_string(), int(ci)),
                ("context_type".to_string(), text(ct)),
                ("created_at".to_string(), at.map_or(Yaml::Nil, yaml_time)),
                ("root_account_id".to_string(), int(ra)),
                ("user_id".to_string(), int(u)),
            ]
        })
        .collect())
}

impl RowAttrs {
    /// A row the caller already holds, its attributes in column order (minus the
    /// model's `exclude`s), with its `versioned_associations` rows if it has any.
    pub fn from_parts(
        table: &'static str,
        id: i64,
        attrs: Vec<(String, Yaml)>,
        associations: Option<Vec<Vec<(String, Yaml)>>>,
    ) -> Self {
        RowAttrs { id, table, attrs, raw: None, associations, same_time: None, zone: None, virtuals: Vec::new() }
    }
}

/// `simply_versioned keep: 10` for assignment overrides.
pub const OVERRIDE_KEEP: i32 = 10;

/// `versions.create(yaml:)`, then `clean_old_versions(KEEP)`.
pub async fn insert_version(
    tx: &mut Transaction<'_, Postgres>,
    assignment_id: i64,
    yaml_body: &str,
    now: NaiveDateTime,
) -> Result<i32, sqlx::Error> {
    insert_typed_version(tx, "Assignment", assignment_id, yaml_body, KEEP, now).await
}

/// [`insert_version`] for any `versionable_type` with its `keep`.
pub async fn insert_typed_version(
    tx: &mut Transaction<'_, Postgres>,
    versionable_type: &str,
    id: i64,
    yaml_body: &str,
    keep: i32,
    now: NaiveDateTime,
) -> Result<i32, sqlx::Error> {
    let assignment_id = id;
    let number: i32 = sqlx::query_scalar(
        &format!(
        "INSERT INTO public.{table} (versionable_id, versionable_type, number, yaml, created_at) \
         VALUES ($1, $4, \
                 COALESCE((SELECT MAX(number) FROM public.versions \
                           WHERE versionable_type = $4 AND versionable_id = $1), 0) + 1, $2, $3) \
         RETURNING number",
        table = crate::assignment_versions::versions_table(assignment_id),
    ),
    )
    .bind(assignment_id)
    .bind(yaml_body)
    .bind(now)
    .bind(versionable_type)
    .fetch_one(&mut **tx)
    .await?;
    sqlx::query("DELETE FROM public.versions WHERE versionable_type = $3 AND versionable_id = $1 AND number <= $2")
        .bind(assignment_id)
        .bind(number - keep)
        .bind(versionable_type)
        .execute(&mut **tx)
        .await?;
    Ok(number)
}

/// [`insert_version`] outside a caller's transaction.
pub async fn insert_version_now(pool: &PgPool, assignment_id: i64, yaml_body: &str, now: NaiveDateTime) -> Result<i32, sqlx::Error> {
    let mut tx = pool.begin().await?;
    let n = insert_version(&mut tx, assignment_id, yaml_body, now).await?;
    tx.commit().await?;
    Ok(n)
}

/// The current version number (`versions.maximum(:number)`), 0 for none.
pub async fn max_version_number(pool: &PgPool, versionable_type: &str, id: i64) -> Result<i32, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT COALESCE(MAX(number), 0)::int FROM public.versions WHERE versionable_type = $1 AND versionable_id = $2",
    )
    .bind(versionable_type)
    .bind(id)
    .fetch_one(pool)
    .await
}

/// `(id, updated_at)` of an assignment's overrides, to tell which a save touched.
pub async fn override_stamps(pool: &PgPool, assignment_id: i64) -> Result<Vec<(i64, Option<NaiveDateTime>)>, sqlx::Error> {
    sqlx::query_as("SELECT id, updated_at FROM public.assignment_overrides WHERE assignment_id = $1 ORDER BY id")
        .bind(assignment_id)
        .fetch_all(pool)
        .await
}

/// [`override_stamps`] for a discussion topic's own (ungraded) overrides.
pub async fn topic_override_stamps(pool: &PgPool, topic_id: i64) -> Result<Vec<(i64, Option<NaiveDateTime>)>, sqlx::Error> {
    sqlx::query_as("SELECT id, updated_at FROM public.assignment_overrides WHERE discussion_topic_id = $1 ORDER BY id")
        .bind(topic_id)
        .fetch_all(pool)
        .await
}
