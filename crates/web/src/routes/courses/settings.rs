//! `CoursesController#api_settings`, `#update_settings`, and
//! `#new_quizzes_selection_update`.

use axum::extract::{Path, Request, State};
use axum::http::StatusCode;
use axum::response::Response;
use canvas_core::yaml::{self, RubyValue, Value as YamlVal};
use canvas_db::courses_rows::{self as cdb, AccountChainRow, CourseAuditRecord, CourseFull, CourseSettingsUpdate};
use canvas_db::feature_flags::ContextRef;
use canvas_flags::{Env, Target};
use canvas_jobs::queue::{Strand, priority};
use canvas_jobs::ruby::{self as ruby_jobs, PerformableMethod, RubyJob, RubyOptions, shard_id_from_default};
use canvas_policy::enrollment_facts::GroupScope;
use canvas_policy::facts::Settings;
use canvas_policy::ids::{AccountId, CourseId, UserId};
use serde_json::{Map, Value, json};

use crate::AppState;
use crate::api::{self, ApiError, Call, Fallback, Param};
use crate::routes::courses::{
    Outcome, Perm, accept_language, english, find_course_full, require_user,
    strip_json, unauthorized,
};

pub async fn api_settings(
    State(app): State<AppState>,
    Path(course_id): Path<String>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve(app, req, move |call| api_settings_action(call, course_id, lang)).await
}

pub async fn update_settings(
    State(app): State<AppState>,
    Path(course_id): Path<String>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve_json(app, req, move |call| update_settings_action(call, course_id, lang)).await
}

pub async fn update_settings_post(
    State(app): State<AppState>,
    Path(course_id): Path<String>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    let header_override = req
        .headers()
        .get("x-http-method-override")
        .and_then(|v| v.to_str().ok())
        .map(|s| s.to_ascii_lowercase());
    api::serve_json(app, req, move |call| async move {
        let m = call
            .params
            .get("_method")
            .map(|s| s.to_ascii_lowercase())
            .or(header_override);
        if matches!(m.as_deref(), Some("put" | "patch")) {
            update_settings_action(call, course_id, lang).await
        } else {
            Err(Fallback::method_override_or_no_route(m.as_deref()))
        }
    })
    .await
}

pub async fn new_quizzes_selection_update(
    State(app): State<AppState>,
    Path(id): Path<String>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve_json(app, req, move |call| new_quizzes_selection_update_action(call, id, lang)).await
}

async fn api_settings_action(call: Call, raw: String, lang: Option<String>) -> Outcome {
    english(&call, lang.as_deref()).await?;
    // `skip_before_action :require_user, only: %i[api_settings ...]`
    let course = match find_course_full(&call, &raw, false).await? {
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
    let can_read = perm
        .ask(|p| p.grants(&p.facts.courses[&CourseId(course.id)], me.map(UserId), "read"))
        .await?;
    if !can_read {
        english_context_full(&call, &course).await?;
        return Ok(unauthorized(&call));
    }

    let json = build_course_settings_json(&call, &course).await?;
    Ok(call.json(json))
}

async fn update_settings_action(call: Call, raw: String, lang: Option<String>) -> Outcome {
    // `api_find(Course, ...)` without `get_context`: reports name no `@context`
    crate::after_write::note_no_context();
    english(&call, lang.as_deref()).await?;
    if let Some(res) = require_user(&call)? {
        return Ok(res);
    }
    let course = match find_course_full(&call, &raw, true).await? {
        Ok(c) => c,
        Err(res) => return Ok(res),
    };
    english_context_full(&call, &course).await?;

    let me = call.ctx.login.as_ref().map(|l| l.user.id);
    let scope = GroupScope {
        users: me.map(UserId).into_iter().collect(),
        courses: vec![CourseId(course.id)],
        accounts: vec![AccountId(course.account_id), AccountId(course.root_account_id)],
        ..Default::default()
    };
    let mut perm = Perm::load(&call, &scope).await?;
    let can_update = perm
        .ask(|p| {
            p.grants(
                &p.facts.courses[&CourseId(course.id)],
                me.map(UserId),
                "update_course_details",
            )
        })
        .await?;
    if !can_update {
        return Ok(unauthorized(&call));
    }

    let params = &call.params;

    let pool = call.ctx.app.db.default_pool();
    let chain = cdb::account_chain(pool, course.account_id).await?;

    // Parse existing settings YAML preserving all keys
    let mut yaml_entries = decode_settings_yaml(course.settings.as_deref())?;
    let old_entries = yaml_entries.clone();

    // Helper: set/delete a symbol key in settings YAML
    let mut set_yaml = |key: &str, val: Option<YamlVal>| {
        if let Some(pos) = yaml_entries.iter().position(|(k, _)| match k {
            YamlVal::Symbol(s) | YamlVal::Str(s) => s == key,
            _ => false,
        }) {
            match val {
                Some(v) => yaml_entries[pos].1 = v,
                None => {
                    yaml_entries.remove(pos);
                }
            }
        } else if let Some(v) = val {
            yaml_entries.push((YamlVal::Symbol(key.to_string()), v));
        }
    };

    let mut audit_changes: Map<String, Value> = Map::new();

    // 1. default_due_time
    if let Some(raw_dt) = params.get("default_due_time") {
        if !raw_dt.is_empty() {
            let norm = normalize_due_time(&call, raw_dt).await?;
            set_yaml("default_due_time", norm.map(YamlVal::Str));
        }
    }

    // 1b. default_discussion_settings (`dds_params.permit(...).to_h`)
    if let Some(Param::Hash(dds)) = params.value("default_discussion_settings") {
        let mut entries: Vec<(YamlVal, YamlVal)> = Vec::new();
        for key in [
            "anonymous_state",
            "disallow_threaded_replies",
            "require_initial_post",
            "podcast_enabled",
            "podcast_has_student_posts",
            "allow_rating",
            "only_graders_can_rate",
            "expanded",
            "expanded_locked",
            "sort_order",
            "sort_order_locked",
        ] {
            if let Some(v) = dds.get(key) {
                if let Some(yv) = scalar_param_to_yaml(v) {
                    entries.push((YamlVal::Str(key.to_string()), yv));
                }
            }
        }
        set_yaml(
            "default_discussion_settings",
            Some(YamlVal::HashWithIndifferentAccess(entries)),
        );
    }

    // `enable_course_paces` (a boolean setting); turning it off runs
    // `remove_course_pacing_overrides_if_disabled` after the save
    let mut remove_pacing_overrides = false;
    let mut inline_pacing_removal: Vec<(i64, i64, String)> = Vec::new();
    if params.has("enable_course_paces") && is_scalar_param(params.value("enable_course_paces")) {
        let b = param_to_bool(params.value("enable_course_paces"))?;
        let was = get_yaml_val(&old_entries, "enable_course_paces") == Some(&YamlVal::Bool(true));
        set_yaml("enable_course_paces", Some(YamlVal::Bool(b)));
        if was && !b
            && flag_enabled(&call, ContextRef::Account(course.root_account_id), "course_pace_remove_overrides_on_disable").await?
        {
            if call.ctx.app.test_mode {
                // `delay_if_production` runs the removal inline here: it
                // destroys overrides and recomputes due dates
                inline_pacing_removal = cdb::course_pacing_overrides(pool, course.id).await?;
            }
            remove_pacing_overrides = !call.ctx.app.test_mode;
        }
    }

    // 2. conditional_release (locked check + disabling triggers release_mastery_paths_content_in_course)
    let mut disable_conditional_release = false;
    if params.has("conditional_release") && is_scalar_param(params.value("conditional_release")) {
        let (_, locked) = resolve_inherited_bool(&chain, "conditional_release", false)?;
        if !locked {
            let b = param_to_bool(params.value("conditional_release"))?;
            let old_val = get_yaml_val(&old_entries, "conditional_release");
            if !b && old_val == Some(&YamlVal::Bool(true)) {
                if call.ctx.app.test_mode
                    && cdb::course_has_mastery_paths_only_visible_items(pool, course.id).await?
                {
                    return Err(Fallback("disable_conditional_release sync mastery paths items"));
                }
                disable_conditional_release = true;
            }
            set_yaml("conditional_release", Some(YamlVal::Bool(b)));
        }
    }

    // 3. Plain string YAML settings (`add_setting` with `boolean: false`, stored as `val.to_s.presence`)
    for str_key in [
        "allow_final_grade_override",
        "show_student_only_module_id",
        "show_teacher_only_module_id",
    ] {
        if params.has(str_key) {
            let s = params.get(str_key).unwrap_or("").to_string();
            if s.is_empty() {
                set_yaml(str_key, None);
            } else {
                set_yaml(str_key, Some(YamlVal::Str(s)));
            }
        }
    }

    // `course_color=` and `friendly_name=` (`alt_name`): plain settings here,
    // stored as `val.to_s.presence`
    for (param_name, yaml_key) in [("course_color", "course_color"), ("friendly_name", "alt_name")] {
        if params.has(param_name) {
            let v = params.get(param_name).unwrap_or("").to_string();
            set_yaml(yaml_key, (!v.is_empty()).then_some(YamlVal::Str(v)));
        }
    }

    // 4. Boolean YAML settings
    let bool_yaml_settings: &[(&str, &str)] = &[
        ("allow_student_discussion_topics", "allow_student_discussion_topics"),
        ("allow_student_forum_attachments", "allow_student_forum_attachments"),
        ("allow_student_discussion_editing", "allow_student_discussion_editing"),
        ("allow_student_discussion_reporting", "allow_student_discussion_reporting"),
        ("allow_student_anonymous_discussion_topics", "allow_student_anonymous_discussion_topics"),
        ("use_default_discussion_settings", "use_default_discussion_settings"),
        ("filter_speed_grader_by_student_group", "filter_speed_grader_by_student_group"),
        ("show_total_grade_as_points", "show_total_grade_as_points"),
        ("hide_final_grades", "hide_final_grade"),
        ("hide_distribution_graphs", "hide_distribution_graphs"),
        ("hide_sections_on_course_users_page", "hide_sections_on_course_users_page"),
        ("lock_all_announcements", "lock_all_announcements"),
        ("usage_rights_required", "usage_rights_required"),
        ("restrict_student_past_view", "restrict_student_past_view"),
        ("restrict_student_future_view", "restrict_student_future_view"),
        ("restrict_quantitative_data", "restrict_quantitative_data"),
        ("syllabus_course_summary", "syllabus_course_summary"),
        ("default_student_gradebook_view", "default_student_gradebook_view"),
    ];
    for &(param_name, yaml_key) in bool_yaml_settings {
        if params.has(param_name) && is_scalar_param(params.value(param_name)) {
            let b = param_to_bool(params.value(param_name))?;
            set_yaml(yaml_key, Some(YamlVal::Bool(b)));
        }
    }

    // 5. DB column settings
    let mut allow_student_organized_groups = course.allow_student_organized_groups;
    if params.has("allow_student_organized_groups") && is_scalar_param(params.value("allow_student_organized_groups")) {
        let b = param_to_bool(params.value("allow_student_organized_groups"))?;
        if allow_student_organized_groups != Some(b) {
            audit_changes.insert(
                "allow_student_organized_groups".into(),
                json!([allow_student_organized_groups, b]),
            );
            allow_student_organized_groups = Some(b);
        }
    }

    let mut show_announcements_on_home_page = course.show_announcements_on_home_page;
    if params.has("show_announcements_on_home_page") && is_scalar_param(params.value("show_announcements_on_home_page")) {
        let b = param_to_bool(params.value("show_announcements_on_home_page"))?;
        if show_announcements_on_home_page != Some(b) {
            audit_changes.insert(
                "show_announcements_on_home_page".into(),
                json!([show_announcements_on_home_page, b]),
            );
            show_announcements_on_home_page = Some(b);
        }
    }

    let mut home_page_announcement_limit = course.home_page_announcement_limit;
    if params.has("home_page_announcement_limit") && is_scalar_param(params.value("home_page_announcement_limit")) {
        let parsed: Option<i32> = match params.get("home_page_announcement_limit") {
            None | Some("") => None,
            Some(raw_lim) => {
                let n = crate::api::paginate::ruby_to_i(raw_lim);
                let n32 = i32::try_from(n).map_err(|_| {
                    Fallback::raised(
                        "ActiveModel::RangeError",
                        format!("{n} is out of range for ActiveModel::Type::Integer with limit 4 bytes"),
                    )
                })?;
                Some(n32)
            }
        };
        if home_page_announcement_limit != parsed {
            audit_changes.insert(
                "home_page_announcement_limit".into(),
                json!([home_page_announcement_limit, parsed]),
            );
            home_page_announcement_limit = parsed;
        }
    }

    // the homeroom columns are plain attributes here (`update_settings` runs no
    // homeroom sync), assigned in the permit list's order
    let mut homeroom_course = course.homeroom_course;
    if params.has("homeroom_course") && is_scalar_param(params.value("homeroom_course")) {
        let b = param_to_bool(params.value("homeroom_course"))?;
        if homeroom_course != b {
            audit_changes.insert("homeroom_course".into(), json!([homeroom_course, b]));
            homeroom_course = b;
        }
    }
    let mut sync_enrollments_from_homeroom = course.sync_enrollments_from_homeroom;
    if params.has("sync_enrollments_from_homeroom") && is_scalar_param(params.value("sync_enrollments_from_homeroom")) {
        let b = param_to_bool(params.value("sync_enrollments_from_homeroom"))?;
        if sync_enrollments_from_homeroom != b {
            audit_changes.insert("sync_enrollments_from_homeroom".into(), json!([sync_enrollments_from_homeroom, b]));
            sync_enrollments_from_homeroom = b;
        }
    }
    let mut homeroom_course_id = course.homeroom_course_id;
    if params.has("homeroom_course_id") && is_scalar_param(params.value("homeroom_course_id")) {
        let next = match params.get("homeroom_course_id").map(str::trim) {
            None | Some("") => None,
            Some(v) => canvas_core::id::GlobalId::parse(v).map(|g| g.local()),
        };
        if homeroom_course_id != next {
            audit_changes.insert("homeroom_course_id".into(), json!([homeroom_course_id, next]));
            homeroom_course_id = next;
        }
    }

    // `horizon_course` (the column's boolean cast: "" is nil, which the
    // NOT NULL column refuses on save)
    let mut horizon_course = Some(course.horizon_course);
    if params.has("horizon_course") && is_scalar_param(params.value("horizon_course")) {
        let next = match params.value("horizon_course") {
            None | Some(Param::Null) => None,
            Some(Param::Bool(b)) => Some(*b),
            Some(_) => {
                let raw = params.get("horizon_course").unwrap_or("");
                if raw.is_empty() {
                    None
                } else {
                    Some(!matches!(raw, "0" | "f" | "F" | "false" | "FALSE" | "off" | "OFF"))
                }
            }
        };
        if horizon_course != next {
            audit_changes.insert("horizon_course".into(), json!([horizon_course, next]));
            horizon_course = next;
        }
    }
    // `handle_horizon_activation` if `just_became_horizon_course?`
    let horizon_activated = !course.horizon_course
        && horizon_course == Some(true)
        && flag_enabled(&call, ContextRef::Account(course.account_id), "horizon_course_setting").await?;

    let col_changed = allow_student_organized_groups != course.allow_student_organized_groups
        || show_announcements_on_home_page != course.show_announcements_on_home_page
        || home_page_announcement_limit != course.home_page_announcement_limit
        || homeroom_course != course.homeroom_course
        || sync_enrollments_from_homeroom != course.sync_enrollments_from_homeroom
        || homeroom_course_id != course.homeroom_course_id
        || horizon_course != Some(course.horizon_course);
    let yaml_changed = yaml_entries != old_entries;

    // Diff settings keys for Auditors::Course: `changed_settings` walks
    // `Course.settings_options` in definition order
    for key in COURSE_SETTINGS_ORDER {
        let old_v = yaml_to_json(get_yaml_val(&old_entries, key));
        let new_v = yaml_to_json(get_yaml_val(&yaml_entries, key));
        if old_v != new_v {
            audit_changes.insert((*key).into(), json!([old_v, new_v]));
        }
    }

    let new_yaml = yaml::encode(&YamlVal::Hash(yaml_entries));
    let now = call.ctx.clock.now_naive();

    let mut tx = pool.begin().await.map_err(Fallback::after_write)?;
    if col_changed || yaml_changed {
        let upd = CourseSettingsUpdate {
            allow_student_forum_attachments: course.allow_student_forum_attachments,
            allow_student_organized_groups,
            show_announcements_on_home_page,
            home_page_announcement_limit,
            homeroom_course,
            sync_enrollments_from_homeroom,
            homeroom_course_id,
            horizon_course,
            settings_yaml: new_yaml.clone(),
            updated_at: now,
        };
        cdb::save_course_settings(&mut tx, course.id, &upd)
            .await
            .map_err(Fallback::after_write)?;
    }

    if horizon_activated {
        super::writes::enqueue_horizon_activation(&mut *tx, pool, course.id, course.root_account_id, now).await?;
    }
    if remove_pacing_overrides {
        super::writes::enqueue_remove_pacing_overrides(&mut *tx, pool, course.id, course.root_account_id, now).await?;
    }
    super::writes::remove_empty_changes(&mut audit_changes);
    if !audit_changes.is_empty() {
        let audit_data = Value::Object(audit_changes).to_string();
        let audit_uuid = random_uuid();
        let req_id = random_uuid();
        let _ = cdb::insert_course_audit_record(
            &mut tx,
            &CourseAuditRecord {
                uuid: &audit_uuid,
                account_id: course.account_id,
                course_id: course.id,
                data_json: &audit_data,
                event_source: "api",
                event_type: "updated",
                request_id: &req_id,
                user_id: me,
                created_at: now,
            },
        )
        .await
        .map_err(Fallback::after_write)?;
    }
    tx.commit().await.map_err(crate::api::Fallback::after_write)?;
    if !inline_pacing_removal.is_empty() {
        let zone = crate::time_parse::request_zone(&call.ctx).await.map_err(Fallback::after_write)?;
        super::writes::remove_pacing_overrides_inline(pool, course.id, course.root_account_id, &inline_pacing_removal, &zone, now)
            .await
            .map_err(Fallback::after_write)?;
    }

    if disable_conditional_release && !call.ctx.app.test_mode {
        let default_shard = canvas_db::default_shard_id(pool).await?;
        let shard_id = shard_id_from_default(default_shard);
        let root_gid = if default_shard == 0 {
            course.root_account_id
        } else {
            default_shard * 10_000_000_000_000 + course.root_account_id
        };
        let job = RubyJob::PerformableMethod(
            PerformableMethod::on_class(
                "ConditionalRelease::Service",
                "release_mastery_paths_content_in_course",
            )
            .arg(RubyValue::ActiveRecord { class: "Course".into(), id: course.id }),
        );
        let opts = RubyOptions {
            priority: priority::LOW,
            strand: Strand::N(
                "conditional_release_unassignment".into(),
                Some(root_gid.to_string()),
            ),
            shard_id,
            ..RubyOptions::default()
        };
        let mut conn = pool.acquire().await.map_err(crate::api::Fallback::after_write)?;
        ruby_jobs::enqueue(&mut conn, &job, &opts, now)
            .await
            .map_err(Fallback::after_write)?;
    }

    let mut updated_course = course;
    updated_course.allow_student_organized_groups = allow_student_organized_groups;
    updated_course.show_announcements_on_home_page = show_announcements_on_home_page;
    updated_course.home_page_announcement_limit = home_page_announcement_limit;
    updated_course.homeroom_course = homeroom_course;
    updated_course.sync_enrollments_from_homeroom = sync_enrollments_from_homeroom;
    updated_course.homeroom_course_id = homeroom_course_id;
    updated_course.horizon_course = horizon_course.unwrap_or(false);
    updated_course.settings = Some(new_yaml);
    updated_course.updated_at = now;

    let json = build_course_settings_json(&call, &updated_course)
        .await
        .map_err(crate::api::Fallback::after_write)?;
    Ok(call.json(json))
}

async fn new_quizzes_selection_update_action(call: Call, raw: String, lang: Option<String>) -> Outcome {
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

// ============================================================================
// `Api::V1::Course#course_settings_json(course)`
// ============================================================================

pub(crate) async fn build_course_settings_json(call: &Call, course: &CourseFull) -> Result<Value, Fallback> {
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
async fn course_image(call: &Call, course_id: i64, id: Option<&str>, url: Option<&str>) -> Result<Option<String>, Fallback> {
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

pub(crate) async fn english_context_full(call: &Call, course: &CourseFull) -> Result<(), Fallback> {
    let context = crate::api::locale::Context::Course(course.locale.as_deref(), course.account_id);
    crate::api::locale::english(&call.ctx, context).await
}

pub(crate) async fn flag_enabled(call: &Call, ctx: ContextRef, name: &str) -> Result<bool, Fallback> {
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
    let target = Target::load(&env, ctx)
        .await
        .map_err(crate::routes::courses::flag_error)?
        .ok_or_else(|| Fallback::after_write("feature flag target missing"))?;
    env.feature_enabled(&target, name)
        .await
        .map_err(crate::routes::courses::flag_error)
}

pub(crate) fn decode_settings_yaml(raw: Option<&str>) -> Result<Vec<(YamlVal, YamlVal)>, Fallback> {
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

pub(crate) fn yaml_key_to_string(k: &YamlVal) -> String {
    match k {
        YamlVal::Symbol(s) | YamlVal::Str(s) | YamlVal::BigDecimal(s) => s.clone(),
        YamlVal::Int(n) => n.to_string(),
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

fn is_scalar_param(v: Option<&Param>) -> bool {
    !matches!(v, Some(Param::List(_) | Param::Hash(_)))
}

fn scalar_param_to_yaml(v: &Param) -> Option<YamlVal> {
    match v {
        Param::Null => Some(YamlVal::Nil),
        Param::Bool(b) => Some(YamlVal::Bool(*b)),
        Param::Str(s) => Some(YamlVal::Str(s.clone())),
        Param::Num(s) => {
            if let Ok(n) = s.parse::<i64>() {
                Some(YamlVal::Int(n))
            } else if let Ok(f) = s.parse::<f64>() {
                Some(YamlVal::Float(f))
            } else {
                Some(YamlVal::Str(s.clone()))
            }
        }
        Param::List(_) | Param::Hash(_) => None,
    }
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

pub(crate) fn bool_setting(s: &Settings, key: &str, default: bool) -> Result<bool, Fallback> {
    Ok(match s.get(key) {
        None => default,
        Some(yaml_rust2::Yaml::Boolean(b)) => *b,
        Some(_) => true,
    })
}

pub(crate) fn str_setting(s: &Settings, key: &str) -> Result<Option<String>, Fallback> {
    Ok(s.get(key).and_then(yaml_scalar_to_string))
}

fn str_or_int_setting(s: &Settings, key: &str) -> Result<Option<String>, Fallback> {
    str_setting(s, key)
}

/// Resolves an `Account` inheritable boolean setting (`{ value, locked }`) across the chain
/// (chain is ordered `[account, parent, ..., root]`, so we fold from root down to account).
pub(crate) fn resolve_inherited_bool(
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

fn resolve_inherited_str(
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

pub(crate) fn course_inherited_bool(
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

fn course_inherited_str(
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

pub(crate) fn param_to_bool(v: Option<&Param>) -> Result<bool, Fallback> {
    Ok(match v {
        None | Some(Param::Null) | Some(Param::List(_)) | Some(Param::Hash(_)) => false,
        Some(Param::Bool(b)) => *b,
        Some(Param::Num(s)) => s != "0",
        Some(Param::Str(s)) => {
            let lower = s.trim().to_ascii_lowercase();
            if matches!(lower.as_str(), "yes" | "y" | "true" | "t" | "on" | "1") {
                true
            } else if matches!(lower.as_str(), "no" | "n" | "false" | "f" | "off" | "0") {
                false
            } else {
                crate::api::paginate::ruby_to_i(s) != 0
            }
        }
    })
}

/// `DefaultDueTimeHelper#normalize_due_time`: `Time.zone.parse(due_time)&.strftime("%H:%M:%S")`,
/// nil on ArgumentError.
pub(crate) async fn normalize_due_time(call: &Call, raw: &str) -> Result<Option<String>, Fallback> {
    if raw.trim().is_empty() || raw == "inherit" {
        return Ok(None);
    }
    let zone = crate::time_parse::request_zone(&call.ctx).await?;
    let t = crate::time_parse::try_parse(&zone, raw, call.ctx.clock.now_naive())?;
    Ok(t.map(|t| zone.utc_to_local(t).format("%H:%M:%S").to_string()))
}

pub(crate) fn get_yaml_val<'a>(entries: &'a [(YamlVal, YamlVal)], key: &str) -> Option<&'a YamlVal> {
    entries.iter().find_map(|(k, v)| match k {
        YamlVal::Symbol(s) | YamlVal::Str(s) if s == key => Some(v),
        _ => None,
    })
}

pub(crate) fn yaml_to_json(v: Option<&YamlVal>) -> Value {
    match v {
        None | Some(YamlVal::Nil) => Value::Null,
        Some(YamlVal::Bool(b)) => json!(*b),
        Some(YamlVal::Int(n)) => json!(*n),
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
                    _ => continue,
                };
                m.insert(ks, yaml_to_json(Some(val)));
            }
            Value::Object(m)
        }
        Some(YamlVal::Binary(_)) | Some(YamlVal::Object { .. }) => Value::Null,
    }
}

pub(crate) fn random_uuid() -> String {
    let mut bytes = [0u8; 16];
    getrandom::fill(&mut bytes).unwrap_or_default();
    bytes[6] = (bytes[6] & 0x0f) | 0x40;
    bytes[8] = (bytes[8] & 0x3f) | 0x80;
    format!(
        "{:02x}{:02x}{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}{:02x}{:02x}{:02x}{:02x}",
        bytes[0], bytes[1], bytes[2], bytes[3],
        bytes[4], bytes[5],
        bytes[6], bytes[7],
        bytes[8], bytes[9],
        bytes[10], bytes[11], bytes[12], bytes[13], bytes[14], bytes[15]
    )
}

pub(crate) fn bad_request_msg(call: &Call, msg: &str) -> Response {
    call.error(ApiError::Json(StatusCode::BAD_REQUEST, json!({ "message": msg })))
}

/// `Course.settings_options.keys`, in definition order.
pub(super) const COURSE_SETTINGS_ORDER: &[&str] = &[
    "csp_disabled", "hide_final_grade", "hide_sections_on_course_users_page", "hide_distribution_graphs",
    "allow_final_grade_override", "allow_student_discussion_topics", "allow_student_discussion_editing",
    "allow_student_forum_attachments", "allow_student_discussion_reporting", "allow_student_anonymous_discussion_topics",
    "use_default_discussion_settings", "default_discussion_settings", "show_total_grade_as_points",
    "filter_speed_grader_by_student_group", "default_student_gradebook_view", "lock_all_announcements", "large_roster",
    "course_format", "newquizzes_engine_selected", "image_id", "image_url", "banner_image_id", "banner_image_url",
    "organize_epub_by_content_type", "enable_offline_web_export", "is_public_to_auth_users",
    "overridden_course_visibility", "restrict_quantitative_data", "restrict_student_future_view",
    "restrict_student_past_view", "timetable_data", "syllabus_master_template_id", "syllabus_course_summary",
    "syllabus_updated_at", "enable_course_paces", "usage_rights_required", "course_color", "alt_name",
    "default_due_time", "conditional_release", "search_embedding_version", "show_student_only_module_id",
    "show_teacher_only_module_id", "public_syllabus", "public_syllabus_to_auth", "files_visibility",
];
