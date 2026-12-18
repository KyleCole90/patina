//! Shared `js_env` helpers for Canvas HTML pages:
//! - `CONTEXT_ACTION_SOURCE` ([`ContextActionSource`])
//! - `ConditionalRelease::Service.env_for` and `ApplicationController#conditional_release_js_env`
//! - `ApplicationHelper#set_tutorial_js_env`
//! - `CourseDateRange` (`VALID_DATE_RANGE`) and `SECTION_LIST`
//! - `ApplicationController#set_js_rights` and `set_student_context_cards_js_env`
//! - `Account::Settings#calculate_inherited_setting` and `Course` inherited settings
//! - `MarkDonePresenter` (`app/views/shared/_mark_as_done.html.erb`)

use canvas_db::PgPool;
use canvas_db::feature_flags::ContextRef;
use canvas_db::page_env_store::{self as db, AccountSettingRow, CourseEnvRow, SectionRow};
use canvas_flags::{Env as FlagEnv, Lookup, Target};
use canvas_policy::facts::Settings;
use chrono::{NaiveDate, NaiveDateTime, TimeZone, Utc};
use serde_json::{Map, Value, json};
use yaml_rust2::Yaml;

use super::rce::ToolContext;
use super::{Owner, Shell};
use crate::api::Fallback;

/// `ENV.CONTEXT_ACTION_SOURCE` values emitted across Canvas controllers
/// (`assignments`, `syllabus`, `submissions`, `discussion_topic`, `speed_grader`, `quizzes`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ContextActionSource {
    Syllabus,
    Assignments,
    Submissions,
    DiscussionTopic,
    SpeedGrader,
    Quizzes,
}

impl ContextActionSource {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Syllabus => "syllabus",
            Self::Assignments => "assignments",
            Self::Submissions => "submissions",
            Self::DiscussionTopic => "discussion_topic",
            Self::SpeedGrader => "speed_grader",
            Self::Quizzes => "quizzes",
        }
    }
}

/// Inserts `CONTEXT_ACTION_SOURCE` into `env`.
pub fn insert_context_action_source(env: &mut Map<String, Value>, source: ContextActionSource) {
    env.insert("CONTEXT_ACTION_SOURCE".into(), Value::String(source.as_str().into()));
}

/// `ApplicationController#set_js_rights`: inserts `<PREFIX>_RIGHTS` containing
/// ONLY the rights granted (`true`), preserving slice order.
pub fn insert_js_rights(env: &mut Map<String, Value>, key: &str, rights: &[(&str, bool)]) {
    let mut map = Map::new();
    for &(name, granted) in rights {
        if granted {
            map.insert(name.to_string(), json!(true));
        }
    }
    env.insert(key.to_string(), Value::Object(map));
}

/// `Account::Settings#calculate_inherited_setting` for a boolean setting.
/// `chain` must be ordered root-first (as returned by `page_env_store::account_chain_settings`).
/// Returns `(value, locked)`.
pub fn account_inherited_bool_locked(
    chain: &[AccountSettingRow],
    key: &str,
    default: bool,
) -> (bool, bool) {
    let mut value = default;
    for acc in chain {
        let s = Settings::parse(acc.settings.as_deref());
        let Some(raw) = s.get(key) else { continue };
        if raw.is_null() {
            continue;
        }
        match raw {
            Yaml::Hash(h) => {
                let v = h
                    .get(&Yaml::String("value".into()))
                    .or_else(|| h.get(&Yaml::String(":value".into())))
                    .map(yaml_truthy)
                    .unwrap_or(false);
                let locked = h
                    .get(&Yaml::String("locked".into()))
                    .or_else(|| h.get(&Yaml::String(":locked".into())))
                    .map(yaml_truthy)
                    .unwrap_or(false);
                if locked {
                    return (v, true);
                }
                value = v;
            }
            other => {
                value = yaml_truthy(other);
            }
        }
    }
    (value, false)
}

/// Convenience wrapper returning just the effective boolean of an inheritable account setting.
pub fn account_inherited_bool(chain: &[AccountSettingRow], key: &str, default: bool) -> bool {
    account_inherited_bool_locked(chain, key, default).0
}

/// `Account::Settings#calculate_inherited_setting` for a list of i64 IDs
/// (e.g. `rce_favorite_tool_ids`). Returns `None` if unset across the chain.
pub fn account_inherited_i64_list(chain: &[AccountSettingRow], key: &str) -> Option<Vec<i64>> {
    let mut result: Option<Vec<i64>> = None;
    for acc in chain {
        let s = Settings::parse(acc.settings.as_deref());
        let Some(raw) = s.get(key) else { continue };
        if raw.is_null() {
            continue;
        }
        let (val_yaml, locked) = match raw {
            Yaml::Hash(h) => {
                let v = h
                    .get(&Yaml::String("value".into()))
                    .or_else(|| h.get(&Yaml::String(":value".into())));
                let locked = h
                    .get(&Yaml::String("locked".into()))
                    .or_else(|| h.get(&Yaml::String(":locked".into())))
                    .map(yaml_truthy)
                    .unwrap_or(false);
                (v, locked)
            }
            other => (Some(other), false),
        };
        let parsed = match val_yaml {
            Some(Yaml::Array(items)) => Some(
                items
                    .iter()
                    .filter_map(|i| match i {
                        Yaml::Integer(n) => Some(*n),
                        Yaml::String(s) => s.parse().ok(),
                        _ => None,
                    })
                    .collect(),
            ),
            _ => None,
        };
        if locked {
            return parsed;
        }
        if parsed.is_some() {
            result = parsed;
        }
    }
    result
}

/// `Course.add_setting(..., boolean: true, default:, inherited: true)`:
/// resolves the account chain first; if locked or unset on course, returns the
/// account's value, else the course's own setting.
pub fn course_inherited_bool(
    course_settings: Option<&str>,
    account_chain: &[AccountSettingRow],
    key: &str,
    default: bool,
) -> bool {
    let (acc_val, locked) = account_inherited_bool_locked(account_chain, key, default);
    if locked {
        return acc_val;
    }
    let cs = Settings::parse(course_settings);
    match cs.get(key) {
        None | Some(Yaml::Null) => acc_val,
        Some(v) => yaml_truthy(v),
    }
}

/// `Course#large_roster?`: the course setting, defaulting to the root
/// account's `large_course_rosters`.
pub fn course_large_roster(course_settings: Option<&str>, account_chain: &[AccountSettingRow]) -> bool {
    let default = account_inherited_bool(account_chain, "large_course_rosters", false);
    course_inherited_bool(course_settings, account_chain, "large_roster", default)
}

fn yaml_truthy(v: &Yaml) -> bool {
    match v {
        Yaml::Boolean(b) => *b,
        Yaml::Null => false,
        Yaml::Integer(i) => *i != 0,
        Yaml::String(s) => !matches!(s.as_str(), "" | "false" | "0" | "no" | "off"),
        _ => true,
    }
}

/// Options for [`insert_conditional_release_js_env`].
#[derive(Clone, Debug, Default)]
pub struct ConditionalReleaseOpts {
    /// Include `active_rules` in `CONDITIONAL_RELEASE_ENV` (`includes: :active_rules`).
    /// The request time determines whether the course still inherits an account scheme.
    pub active_rules_at: Option<NaiveDateTime>,
    /// User can read or manage assignments in the course (required for `active_rules`).
    pub can_read_or_manage_assignments: bool,
}

/// `js_env(ConditionalRelease::Service.env_for(@context))` (no user argument).
///
/// Always emits `CONDITIONAL_RELEASE_SERVICE_ENABLED: bool`, and never emits
/// `CONDITIONAL_RELEASE_ENV`. Used by `wiki_pages#index` and `wiki_pages#edit`.
pub fn insert_conditional_release_service_env(
    env: &mut Map<String, Value>,
    course: &CourseEnvRow,
    account_chain: &[AccountSettingRow],
) {
    let enabled = course_inherited_bool(
        course.settings.as_deref(),
        account_chain,
        "conditional_release",
        false,
    );
    env.insert("CONDITIONAL_RELEASE_SERVICE_ENABLED".into(), json!(enabled));
}

/// `ApplicationController#conditional_release_js_env(assignment = nil, includes: [])`.
///
/// Unlike [`insert_conditional_release_service_env`], this is a **no-op** when
/// conditional release is disabled on the course. When enabled, it inserts
/// `CONDITIONAL_RELEASE_SERVICE_ENABLED: true` and (when `has_user`)
/// `CONDITIONAL_RELEASE_ENV: { course_id, stats_url, [active_rules] }`.
pub async fn insert_conditional_release_js_env(
    env: &mut Map<String, Value>,
    pool: &PgPool,
    course: &CourseEnvRow,
    account_chain: &[AccountSettingRow],
    has_user: bool,
    opts: &ConditionalReleaseOpts,
) -> Result<(), Fallback> {
    let enabled = course_inherited_bool(
        course.settings.as_deref(),
        account_chain,
        "conditional_release",
        false,
    );
    if !enabled {
        return Ok(());
    }
    env.insert("CONDITIONAL_RELEASE_SERVICE_ENABLED".into(), json!(true));
    if !has_user {
        return Ok(());
    }
    let mut cyoe = Map::new();
    cyoe.insert("course_id".into(), json!(course.id));
    cyoe.insert(
        "stats_url".into(),
        Value::String(format!("/api/v1/courses/{}/mastery_paths/stats", course.id)),
    );
    if let Some(now) = opts.active_rules_at {
        if opts.can_read_or_manage_assignments {
            let rules = build_active_rules_json(pool, course.id, now).await?;
            cyoe.insert("active_rules".into(), Value::Array(rules));
        } else {
            cyoe.insert("active_rules".into(), Value::Null);
        }
    }
    env.insert("CONDITIONAL_RELEASE_ENV".into(), Value::Object(cyoe));
    Ok(())
}

async fn build_active_rules_json(pool: &PgPool, course_id: i64, now: NaiveDateTime) -> Result<Vec<Value>, Fallback> {
    let rules = db::active_cr_rules(pool, course_id).await?;
    if rules.is_empty() {
        return Ok(vec![]);
    }
    let rule_ids: Vec<i64> = rules.iter().map(|r| r.id).collect();
    let ranges = db::active_cr_scoring_ranges(pool, &rule_ids).await?;
    let range_ids: Vec<i64> = ranges.iter().map(|r| r.id).collect();
    let sets = db::active_cr_assignment_sets(pool, &range_ids).await?;
    let set_ids: Vec<i64> = sets.iter().map(|s| s.id).collect();
    let assocs = db::active_cr_assocs(pool, &set_ids).await?;
    let trigger_ids: Vec<i64> = rules.iter().filter_map(|r| r.trigger_assignment_id).collect();
    let triggers = db::cr_trigger_assignments(pool, course_id, &trigger_ids).await?;
    use canvas_db::submissions_grading as grading;
    let mut schemes = std::collections::HashMap::new();
    let mut course = None;
    for t in &triggers {
        if !t.grading_type.as_deref().is_some_and(grading::uses_grading_standard)
            || schemes.contains_key(&t.grading_standard_id)
        {
            continue;
        }
        if course.is_none() {
            course = grading::load_grading_course(pool, course_id).await?;
        }
        let scheme = grading::resolve_grading_standard_id_or_default(
            pool,
            t.grading_standard_id,
            course.as_ref().ok_or(Fallback::NOT_FOUND)?,
            now,
        )
        .await?;
        let bounds: Map<String, Value> = scheme.grading_scheme().map(|(k, v)| (k.to_string(), json!(v))).collect();
        schemes.insert(t.grading_standard_id, Value::Object(bounds));
    }
    let mut out = Vec::with_capacity(rules.len());
    for rule in &rules {
        let mut sr_json = Vec::new();
        for sr in ranges.iter().filter(|sr| sr.rule_id == rule.id) {
            let mut set_json = Vec::new();
            for s in sets.iter().filter(|s| s.scoring_range_id == sr.id) {
                let assoc_json: Vec<Value> = assocs
                    .iter()
                    .filter(|a| a.assignment_set_id == Some(s.id))
                    .map(|a| {
                        json!({
                            "id": a.id,
                            "assignment_set_id": a.assignment_set_id,
                            "assignment_id": a.assignment_id,
                            "position": a.position,
                            "created_at": iso8601(a.created_at),
                            "updated_at": iso8601(a.updated_at),
                        })
                    })
                    .collect();
                set_json.push(json!({
                    "id": s.id,
                    "scoring_range_id": s.scoring_range_id,
                    "position": s.position,
                    "created_at": iso8601(s.created_at),
                    "updated_at": iso8601(s.updated_at),
                    "assignment_set_associations": assoc_json,
                }));
            }
            sr_json.push(json!({
                "id": sr.id,
                "rule_id": sr.rule_id,
                "lower_bound": sr.lower_bound,
                "upper_bound": sr.upper_bound,
                "position": sr.position,
                "created_at": iso8601(sr.created_at),
                "updated_at": iso8601(sr.updated_at),
                "assignment_sets": set_json,
            }));
        }
        let trigger_model = rule
            .trigger_assignment_id
            .and_then(|tid| triggers.iter().find(|t| t.id == tid))
            .map(|t| {
                json!({
                    "points_possible": t.points_possible,
                    "grading_type": t.grading_type,
                    "grading_scheme": t.grading_type.as_deref()
                        .filter(|gt| grading::uses_grading_standard(gt))
                        .and_then(|_| schemes.get(&t.grading_standard_id)),
                })
            })
            .unwrap_or(Value::Null);
        out.push(json!({
            "id": rule.id,
            "course_id": rule.course_id,
            "trigger_assignment_id": rule.trigger_assignment_id,
            "created_at": iso8601(rule.created_at),
            "updated_at": iso8601(rule.updated_at),
            "scoring_ranges": sr_json,
            "trigger_assignment_model": trigger_model,
        }));
    }
    Ok(out)
}

/// `ApplicationHelper#set_tutorial_js_env`.
///
/// Inserts `NEW_USER_TUTORIALS` and `NEW_USER_TUTORIALS_ENABLED_AT_ACCOUNT`
/// if `NEW_USER_TUTORIALS` is not already present.
pub async fn insert_tutorial_js_env(
    env: &mut Map<String, Value>,
    pool: &PgPool,
    fenv: &FlagEnv<'_>,
    shell: &Shell,
    is_course: bool,
    course_can_manage: bool,
) -> Result<(), Fallback> {
    if env.contains_key("NEW_USER_TUTORIALS") {
        return Ok(());
    }
    // `@current_user&.show_new_user_tutorial?` is nil with nobody logged in
    let user_tutorial = if shell.anonymous {
        None
    } else {
        Some(user_show_new_user_tutorial(pool, fenv, shell.user.id).await?)
    };
    let is_enabled = match (is_course && shell.flag(Owner::Root, "new_user_tutorial"), user_tutorial) {
        (false, _) => json!(false),
        (true, None) => Value::Null,
        (true, Some(u)) => json!(u && course_can_manage),
    };
    env.insert("NEW_USER_TUTORIALS".into(), json!({ "is_enabled": is_enabled }));
    env.insert(
        "NEW_USER_TUTORIALS_ENABLED_AT_ACCOUNT".into(),
        json!({ "is_enabled": user_tutorial }),
    );
    Ok(())
}

/// `User#show_new_user_tutorial?` (`app/models/user.rb:1967`).
pub async fn user_show_new_user_tutorial(
    pool: &PgPool,
    fenv: &FlagEnv<'_>,
    user_id: i64,
) -> Result<bool, Fallback> {
    let created_at = db::user_created_at(pool, user_id).await?;
    let intro = NaiveDate::from_ymd_opt(2017, 4, 22)
        .expect("valid date")
        .and_hms_opt(0, 0, 0)
        .expect("valid time");
    let Some(target) = Target::load(fenv, ContextRef::User(user_id)).await? else {
        return Ok(false);
    };
    if created_at.is_some_and(|dt| dt < intro) {
        let found = fenv.lookup(&target, "new_user_tutorial_on_off", Lookup::default()).await?;
        Ok(found.is_some_and(|f| f.state() == "on"))
    } else {
        Ok(fenv.feature_enabled(&target, "new_user_tutorial_on_off").await?)
    }
}

/// `CourseDateRange.new(course)` (`app/models/course_date_range.rb`).
pub fn course_date_range_json(course: &CourseEnvRow) -> Value {
    let restrict = course.restrict_enrollments_to_course_dates.unwrap_or(false);
    let start_at = if restrict {
        match course.start_at {
            Some(dt) => json!({ "date": iso8601(dt), "date_context": "course" }),
            None => json!({ "date": opt_iso8601(course.term_start_at), "date_context": "term" }),
        }
    } else {
        json!({ "date": opt_iso8601(course.term_start_at), "date_context": "term" })
    };
    let end_at = if restrict {
        match course.conclude_at {
            Some(dt) => json!({ "date": iso8601(dt), "date_context": "course" }),
            None => json!({ "date": opt_iso8601(course.term_end_at), "date_context": "term" }),
        }
    } else {
        json!({ "date": opt_iso8601(course.term_end_at), "date_context": "term" })
    };
    json!({ "start_at": start_at, "end_at": end_at })
}

/// `SECTION_LIST` for `wiki_pages_js_env` (`include_name: true`) or
/// `set_js_module_data` (`include_name: false`).
pub fn section_list_json(sections: &[SectionRow], include_name: bool) -> Value {
    Value::Array(
        sections
            .iter()
            .map(|s| {
                let mut m = Map::new();
                m.insert("id".into(), json!(s.id));
                if include_name {
                    m.insert("name".into(), Value::String(s.name.clone()));
                }
                m.insert("start_at".into(), opt_iso8601(s.start_at));
                m.insert("end_at".into(), opt_iso8601(s.end_at));
                m.insert(
                    "override_course_and_term_dates".into(),
                    s.restrict_enrollments_to_section_dates.map_or(Value::Null, |b| json!(b)),
                );
                Value::Object(m)
            })
            .collect(),
    )
}

/// `ApplicationController#set_student_context_cards_js_env`. `analytics_2`
/// is the course's flag (see [`super::CourseShell::analytics_2`]).
pub async fn insert_student_context_cards_js_env(
    env: &mut Map<String, Value>,
    pool: &PgPool,
    base_url: &str,
    context: ToolContext,
    account_chain_ids: &[i64],
    can_right: impl Fn(&str) -> Option<bool>,
    analytics_2: bool,
) -> Result<(), Fallback> {
    let tools = super::rce::display_hashes(
        pool,
        base_url,
        "student_context_card",
        context,
        account_chain_ids,
        &[],
        can_right,
        Some(analytics_2),
    )
    .await?;
    env.insert("STUDENT_CONTEXT_CARDS_ENABLED".into(), json!(true));
    env.insert("student_context_card_tools".into(), Value::Array(tools));
    Ok(())
}

/// `MarkDonePresenter` + `app/views/shared/_mark_as_done.html.erb`.
///
/// Returns the rendered HTML fragment (empty string when there is no
/// `must_mark_done` requirement for the viewer).
pub async fn render_mark_as_done(
    pool: &PgPool,
    course_id: i64,
    content_type: &str,
    content_id: i64,
    module_item_id: Option<&str>,
    user_id: i64,
    participate_as_student: bool,
    view_unpublished: bool,
) -> Result<String, Fallback> {
    let explicit_id: i64 = module_item_id
        .map(crate::api::paginate::ruby_to_i)
        .unwrap_or(0);
    let item = if explicit_id != 0 {
        db::find_mark_done_item_by_id(pool, explicit_id).await?
    } else {
        let items = db::find_mark_done_items_for_asset(
            pool,
            course_id,
            content_type,
            content_id,
            view_unpublished,
        )
        .await?;
        if items.len() == 1 {
            items.into_iter().next()
        } else {
            None
        }
    };
    let Some(item) = item else {
        return Ok(String::new());
    };
    if !participate_as_student {
        return Ok(String::new());
    }
    let has_req = completion_requirement_is_must_mark_done(
        item.completion_requirements.as_deref(),
        item.content_tag_id,
    )?;
    if !has_req {
        return Ok(String::new());
    }
    let reqs_met = db::module_progression_requirements_met(pool, item.context_module_id, user_id).await?;
    let checked = completion_requirement_is_must_mark_done(reqs_met.as_deref(), item.content_tag_id)?;
    let api_url = format!(
        "/api/v1/courses/{course_id}/modules/{}/items/{}/done",
        item.context_module_id, item.content_tag_id
    );
    let btn_class = if checked { "btn-success" } else { "" };
    let icon_class = if checked { "icon-complete" } else { "icon-empty" };
    let done_vis = if checked { "visible" } else { "" };
    let mark_vis = if checked { "" } else { "visible" };
    Ok(format!(
        "  <span id=\"mark-as-done-container\">\n\
         \x20   <button id=\"mark-as-done-checkbox\" class=\"btn {btn_class}\"\n\
         \x20        data-url=\"{api_url}\" data-is-checked=\"{checked}\">\n\
         \x20     <i class=\"{icon_class}\"> </i>\n\
         \x20     <span class=\"mark-done-labels\">\n\
         \x20       <span class=\"{done_vis}\">Done</span>\n\
         \x20       <span class=\"{mark_vis}\">Mark as done</span>\n\
         \x20     </span>\n\
         \x20   </button>\n\
         \x20 </span>\n"
    ))
}

fn completion_requirement_is_must_mark_done(
    yaml_str: Option<&str>,
    item_id: i64,
) -> Result<bool, Fallback> {
    let Some(raw) = yaml_str.filter(|s| !s.trim().is_empty()) else {
        return Ok(false);
    };
    let doc = crate::api::raised::yaml(raw)?;
    let canvas_core::yaml::Value::Array(entries) = doc else {
        return Ok(false);
    };
    for entry in entries {
        let id = entry.get("id").and_then(|v| match v {
            canvas_core::yaml::Value::Int(i) => Some(*i),
            _ => None,
        });
        let kind = entry.get("type").and_then(|v| match v {
            canvas_core::yaml::Value::Str(s) => Some(s.as_str()),
            _ => None,
        });
        if id == Some(item_id) && kind == Some("must_mark_done") {
            return Ok(true);
        }
    }
    Ok(false)
}

fn iso8601(t: NaiveDateTime) -> String {
    crate::api::json::time(Utc.from_utc_datetime(&t))
}

fn opt_iso8601(t: Option<NaiveDateTime>) -> Value {
    t.map_or(Value::Null, |dt| Value::String(iso8601(dt)))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn acct(id: i64, yaml: Option<&str>) -> AccountSettingRow {
        AccountSettingRow {
            id,
            parent_account_id: None,
            root_account_id: 1,
            settings: yaml.map(str::to_string),
        }
    }

    #[test]
    fn inherited_bool_respects_lock_and_override() {
        let root_locked = vec![
            acct(1, Some("---\n:conditional_release:\n  :value: true\n  :locked: true\n")),
            acct(2, Some("---\n:conditional_release:\n  :value: false\n  :locked: false\n")),
        ];
        assert_eq!(account_inherited_bool_locked(&root_locked, "conditional_release", false), (true, true));
        assert!(course_inherited_bool(Some("---\n:conditional_release: false\n"), &root_locked, "conditional_release", false));

        let root_unlocked = vec![
            acct(1, Some("---\n:conditional_release:\n  :value: false\n  :locked: false\n")),
            acct(2, Some("---\n:conditional_release:\n  :value: true\n  :locked: false\n")),
        ];
        assert_eq!(account_inherited_bool_locked(&root_unlocked, "conditional_release", false), (true, false));
        assert!(!course_inherited_bool(Some("---\n:conditional_release: false\n"), &root_unlocked, "conditional_release", false));
        assert!(course_inherited_bool(None, &root_unlocked, "conditional_release", false));
    }

    #[test]
    fn context_action_source_strings() {
        let mut m = Map::new();
        insert_context_action_source(&mut m, ContextActionSource::SpeedGrader);
        assert_eq!(m["CONTEXT_ACTION_SOURCE"], json!("speed_grader"));
    }

    #[test]
    fn js_rights_keeps_only_true_entries_in_order() {
        let mut m = Map::new();
        insert_js_rights(&mut m, "WIKI_RIGHTS", &[("read", true), ("update", false), ("create_page", true)]);
        let keys: Vec<&String> = m["WIKI_RIGHTS"].as_object().unwrap().keys().collect();
        assert_eq!(keys, vec!["read", "create_page"]);
    }
}

/// `TimeWithZone#as_json` in `Time.zone`: `Z` in UTC, else the local time
/// with its offset, the way `js_env` writes a `Time` attribute.
pub fn iso8601_in(zone: &crate::routes::calendar::tz::CalTz, time: impl Into<crate::time_parse::WideTime>) -> String {
    let time = time.into();
    let utc = time.representative;
    let wall = time.with_clock(zone.utc_to_local(utc));
    // strftime counts the BCE sign in the four-column year.
    let local = format!("{:04}-{}", wall.year, wall.representative.format("%m-%dT%H:%M:%S"));
    if zone.is_utc() {
        return format!("{local}Z");
    }
    let off = zone.offset_at_utc(utc);
    let sign = if off < 0 { '-' } else { '+' };
    let a = off.abs();
    format!("{local}{sign}{:02}:{:02}", a / 3600, (a % 3600) / 60)
}

/// Rewrites the `...Z` timestamps under `keys` of `obj` with [`iso8601_in`].
/// For a serializer that writes UTC where `js_env` would write `Time.zone`.
pub fn localize_times(obj: &mut Map<String, Value>, keys: &[&str], zone: &crate::routes::calendar::tz::CalTz) {
    if zone.is_utc() {
        return;
    }
    for k in keys {
        let Some(Value::String(s)) = obj.get(*k) else { continue };
        let Ok(t) = NaiveDateTime::parse_from_str(s, "%Y-%m-%dT%H:%M:%SZ") else { continue };
        obj.insert((*k).to_string(), Value::String(iso8601_in(zone, t)));
    }
}

/// [`localize_times`] for every `...Z` timestamp anywhere in `v`: for a
/// `js_env` value Rails builds from `Time` attributes throughout (an API
/// serializer's hash, `SECTION_LIST`).
pub fn localize_all_times(v: &mut Value, zone: &crate::routes::calendar::tz::CalTz) {
    if zone.is_utc() {
        return;
    }
    match v {
        Value::String(s) => {
            if let Ok(t) = NaiveDateTime::parse_from_str(s, "%Y-%m-%dT%H:%M:%SZ") {
                *s = iso8601_in(zone, t);
            }
        }
        Value::Array(items) => items.iter_mut().for_each(|x| localize_all_times(x, zone)),
        // a `CourseDateRange` object serializes its times in UTC
        Value::Object(map) => map
            .iter_mut()
            .filter(|(k, _)| k.as_str() != "VALID_DATE_RANGE")
            .for_each(|(_, x)| localize_all_times(x, zone)),
        _ => {}
    }
}
