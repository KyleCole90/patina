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

/// Why a row can't be versioned here (the caller falls back to Rails).
#[derive(Debug)]
pub enum VersionError {
    Db(sqlx::Error),
    Unsupported(&'static str),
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
}

/// An `assignments` row.
pub type AssignmentAttrs = RowAttrs;

impl RowAttrs {
    /// Replace one attribute (the value a save assigned).
    pub fn set(&mut self, name: &str, value: Yaml) {
        if let Some(slot) = self.attrs.iter_mut().find(|(k, _)| k == name) {
            slot.1 = value;
        }
    }

    pub fn get(&self, name: &str) -> Option<&Yaml> {
        self.attrs.iter().find(|(k, _)| k == name).map(|(_, v)| v)
    }

    /// Whether a save changed anything worth a version (`changes - updated_at`).
    pub fn same_except_updated_at(&self, other: &RowAttrs) -> bool {
        self.attrs.len() == other.attrs.len()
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
                ordered.push(((*name).to_string(), Yaml::Nil));
            }
            ordered.push(("attachment_associations".to_string(), Yaml::Array(vec![])));
        }
        let shared = shared_timestamps
            && matches!((self.get("created_at"), self.get("updated_at")), (Some(Yaml::Time(a)), Some(Yaml::Time(b))) if a == b);

        // Psych numbers anchors in the order it meets repeated objects.
        let mut next_anchor = 0u32;
        let mut zone_anchor: Option<u32> = None;
        let mut utc_anchor: Option<u32> = None;
        let out = ordered
            .into_iter()
            .map(|(k, v)| {
                let v = match v {
                    Yaml::Time(t) => {
                        let utc = match (shared, k.as_str(), utc_anchor) {
                            (true, "created_at", _) => {
                                next_anchor += 1;
                                utc_anchor = Some(next_anchor);
                                R::Anchor(next_anchor, Box::new(R::Time(t)))
                            }
                            (true, "updated_at", Some(a)) => R::Alias(a),
                            _ => R::Time(t),
                        };
                        let zone = match zone_anchor {
                            Some(a) => R::Alias(a),
                            None => {
                                next_anchor += 1;
                                zone_anchor = Some(next_anchor);
                                R::Anchor(
                                    next_anchor,
                                    Box::new(R::Object {
                                        class: "ActiveSupport::TimeZone".into(),
                                        ivars: vec![(R::Str("name".into()), R::Str("Etc/UTC".into()))],
                                    }),
                                )
                            }
                        };
                        R::Object {
                            class: "ActiveSupport::TimeWithZone".into(),
                            ivars: vec![
                                (R::Str("utc".into()), utc),
                                (R::Str("zone".into()), zone),
                                (R::Str("time".into()), R::Time(t)),
                            ],
                        }
                    }
                    other => R::from(other),
                };
                (R::Str(k), v)
            })
            .collect();
        yaml::encode_ruby(&R::Hash(out))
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
fn serialized(raw: Option<&str>, want_hash: bool) -> Result<Yaml, VersionError> {
    let empty = if want_hash { Yaml::Hash(vec![]) } else { Yaml::Array(vec![]) };
    let Some(s) = raw.filter(|s| !s.trim().is_empty()) else {
        return Ok(empty);
    };
    match yaml::decode(s) {
        Ok(Yaml::Nil) => Ok(empty),
        Ok(v @ Yaml::Hash(_)) if want_hash => Ok(v),
        Ok(v @ Yaml::HashWithIndifferentAccess(_)) if want_hash => Ok(v),
        Ok(v @ Yaml::Array(_)) if !want_hash => Ok(v),
        _ => Err(VersionError::Unsupported("assignment version serialized column")),
    }
}

/// A jsonb `settings` value as ActiveRecord reads it back: a plain
/// string-keyed Hash. jsonb text is YAML flow syntax, so the decoder reads it;
/// anything but plain JSON shapes falls back.
fn json_yaml(text: &str) -> Option<Yaml> {
    fn plain(v: &Yaml) -> bool {
        match v {
            Yaml::Nil | Yaml::Bool(_) | Yaml::Int(_) | Yaml::Float(_) | Yaml::Str(_) => true,
            Yaml::Array(a) => a.iter().all(plain),
            Yaml::Hash(h) => h.iter().all(|(k, v)| matches!(k, Yaml::Str(_)) && plain(v)),
            _ => false,
        }
    }
    yaml::decode(text).ok().filter(|v| matches!(v, Yaml::Hash(_)) && plain(v))
}

/// Load an assignment's attributes for its version yaml. Falls back on what
/// the yaml can't be built for here: attachment associations (they are
/// versioned too) and `settings` values.
pub async fn load_attrs<'e, E>(exec: E, assignment_id: i64) -> Result<AssignmentAttrs, VersionError>
where
    E: sqlx::Executor<'e, Database = Postgres> + Copy,
{
    load_row_attrs(exec, "assignments", assignment_id).await
}

/// [`load_attrs`] for an `assignment_overrides` row.
pub async fn load_override_attrs<'e, E>(exec: E, override_id: i64) -> Result<RowAttrs, VersionError>
where
    E: sqlx::Executor<'e, Database = Postgres> + Copy,
{
    load_row_attrs(exec, "assignment_overrides", override_id).await
}

/// Any table's row as Ruby would load it, for a `simply_versioned` model
/// whose columns are all plain types.
pub async fn load_table_attrs<'e, E>(exec: E, table: &'static str, id: i64) -> Result<RowAttrs, VersionError>
where
    E: sqlx::Executor<'e, Database = Postgres> + Copy,
{
    load_row_attrs(exec, table, id).await
}

async fn load_row_attrs<'e, E>(exec: E, table: &'static str, id: i64) -> Result<RowAttrs, VersionError>
where
    E: sqlx::Executor<'e, Database = Postgres> + Copy,
{
    let assignment_id = id;
    let is_assignment = table == "assignments";
    let cols: Vec<(String, String)> = sqlx::query_as(
        "SELECT column_name::text, udt_name::text FROM information_schema.columns \
         WHERE table_schema = current_schema() AND table_name = $1 ORDER BY ordinal_position",
    )
    .bind(table)
    .fetch_all(exec)
    .await?;
    if cols.is_empty() {
        return Err(VersionError::Unsupported("assignment version columns"));
    }
    let list = cols.iter().map(|(c, _)| format!("a.\"{c}\"::text")).collect::<Vec<_>>().join(", ");
    let row: Option<(Vec<Option<String>>, bool)> = sqlx::query_as(&format!(
        "SELECT ARRAY[{list}]::text[], \
           EXISTS(SELECT 1 FROM attachment_associations aa WHERE aa.context_type = 'Assignment' AND aa.context_id = a.id) \
         FROM {table} a WHERE a.id = $1"
    ))
    .bind(assignment_id)
    .fetch_optional(exec)
    .await?;
    let Some((values, has_associations)) = row else {
        return Err(VersionError::Unsupported("assignment version row"));
    };
    if has_associations && is_assignment {
        return Err(VersionError::Unsupported("assignment version attachment associations"));
    }
    if values.len() != cols.len() {
        return Err(VersionError::Unsupported("assignment version row"));
    }
    let bad = |r: &'static str| VersionError::Unsupported(r);
    let mut attrs = Vec::with_capacity(cols.len());
    for ((name, udt), v) in cols.iter().zip(values.iter()) {
        let y = match (name.as_str(), udt.as_str(), v.as_deref()) {
            ("allowed_extensions", _, v) if is_assignment => serialized(v, false)?,
            ("turnitin_settings" | "integration_data", _, v) if is_assignment => serialized(v, true)?,
            (_, _, None) => Yaml::Nil,
            ("settings", "jsonb", Some(s)) if is_assignment => {
                json_yaml(s).ok_or(bad("assignment version settings"))?
            }
            ("settings", _, _) if is_assignment => return Err(bad("assignment version settings")),
            // `RubricAssessment` `serialize :data`
            ("data", _, Some(s)) if table == "rubric_assessments" => {
                yaml::decode(s).map_err(|_| bad("rubric assessment version data"))?
            }
            (_, "timestamp", Some(s)) => NaiveDateTime::parse_from_str(s, "%Y-%m-%d %H:%M:%S%.f")
                .map(yaml_time)
                .map_err(|_| bad("assignment version timestamp"))?,
            (_, "date", Some(s)) => {
                let d = NaiveDate::parse_from_str(s, "%Y-%m-%d").map_err(|_| bad("assignment version date"))?;
                Yaml::Date(YamlDate { year: d.year(), month: d.month() as u8, day: d.day() as u8 })
            }
            (_, "float8", Some(s)) => Yaml::Float(s.parse().map_err(|_| bad("assignment version float"))?),
            (_, "int8" | "int4", Some(s)) => Yaml::Int(s.parse().map_err(|_| bad("assignment version int"))?),
            (_, "bool", Some(s)) => Yaml::Bool(s == "true"),
            (_, "varchar" | "text", Some(s)) => Yaml::Str(s.to_string()),
            // a text[] of plain values: `{a,b}`
            (_, "_varchar", Some(s)) => {
                let inner = s.strip_prefix('{').and_then(|x| x.strip_suffix('}')).ok_or(bad("assignment version array"))?;
                if inner.contains(['"', '\\']) {
                    return Err(bad("assignment version array"));
                }
                Yaml::Array(if inner.is_empty() { vec![] } else { inner.split(',').map(|x| Yaml::Str(x.to_string())).collect() })
            }
            _ => return Err(bad("assignment version column type")),
        };
        attrs.push((name.clone(), y));
    }
    Ok(RowAttrs { id: assignment_id, table, attrs })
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
        "INSERT INTO public.versions (versionable_id, versionable_type, number, yaml, created_at) \
         VALUES ($1, $4, \
                 COALESCE((SELECT MAX(number) FROM public.versions \
                           WHERE versionable_type = $4 AND versionable_id = $1), 0) + 1, $2, $3) \
         RETURNING number",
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
