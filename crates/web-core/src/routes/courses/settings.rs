//! The part of `routes::courses::settings` other areas use; the rest is in
//! rust/crates/web-courses/src/routes/courses/settings.rs.

use axum::extract::{Path, Request, State};
use axum::response::Response;
use canvas_core::yaml::{self, Value as YamlVal};
use canvas_db::courses_rows as cdb;
use canvas_db::courses_rows::{AccountChainRow, CourseFull};
use canvas_db::feature_flags::ContextRef;
use canvas_flags::{Env, Target};
use canvas_policy::enrollment_facts::GroupScope;
use canvas_policy::facts::Settings;
use canvas_policy::ids::{AccountId, CourseId, UserId};
use serde_json::{Map, Value, json};

use crate::AppState;
use crate::api;
use crate::api::{Call, Fallback};
use crate::routes::courses::{
    Outcome, Perm, accept_language, english, find_course_full, require_user,
    strip_json, unauthorized,
};

pub async fn new_quizzes_selection_update(
    State(app): State<AppState>,
    Path(id): Path<String>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve_json(app, req, move |call| new_quizzes_selection_update_action(call, id, lang)).await
}

pub async fn new_quizzes_selection_update_action(call: Call, raw: String, lang: Option<String>) -> Outcome {
    english(&call, lang.as_deref()).await?;
    if let Some(res) = require_user(&call)? {
        return Ok(res);
    }
    let course = match find_course_full(&call, strip_json(&raw), true).await? {
        Ok(c) => c,
        Err(res) => return Ok(res),
    };
    let me = call.ctx.login.as_ref().map(|l| l.user.id);
    let scope = GroupScope {
        users: me.map(UserId).into_iter().collect(),
        courses: vec![CourseId(course.id)],
        accounts: vec![AccountId(course.account_id), AccountId(course.root_account_id)],
        ..Default::default()
    };
    let mut perm = Perm::load(&call, &scope).await?;
    let can_edit = perm
        .ask(|p| {
            p.grants(
                &p.facts.courses[&CourseId(course.id)],
                me.map(UserId),
                "manage_course_content_edit",
            )
        })
        .await?;
    if !can_edit {
        return Ok(unauthorized(&call));
    }

    let enabled = flag_enabled(&call, ContextRef::Account(course.root_account_id), "newquizzes_on_quiz_page").await?;
    if !enabled {
        return Ok(axum::response::Response::builder()
            .status(axum::http::StatusCode::NO_CONTENT)
            .body(axum::body::Body::empty())
            .expect("empty 204"));
    }
    let existing_settings = decode_settings_yaml(course.settings.as_deref())?;
    let selected = call.params.get("newquizzes_engine_selected").map(str::to_string);
    let now = call.ctx.clock.now_naive();
    let exp = now.date() + chrono::Duration::days(30);
    let exp_yaml = yaml::Date {
        year: chrono::Datelike::year(&exp),
        month: chrono::Datelike::month(&exp) as u8,
        day: chrono::Datelike::day(&exp) as u8,
    };
    let sel_val = match &selected {
        Some(s) => YamlVal::Str(s.clone()),
        None => YamlVal::Nil,
    };
    let sel_obj = YamlVal::Hash(vec![
        (YamlVal::Symbol("newquizzes_engine_selected".into()), sel_val),
        (YamlVal::Symbol("expiration".into()), YamlVal::Date(exp_yaml)),
    ]);
    // `update_user_engine_choice`: `{ user_id: sel_obj }.reverse_merge!(old[:engine_selected])`
    let mut engine_entries = vec![(YamlVal::Symbol("user_id".into()), sel_obj)];
    if let Some(YamlVal::Hash(prev) | YamlVal::HashWithIndifferentAccess(prev)) =
        get_yaml_val(&existing_settings, "engine_selected")
    {
        for (k, v) in prev {
            if !matches!(k, YamlVal::Symbol(s) if s == "user_id") {
                engine_entries.push((k.clone(), v.clone()));
            }
        }
    }
    let mut new_entries = vec![(
        YamlVal::Symbol("engine_selected".into()),
        YamlVal::Hash(engine_entries),
    )];
    // `new_settings.reverse_merge!(old_settings)`
    for (k, v) in existing_settings {
        if !matches!(&k, YamlVal::Symbol(s) if s == "engine_selected") {
            new_entries.push((k, v));
        }
    }
    let mut out = Map::new();
    for (k, v) in &new_entries {
        out.insert(yaml_key_to_string(k), yaml_to_json(Some(v)));
    }
    let encoded = yaml::encode(&YamlVal::Hash(new_entries));
    let pool = call.ctx.app.db.default_pool();
    let mut conn = pool.acquire().await.map_err(Fallback::after_write)?;
    cdb::save_course_settings_yaml_only(&mut conn, course.id, &encoded, now)
        .await
        .map_err(crate::api::Fallback::after_write)?;
    Ok(call.json(Value::Object(out)))
}

pub async fn flag_enabled(call: &Call, ctx: ContextRef, name: &str) -> Result<bool, Fallback> {
    let app = &call.ctx.app;
    let pool = app.db.default_pool();
    let site_admin = crate::site_admin::id(&call.ctx).await?;
    let env = Env {
        pool,
        registry: &app.flags,
        site_admin_id: Some(site_admin),
        domain_root_account_id: Some(call.ctx.domain_root_account.id),
        local: app.test_mode,
    };
    flag_enabled_in(&env, ctx, name).await
}

pub async fn flag_enabled_in(env: &Env<'_>, ctx: ContextRef, name: &str) -> Result<bool, Fallback> {
    let target = Target::load(env, ctx)
        .await
        .map_err(crate::routes::courses::flag_error)?
        .ok_or_else(|| Fallback::after_write("feature flag target missing"))?;
    env.feature_enabled(&target, name)
        .await
        .map_err(crate::routes::courses::flag_error)
}

pub fn decode_settings_yaml(raw: Option<&str>) -> Result<Vec<(YamlVal, YamlVal)>, Fallback> {
    let Some(raw) = raw.filter(|s| !s.trim().is_empty()) else {
        return Ok(vec![]);
    };
    match crate::api::raised::yaml(raw)? {
        YamlVal::Hash(entries) | YamlVal::HashWithIndifferentAccess(entries) => Ok(entries),
        YamlVal::Nil => Ok(vec![]),
        _ => Err(Fallback::raised(
            "ActiveRecord::SerializationTypeMismatch",
            "Attribute was supposed to be a Hash".into(),
        )),
    }
}

pub fn yaml_key_to_string(k: &YamlVal) -> String {
    match k {
        YamlVal::Symbol(s) | YamlVal::Str(s) | YamlVal::BigDecimal(s) => s.clone(),
        YamlVal::Int(n) => n.to_string(),
        YamlVal::BigInt(n) => n.to_string(),
        YamlVal::Float(f) => f.to_string(),
        YamlVal::Bool(b) => b.to_string(),
        YamlVal::Nil => String::new(),
        YamlVal::Date(d) => format!("{:04}-{:02}-{:02}", d.year, d.month, d.day),
        YamlVal::Time(t) | YamlVal::DateTime(t) => format!(
            "{:04}-{:02}-{:02}T{:02}:{:02}:{:02}Z",
            t.year, t.month, t.day, t.hour, t.min, t.sec
        ),
        _ => String::new(),
    }
}

pub fn bool_setting(s: &Settings, key: &str, default: bool) -> Result<bool, Fallback> {
    Ok(match s.get(key) {
        None => default,
        Some(yaml_rust2::Yaml::Boolean(b)) => *b,
        Some(_) => true,
    })
}

/// Resolves an `Account` inheritable boolean setting (`{ value, locked }`) across the chain
/// (chain is ordered `[account, parent, ..., root]`, so we fold from root down to account).
pub fn resolve_inherited_bool(
    chain: &[AccountChainRow],
    key: &str,
    default: bool,
) -> Result<(bool, bool), Fallback> {
    let mut val = default;
    let mut locked = false;
    for acct in chain.iter().rev() {
        let Some(raw) = acct.settings.as_deref() else {
            continue;
        };
        if !raw.contains(key) {
            continue;
        }
        let doc = crate::api::raised::yaml(raw)?;
        let Some(entry) = doc.get(key) else {
            continue;
        };
        if matches!(entry, YamlVal::Nil) || locked {
            continue;
        }
        match entry {
            YamlVal::Hash(_) | YamlVal::HashWithIndifferentAccess(_) => {
                if let Some(v) = entry.get("value") {
                    match v {
                        YamlVal::Bool(b) => val = *b,
                        YamlVal::Nil => {}
                        _ => val = true,
                    }
                }
                if let Some(l) = entry.get("locked") {
                    locked = !matches!(l, YamlVal::Bool(false) | YamlVal::Nil);
                }
            }
            YamlVal::Bool(b) => val = *b,
            _ => val = true,
        }
    }
    Ok((val, locked))
}

pub fn course_inherited_bool(
    s: &Settings,
    chain: &[AccountChainRow],
    key: &str,
    default: bool,
) -> Result<bool, Fallback> {
    let (acct_val, locked) = resolve_inherited_bool(chain, key, default)?;
    if locked {
        return Ok(acct_val);
    }
    bool_setting(s, key, acct_val)
}

/// `DefaultDueTimeHelper#normalize_due_time`: `Time.zone.parse(due_time)&.strftime("%H:%M:%S")`,
/// nil on ArgumentError.
pub async fn normalize_due_time(call: &Call, raw: &str) -> Result<Option<String>, Fallback> {
    if raw.trim().is_empty() || raw == "inherit" {
        return Ok(None);
    }
    let zone = crate::time_parse::request_zone(&call.ctx).await?;
    let t = crate::time_parse::zone_parse(&zone, raw, call.ctx.clock.now_naive()).ok().flatten();
    Ok(t.map(|t| zone.utc_to_local(t.representative).format("%H:%M:%S").to_string()))
}

pub fn get_yaml_val<'a>(entries: &'a [(YamlVal, YamlVal)], key: &str) -> Option<&'a YamlVal> {
    entries.iter().find_map(|(k, v)| match k {
        YamlVal::Symbol(s) | YamlVal::Str(s) if s == key => Some(v),
        _ => None,
    })
}

pub fn yaml_to_json(v: Option<&YamlVal>) -> Value {
    match v {
        None | Some(YamlVal::Nil) => Value::Null,
        Some(YamlVal::Bool(b)) => json!(*b),
        Some(YamlVal::Int(n)) => json!(*n),
        Some(YamlVal::BigInt(n)) => json!(n.number()),
        Some(YamlVal::Float(f)) => json!(*f),
        Some(YamlVal::BigDecimal(s)) => json!(s),
        Some(YamlVal::Str(s)) | Some(YamlVal::Symbol(s)) => json!(s),
        Some(YamlVal::Date(d)) => json!(format!("{:04}-{:02}-{:02}", d.year, d.month, d.day)),
        Some(YamlVal::Time(t)) | Some(YamlVal::DateTime(t)) => json!(format!(
            "{:04}-{:02}-{:02}T{:02}:{:02}:{:02}Z",
            t.year, t.month, t.day, t.hour, t.min, t.sec
        )),
        Some(YamlVal::Array(arr)) => {
            Value::Array(arr.iter().map(|x| yaml_to_json(Some(x))).collect())
        }
        Some(YamlVal::Hash(entries)) | Some(YamlVal::HashWithIndifferentAccess(entries)) => {
            let mut m = Map::new();
            for (k, val) in entries {
                let ks = match k {
                    YamlVal::Str(s) | YamlVal::Symbol(s) => s.clone(),
                    YamlVal::Int(n) => n.to_string(),
                    YamlVal::BigInt(n) => n.to_string(),
                    _ => continue,
                };
                m.insert(ks, yaml_to_json(Some(val)));
            }
            Value::Object(m)
        }
        Some(YamlVal::Binary(_)) | Some(YamlVal::Object { .. }) => Value::Null,
    }
}

// ============================================================================
// `Api::V1::Course#course_settings_json(course)`
// ============================================================================

pub async fn build_course_settings_json(call: &Call, course: &CourseFull) -> Result<Value, Fallback> {
    let pool = call.ctx.app.db.default_pool();
    let chain = cdb::account_chain(pool, course.account_id).await?;
    let s = Settings::parse(course.settings.as_deref());

    let final_grades_override_flag =
        flag_enabled(call, ContextRef::Course(course.id), "final_grades_override").await?;
    let allow_final_grade_override = final_grades_override_flag
        && s.get("allow_final_grade_override")
            .and_then(|v| v.as_str())
            == Some("true");

    let filter_sg_flag = flag_enabled(
        call,
        ContextRef::Account(course.root_account_id),
        "filter_speed_grader_by_student_group",
    )
    .await?;
    let filter_speed_grader_by_student_group =
        filter_sg_flag && bool_setting(&s, "filter_speed_grader_by_student_group", false)?;

    // `course.grading_standard_enabled?`: `!!grading_standard_id || account.grading_standard_enabled?`
    let mut grading_standard_enabled = course.grading_standard_id.is_some();
    if !grading_standard_enabled {
        if let Some(gs_id) = chain.iter().find_map(|a| a.grading_standard_id) {
            grading_standard_enabled = cdb::grading_standard_exists(pool, gs_id).await?;
        }
    }

    let elementary_enabled = resolve_inherited_bool(&chain, "enable_as_k5_account", false)?.0;
    let elementary_homeroom = course.homeroom_course && elementary_enabled;

    let lock_all_announcements =
        course_inherited_bool(&s, &chain, "lock_all_announcements", false)? || elementary_homeroom;
    let usage_rights_required = course_inherited_bool(&s, &chain, "usage_rights_required", false)?;
    let restrict_student_past_view =
        course_inherited_bool(&s, &chain, "restrict_student_past_view", false)?;
    let restrict_student_future_view =
        course_inherited_bool(&s, &chain, "restrict_student_future_view", false)?;
    let conditional_release = course_inherited_bool(&s, &chain, "conditional_release", false)?;

    let default_due_time = course_inherited_str(&s, &chain, "default_due_time")?
        .unwrap_or_else(|| "23:59:59".to_string());

    let image_url = str_setting(&s, "image_url")?;
    let image_id = str_or_int_setting(&s, "image_id")?;
    let image = course_image(call, course.id, image_id.as_deref(), image_url.as_deref()).await?;

    let banner_image_url = str_setting(&s, "banner_image_url")?;
    let banner_image_id = str_or_int_setting(&s, "banner_image_id")?;
    let banner_image = course_image(call, course.id, banner_image_id.as_deref(), banner_image_url.as_deref()).await?;

    let course_color = str_setting(&s, "course_color")?;
    let friendly_name = if elementary_enabled {
        str_setting(&s, "alt_name")?
    } else {
        None
    };

    let default_discussion_settings = match course.settings.as_deref() {
        None | Some("") => json!({}),
        Some(raw_yaml) => {
            if raw_yaml.contains("default_discussion_settings") {
                let doc = crate::api::raised::yaml(raw_yaml)?;
                match doc.get("default_discussion_settings") {
                    None | Some(YamlVal::Nil) => json!({}),
                    Some(v) => yaml_to_json(Some(v)),
                }
            } else {
                json!({})
            }
        }
    };

    // Exact key order from `lib/api/v1/course.rb#course_settings_json`
    let mut m = Map::new();
    m.insert("allow_final_grade_override".into(), json!(allow_final_grade_override));
    m.insert(
        "allow_student_discussion_topics".into(),
        json!(bool_setting(&s, "allow_student_discussion_topics", true)?),
    );
    m.insert(
        "allow_student_forum_attachments".into(),
        json!(bool_setting(&s, "allow_student_forum_attachments", true)?),
    );
    m.insert(
        "allow_student_discussion_editing".into(),
        json!(bool_setting(&s, "allow_student_discussion_editing", true)?),
    );
    m.insert(
        "allow_student_discussion_reporting".into(),
        json!(bool_setting(&s, "allow_student_discussion_reporting", true)?),
    );
    m.insert(
        "allow_student_anonymous_discussion_topics".into(),
        json!(bool_setting(&s, "allow_student_anonymous_discussion_topics", false)?),
    );
    m.insert(
        "use_default_discussion_settings".into(),
        json!(bool_setting(&s, "use_default_discussion_settings", false)?),
    );
    m.insert("default_discussion_settings".into(), default_discussion_settings);
    m.insert(
        "filter_speed_grader_by_student_group".into(),
        json!(filter_speed_grader_by_student_group),
    );
    m.insert("grading_standard_enabled".into(), json!(grading_standard_enabled));
    m.insert("grading_standard_id".into(), json!(course.grading_standard_id));
    m.insert("grade_passback_setting".into(), json!(course.grade_passback_setting));
    m.insert(
        "allow_student_organized_groups".into(),
        json!(course.allow_student_organized_groups.unwrap_or(false)),
    );
    m.insert("hide_final_grades".into(), json!(bool_setting(&s, "hide_final_grade", false)?));
    m.insert(
        "hide_distribution_graphs".into(),
        json!(bool_setting(&s, "hide_distribution_graphs", false)?),
    );
    m.insert(
        "hide_sections_on_course_users_page".into(),
        json!(bool_setting(&s, "hide_sections_on_course_users_page", false)?),
    );
    m.insert("lock_all_announcements".into(), json!(lock_all_announcements));
    m.insert("usage_rights_required".into(), json!(usage_rights_required));
    m.insert("restrict_student_past_view".into(), json!(restrict_student_past_view));
    m.insert("restrict_student_future_view".into(), json!(restrict_student_future_view));
    m.insert(
        "restrict_quantitative_data".into(),
        json!(bool_setting(&s, "restrict_quantitative_data", false)?),
    );
    m.insert(
        "show_announcements_on_home_page".into(),
        json!(course.show_announcements_on_home_page.unwrap_or(false)),
    );
    m.insert("home_page_announcement_limit".into(), json!(course.home_page_announcement_limit));
    m.insert(
        "syllabus_course_summary".into(),
        json!(bool_setting(&s, "syllabus_course_summary", true)?),
    );
    m.insert("homeroom_course".into(), json!(course.homeroom_course));
    m.insert("image_url".into(), json!(image_url));
    m.insert("image_id".into(), json!(image_id));
    m.insert("image".into(), json!(image));
    m.insert("banner_image_url".into(), json!(banner_image_url));
    m.insert("banner_image_id".into(), json!(banner_image_id));
    m.insert("banner_image".into(), json!(banner_image));
    m.insert("course_color".into(), json!(course_color));
    m.insert("friendly_name".into(), json!(friendly_name));
    m.insert("default_due_time".into(), json!(default_due_time));
    m.insert("conditional_release".into(), json!(conditional_release));
    m.insert(
        "default_student_gradebook_view".into(),
        json!(bool_setting(&s, "default_student_gradebook_view", false)?),
    );

    Ok(Value::Object(m))
}

// ============================================================================
// Helpers
// ============================================================================

/// `Course#image` (and `#banner_image`): the course file's
/// `public_download_url` when the id is set, else the url setting.
pub async fn course_image(call: &Call, course_id: i64, id: Option<&str>, url: Option<&str>) -> Result<Option<String>, Fallback> {
    let Some(raw) = id.filter(|v| !v.trim().is_empty()) else {
        return Ok(url.map(str::to_string));
    };
    let pool = call.ctx.app.db.default_pool();
    let Some(aid) = crate::api::find::where_id(raw) else { return Ok(None) };
    if !cdb::course_active_attachment_exists(pool, course_id, aid).await? {
        return Ok(None);
    }
    let Some(att) = canvas_db::files_store::attachment_by_id(pool, aid).await? else { return Ok(None) };
    Ok(Some(crate::routes::files::attachment_public_url(call, &att).await?))
}

fn yaml_scalar_to_string(v: &yaml_rust2::Yaml) -> Option<String> {
    match v {
        yaml_rust2::Yaml::Null => None,
        yaml_rust2::Yaml::String(s) => (!s.is_empty()).then(|| s.clone()),
        yaml_rust2::Yaml::Integer(n) => Some(n.to_string()),
        yaml_rust2::Yaml::Real(s) => (!s.is_empty()).then(|| s.clone()),
        yaml_rust2::Yaml::Boolean(b) => Some(b.to_string()),
        _ => None,
    }
}

pub fn str_setting(s: &Settings, key: &str) -> Result<Option<String>, Fallback> {
    Ok(s.get(key).and_then(yaml_scalar_to_string))
}

pub fn str_or_int_setting(s: &Settings, key: &str) -> Result<Option<String>, Fallback> {
    str_setting(s, key)
}

pub fn resolve_inherited_str(
    chain: &[AccountChainRow],
    key: &str,
) -> Result<(Option<String>, bool), Fallback> {
    let mut val: Option<String> = None;
    let mut locked = false;
    for acct in chain.iter().rev() {
        let Some(raw) = acct.settings.as_deref() else {
            continue;
        };
        if !raw.contains(key) {
            continue;
        }
        let doc = crate::api::raised::yaml(raw)?;
        let Some(entry) = doc.get(key) else {
            continue;
        };
        if matches!(entry, YamlVal::Nil) || locked {
            continue;
        }
        let raw_v = match entry {
            YamlVal::Hash(_) | YamlVal::HashWithIndifferentAccess(_) => {
                if let Some(l) = entry.get("locked") {
                    locked = !matches!(l, YamlVal::Bool(false) | YamlVal::Nil);
                }
                entry.get("value")
            }
            other => Some(other),
        };
        if let Some(v) = raw_v {
            match v {
                YamlVal::Nil => {}
                other => {
                    let st = yaml_key_to_string(other);
                    if !st.is_empty() {
                        val = Some(st);
                    }
                }
            }
        }
    }
    Ok((val, locked))
}

pub fn course_inherited_str(
    s: &Settings,
    chain: &[AccountChainRow],
    key: &str,
) -> Result<Option<String>, Fallback> {
    let (acct_val, locked) = resolve_inherited_str(chain, key)?;
    if locked {
        return Ok(acct_val);
    }
    match str_setting(s, key)? {
        Some(v) => Ok(Some(v)),
        None => Ok(acct_val),
    }
}
