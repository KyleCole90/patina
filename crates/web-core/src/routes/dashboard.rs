//! The part of `routes::dashboard` other areas use; the rest is in
//! rust/crates/web-users/src/routes/dashboard.rs.

pub mod activity;
pub mod cards;
pub use cards::load_menu_courses;
pub mod page_views;
pub mod planner;
use axum::response::Response;
use canvas_core::yaml::Value as Yaml;
use canvas_db::dashboard_rows as db;
use canvas_flags::Env;
use canvas_policy::Policy;
use canvas_policy::enrollment_facts::{GroupScope, load_groups};
use canvas_policy::facts::Facts;
use canvas_policy::ids::AccountId;
use chrono::NaiveDateTime;
use crate::api::{Call, Fallback, Params};
use crate::policy_flags::PolicyFlags;
use serde_json::{Map, Value};

pub type Outcome = Result<Response, Fallback>;

/// `ActiveRecord::Base.parse_asset_string(code)`: the class name and the
/// id's `to_i` (`None` for an empty id, which `where(id:)` matches no row
/// with). Pass the id to [`asset_id`] before querying it.
pub fn parse_asset_string(code: &str) -> (String, Option<i128>) {
    let (kind, id) = code.rsplit_once('_').unwrap_or(("", code));
    // `id.presence`
    let id = (!id.trim().is_empty()).then(|| crate::api::paginate::ruby_to_i128(id));
    (convert_class_name(kind), id)
}

/// A parsed asset id as `where(id:)` binds it: past bigint raises
/// `ActiveModel::RangeError`.
pub fn asset_id(n: i128) -> Result<i64, Fallback> {
    i64::try_from(n).map_err(|_| {
        Fallback::raised(
            "ActiveModel::RangeError",
            format!("{n} is out of range for ActiveModel::Type::Integer with limit 8 bytes"),
        )
    })
}

/// `ActiveRecord::Base.convert_class_name`: `camelize`d namespaces and a
/// `classify`d class, joined by `::`.
pub fn convert_class_name(kind: &str) -> String {
    let mut parts: Vec<String> = kind.split(':').map(camelize).collect();
    if let Some(last) = parts.last_mut() {
        let raw = kind.rsplit(':').next().unwrap_or_default();
        // `singularize` for the plurals an asset string can carry
        let lower = raw.to_ascii_lowercase();
        let singular = if lower.ends_with("quizzes") {
            &raw[..raw.len() - 3]
        } else if lower.ends_with('s') && !lower.ends_with("ss") {
            &raw[..raw.len() - 1]
        } else {
            raw
        };
        *last = camelize(singular);
    }
    parts.join("::")
}

/// ActiveSupport `camelize`: the leading lowercase run and each `_` part
/// `capitalize`d, the underscores dropped.
pub fn camelize(s: &str) -> String {
    let capitalize = |w: &str| {
        let mut c = w.chars();
        c.next().map_or(String::new(), |f| f.to_uppercase().chain(c.flat_map(char::to_lowercase)).collect())
    };
    let lead = s.find(|c: char| !(c.is_ascii_lowercase() || c.is_ascii_digit())).unwrap_or(s.len());
    let mut out = capitalize(&s[..lead]);
    let mut rest = &s[lead..];
    while !rest.is_empty() {
        match rest.find('_') {
            Some(0) => {
                let word_end = rest[1..].find(|c: char| !c.is_ascii_alphanumeric()).map_or(rest.len(), |i| i + 1);
                out.push_str(&capitalize(&rest[1..word_end]));
                rest = &rest[word_end..];
            }
            Some(i) => {
                out.push_str(&rest[..i]);
                rest = &rest[i..];
            }
            None => {
                out.push_str(rest);
                rest = "";
            }
        }
    }
    out
}

/// `Array(params[name])`: `name[]` list, else scalar as one item.
pub fn ruby_array(params: &Params, name: &str) -> Vec<String> {
    let list = params.list(name);
    if !list.is_empty() {
        return list.into_iter().map(str::to_string).collect();
    }
    params.get(name).map(|v| vec![v.to_string()]).unwrap_or_default()
}

/// `Canvas::Plugin` / `ApplicationController#value_to_boolean`.
pub fn value_to_bool(params: &Params, key: &str) -> bool {
    params.boolean(key)
}

/// Format a `NaiveDateTime` as Canvas API JSON ISO 8601 UTC (`YYYY-MM-DDTHH:MM:SSZ`).
pub fn fmt_time(t: NaiveDateTime) -> String {
    t.format("%Y-%m-%dT%H:%M:%SZ").to_string()
}

/// Resolves `Course#image` (`image_id` attachment public download URL, or `image_url`).
pub async fn resolve_course_image(
    pool: &canvas_db::PgPool,
    course_id: i64,
    settings: &canvas_policy::facts::Settings,
    origin: &str,
) -> Result<Option<String>, Fallback> {
    resolve_course_image_setting(pool, course_id, settings, origin, "image_id", "image_url").await
}

/// Course#image and #banner_image apply the same attachment lookup.
pub async fn resolve_course_image_setting(
    pool: &canvas_db::PgPool,
    course_id: i64,
    settings: &canvas_policy::facts::Settings,
    origin: &str,
    id_key: &str,
    url_key: &str,
) -> Result<Option<String>, Fallback> {
    if let Some(raw_img_id) = settings
        .get(id_key)
        .filter(|v| !v.is_null() && v.as_str() != Some(""))
    {
        let Some(att_id) = raw_img_id
            .as_i64()
            .or_else(|| raw_img_id.as_str().and_then(|s| s.trim().parse::<i64>().ok()))
        else {
            return Ok(None);
        };
        let rows = db::course_image_attachments(pool, &[att_id]).await?;
        let Some((_, ctx_id, uuid)) = rows.into_iter().find(|(id, ..)| *id == att_id) else {
            return Ok(None);
        };
        if ctx_id != Some(course_id) {
            return Ok(None);
        }
        return Ok(Some(match uuid.filter(|u| !u.is_empty()) {
            Some(verifier) => format!("{origin}/courses/{course_id}/files/{att_id}/download?verifier={verifier}"),
            None => format!("{origin}/courses/{course_id}/files/{att_id}/download"),
        }));
    }
    Ok(settings
        .get(url_key)
        .and_then(|v| v.as_str())
        .filter(|s| !s.is_empty())
        .map(str::to_string))
}

/// One request's policy facts, with flags loaded lazily via `PolicyFlags`.
pub struct Perm<'a> {
    pub facts: Facts,
    pub flags: PolicyFlags<'a>,
    pub env: Env<'a>,
    pub now: NaiveDateTime,
}

impl<'a> Perm<'a> {
    pub async fn load(call: &'a Call, scope: &GroupScope) -> Result<Perm<'a>, Fallback> {
        let app = &call.ctx.app;
        let pool = app.db.default_pool();
        let site_admin = crate::site_admin::id(&call.ctx).await?;
        let mut scope = scope.clone();
        scope.accounts.extend([AccountId(site_admin), AccountId(call.ctx.domain_root_account.id)]);
        Ok(Perm {
            facts: load_groups(pool, &scope).await?,
            flags: PolicyFlags::new(&app.flags),
            env: Env {
                pool,
                registry: &app.flags,
                site_admin_id: Some(site_admin),
                domain_root_account_id: Some(call.ctx.domain_root_account.id),
                local: app.test_mode,
            },
            now: call.ctx.clock.now_naive(),
        })
    }

    pub async fn ask<T>(&mut self, mut ask: impl FnMut(&Policy) -> T) -> Result<T, Fallback> {
        let (facts, now) = (&self.facts, self.now);
        Ok(self
            .flags
            .settle(&self.env, |features| ask(&Policy::new(facts, features, now)))
            .await?)
    }
}

/// Decode `users.preferences` YAML into mutable `(Yaml, Yaml)` pairs.
pub fn decode_prefs_hash(raw: Option<&str>) -> Result<Vec<(Yaml, Yaml)>, Fallback> {
    let Some(s) = raw.filter(|s| !s.trim().is_empty()) else {
        return Ok(vec![]);
    };
    match crate::api::raised::yaml(s)? {
        Yaml::Hash(entries) | Yaml::HashWithIndifferentAccess(entries) => Ok(entries),
        _ => Ok(vec![]),
    }
}

pub fn pref_hash_get<'a>(entries: &'a [(Yaml, Yaml)], key: &str) -> Option<&'a Yaml> {
    entries.iter().find_map(|(k, v)| match k {
        Yaml::Symbol(s) | Yaml::Str(s) if s == key => Some(v),
        _ => None,
    })
}

pub fn pref_hash_set(entries: &mut Vec<(Yaml, Yaml)>, key: &str, value: Yaml) {
    if let Some((_, v)) = entries
        .iter_mut()
        .find(|(k, _)| matches!(k, Yaml::Symbol(s) | Yaml::Str(s) if s == key))
    {
        *v = value;
    } else {
        entries.push((Yaml::Symbol(key.to_string()), value));
    }
}

/// Read all course nicknames for `user_id` into a `course_id -> nickname` map.
pub async fn read_all_nicknames(
    pool: &canvas_db::PgPool,
    user_id: i64,
    prefs: &[(Yaml, Yaml)],
) -> Result<std::collections::HashMap<i64, String>, Fallback> {
    let mut map = std::collections::HashMap::new();
    match pref_hash_get(prefs, "course_nicknames") {
        None | Some(Yaml::Nil) => Ok(map),
        Some(Yaml::Symbol(s)) if s == "external" => {
            // `get_preference` reads the row as Rails does: a failing read is Rails' 500
            for row in db::list_pref_values(pool, user_id, "course_nicknames").await.map_err(crate::api::raised::db_err)? {
                let Some(sk) = row.sub_key.as_deref() else { continue };
                let Ok(cid) = sk.trim_matches('"').parse::<i64>() else {
                    continue;
                };
                if let Some(raw) = row.value.as_deref().filter(|v| !v.trim().is_empty()) {
                    let y = crate::api::raised::yaml(raw)?;
                    if let Yaml::Str(name) = y {
                        map.insert(cid, name);
                    }
                }
            }
            Ok(map)
        }
        Some(Yaml::Hash(entries)) | Some(Yaml::HashWithIndifferentAccess(entries)) => {
            for (k, v) in entries {
                let cid = match k {
                    Yaml::Int(n) => *n,
                    Yaml::Str(s) => match s.parse::<i64>() {
                        Ok(n) => n,
                        Err(_) => continue,
                    },
                    _ => continue,
                };
                if let Yaml::Str(name) = v {
                    map.insert(cid, name.clone());
                }
            }
            Ok(map)
        }
        _ => Ok(map),
    }
}

/// Natural case-insensitive ASCII sort key approximating `Canvas::ICU.collation_key`
/// (`und-u-kn-true`). Falls back to Rails only if non-ASCII sorting could differ.
pub fn ascii_natural_cmp(a: &str, b: &str) -> std::cmp::Ordering {
    let (ab, bb) = (a.as_bytes(), b.as_bytes());
    let (mut i, mut j) = (0, 0);
    while i < ab.len() && j < bb.len() {
        if ab[i].is_ascii_digit() && bb[j].is_ascii_digit() {
            let mut ai = i;
            while ai < ab.len() && ab[ai].is_ascii_digit() {
                ai += 1;
            }
            let mut bj = j;
            while bj < bb.len() && bb[bj].is_ascii_digit() {
                bj += 1;
            }
            let na = &a[i..ai].trim_start_matches('0');
            let nb = &b[j..bj].trim_start_matches('0');
            let ord = na.len().cmp(&nb.len()).then_with(|| na.cmp(nb));
            if ord != std::cmp::Ordering::Equal {
                return ord;
            }
            i = ai;
            j = bj;
        } else {
            let ca = ab[i].to_ascii_lowercase();
            let cb = bb[j].to_ascii_lowercase();
            if ca != cb {
                return ca.cmp(&cb);
            }
            i += 1;
            j += 1;
        }
    }
    ab.len().cmp(&bb.len()).then_with(|| a.cmp(b))
}

pub fn role_label(role_name: Option<&str>) -> &str {
    match role_name {
        Some("StudentEnrollment") | Some("StudentViewEnrollment") => "Student",
        Some("TeacherEnrollment") => "Teacher",
        Some("TaEnrollment") => "TA",
        Some("DesignerEnrollment") => "Designer",
        Some("ObserverEnrollment") => "Observer",
        Some("AccountAdmin") => "Account Admin",
        Some(other) => other,
        None => "",
    }
}

/// Convert a YAML hash (e.g. `dashboard_positions` or `custom_colors`) to a JSON object.
pub fn yaml_hash_to_json(val: &Yaml) -> Result<Map<String, Value>, Fallback> {
    let Some(entries) = val.as_hash() else {
        return Ok(Map::new());
    };
    let mut map = Map::new();
    for (k, v) in entries {
        let ks = crate::api::raised::yaml_key(k)?;
        let jv = crate::api::raised::yaml_as_json(v)?;
        map.insert(ks, jv);
    }
    Ok(map)
}

/// Read an external-or-inline user preference map (`dashboard_positions`, `custom_colors`, etc.).
pub async fn read_pref_map(
    pool: &canvas_db::PgPool,
    user_id: i64,
    prefs: &[(Yaml, Yaml)],
    key: &str,
) -> Result<Map<String, Value>, Fallback> {
    match pref_hash_get(prefs, key) {
        None | Some(Yaml::Nil) => Ok(Map::new()),
        Some(Yaml::Symbol(s)) if s == "external" => {
            let Some(row) = db::get_pref_value(pool, user_id, key, None).await? else {
                return Ok(Map::new());
            };
            let Some(raw) = row.value.filter(|v| !v.trim().is_empty()) else {
                return Ok(Map::new());
            };
            let parsed = crate::api::raised::yaml(&raw)?;
            if parsed == Yaml::Nil {
                return Ok(Map::new());
            }
            yaml_hash_to_json(&parsed)
        }
        Some(other) => yaml_hash_to_json(other),
    }
}

/// Built-in role label (`Role#label`).
/// `Role#label` for a course role in `l`: `EnrollmentTypes` labels
/// (`roles.*`), `roles.account_admin`, else the role's own name.
pub fn role_label_in(l: &str, role_name: Option<&str>) -> String {
    let key = match role_name {
        Some("StudentEnrollment" | "StudentViewEnrollment") => "roles.student",
        Some("TeacherEnrollment") => "roles.teacher",
        Some("TaEnrollment") => "roles.ta",
        Some("DesignerEnrollment") => "roles.designer",
        Some("ObserverEnrollment") => "roles.observer",
        Some("AccountAdmin") => "roles.account_admin",
        other => return other.unwrap_or("").to_string(),
    };
    crate::i18n::t(l, key, role_label(role_name), &[])
}

/// `Course#friendly_name` if `enable_as_k5_account` is on.
pub fn course_friendly_name(
    p: &Policy,
    account_id: i64,
    course_settings: &canvas_policy::facts::Settings,
) -> Option<String> {
    if !p.inherited_setting(AccountId(account_id), "enable_as_k5_account", false).0 {
        return None;
    }
    course_settings
        .get("alt_name")
        .and_then(|v| v.as_str())
        .filter(|s| !s.is_empty())
        .map(str::to_string)
}
