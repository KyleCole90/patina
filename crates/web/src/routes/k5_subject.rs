//! K-5 (Canvas for Elementary) subject course home page (`GET /courses/:id`,
//! `CoursesController#show` when `@context.elementary_subject_course?`).

use std::collections::HashSet;

use axum::http::{HeaderValue, header};
use axum::response::Response;
use canvas_db::courses_rows as cdb;
use canvas_db::discussions_store as ddb;
use canvas_db::feature_flags::ContextRef;
use canvas_db::grading_config_rows::{DEFAULT_GRADING_SCHEME, parse_standard_data};
use canvas_db::k5_rows as k5db;
use canvas_db::modules_rows as mdb;
use canvas_db::page_env_store as pedb;
use canvas_db::pages_store as pgdb;
use canvas_db::unported;
use canvas_flags::{Env as FlagEnv, Target as FlagTarget};
use canvas_policy::coursework_facts::load as load_coursework;
use canvas_policy::enrollment_facts::load_groups;
use canvas_policy::facts::Settings;
use canvas_policy::ids::{AccountId, CourseId, UserId};
use canvas_policy::wiki_page::{WikiScope, load_wiki};
use canvas_policy::Policy;
use canvas_serializers::discussion::{ContextKind, DiscussionNeed, DiscussionRows, DiscussionView, TopicArgs};
use canvas_serializers::{Need, Rows, Unported, View};
use chrono::{Duration, NaiveDateTime};
use serde_json::{Map, Value, json};

use crate::api::Fallback;
use crate::page::env_helpers::{course_inherited_bool, insert_tutorial_js_env};
use crate::page::{self, CourseShell, Owner, Page, Req, Shell};
use crate::policy_flags::PolicyFlags;
use crate::routes::discussions::jwt_encryption_key;

const SHOW_RIGHTS: &[&str] = &[
    "read",
    "read_as_admin",
    "manage",
    "manage_course_content_add",
    "manage_course_content_edit",
    "manage_course_content_delete",
    "manage_groups_add",
    "manage_groups_manage",
    "manage_groups_delete",
    "read_announcements",
    "use_student_view",
    "participate_as_student",
];

async fn flag_enabled_on(
    req: &Req,
    shell: &Shell,
    ctx_ref: ContextRef,
    name: &str,
) -> Result<bool, Fallback> {
    let fenv = FlagEnv {
        pool: req.ctx.app.db.default_pool(),
        registry: &req.ctx.app.flags,
        site_admin_id: Some(shell.site_admin),
        domain_root_account_id: Some(shell.root.id),
        local: req.ctx.app.test_mode,
    };
    let target = FlagTarget::load(&fenv, ctx_ref)
        .await
        .map_err(|_| Fallback("feature flag target load"))?
        .ok_or(Fallback("feature flag target missing"))?;
    fenv.feature_enabled(&target, name)
        .await
        .map_err(|_| Fallback("feature flag lookup"))
}

fn cookie_value<'a>(cookie_header: Option<&'a str>, name: &str) -> Option<&'a str> {
    let hdr = cookie_header?;
    for part in hdr.split(';') {
        let trimmed = part.trim();
        if let Some((k, v)) = trimmed.split_once('=') {
            if k.trim() == name {
                return Some(v.trim());
            }
        }
    }
    None
}

struct ObservedUsersState {
    users_json: Vec<Value>,
    selected_id: Option<i64>,
    clear_cookie_name: Option<String>,
}

fn apply_clear_observer_cookie(res: &mut Response, obs: &ObservedUsersState) {
    if let Some(ref name) = obs.clear_cookie_name {
        let val = format!("{name}=; path=/; max-age=0; expires=Thu, 01 Jan 1970 00:00:00 GMT");
        if let Ok(hv) = HeaderValue::from_str(&val) {
            res.headers_mut().append(header::SET_COOKIE, hv);
        }
    }
}

/// `ObserverEnrollmentsHelper#observed_users(@current_user, session, @context.id)`.
async fn load_course_observed_users(
    pool: &canvas_db::PgPool,
    req: &Req,
    shell: &Shell,
    cid: i64,
    cookie_hdr: Option<&str>,
) -> Result<ObservedUsersState, Fallback> {
    let me = shell.user.id;
    let root_id = shell.root.id;
    let now = req.ctx.clock.now_naive();
    let (has_own, mut obs_rows) = k5db::observed_users_for_course(pool, me, cid).await?;

    if obs_rows.len() > 1 {
        let mut keyed = Vec::with_capacity(obs_rows.len());
        for (uid, sname) in obs_rows.drain(..) {
            let k = crate::routes::calendar::ascii_collation_key(sname.as_deref().unwrap_or(""))
                .ok_or(Fallback("non-ASCII observed user sort"))?;
            keyed.push((k, uid, sname));
        }
        keyed.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.cmp(&b.1)));
        obs_rows = keyed.into_iter().map(|(_, uid, sname)| (uid, sname)).collect();
    }

    let mut uids: Vec<i64> = Vec::with_capacity(obs_rows.len() + usize::from(has_own));
    if has_own {
        uids.push(me);
    }
    for (uid, _) in &obs_rows {
        if !uids.contains(uid) {
            uids.push(*uid);
        }
    }

    let cookie_name = format!("k5_observed_user_for_{me}");
    let cookie_val = cookie_value(cookie_hdr, &cookie_name);
    let selected_id = cookie_val
        .and_then(|v| v.parse::<i64>().ok())
        .filter(|id| uids.contains(id))
        .or_else(|| uids.first().copied());
    let clear_cookie_name =
        if cookie_val.is_some() && selected_id.is_some() && selected_id == uids.first().copied() {
            Some(cookie_name)
        } else {
            None
        };

    if uids.is_empty() {
        return Ok(ObservedUsersState {
            users_json: vec![],
            selected_id: None,
            clear_cookie_name,
        });
    }

    let need = Need {
        course: Some(cid),
        users: uids.clone(),
        viewer: Some(me),
        ..Need::default()
    };
    let srows = Rows::load(pool, &need, root_id).await?;
    let sscope = srows.policy_scope(Some(me), root_id);
    let sfacts = load_groups(pool, &sscope).await?;
    let mut sflags = PolicyFlags::new(&req.ctx.app.flags);
    let senv = FlagEnv {
        pool,
        registry: &req.ctx.app.flags,
        site_admin_id: Some(shell.site_admin),
        domain_root_account_id: Some(root_id),
        local: req.ctx.app.test_mode,
    };
    let includes = vec!["avatar_url".to_string()];
    let excludes = vec!["pseudonym".to_string()];
    let origin = req.base_url();
    let users_json: Result<Vec<Value>, Unported> = sflags
        .settle(&senv, |f| {
            let p = Policy::new(&sfacts, f, now);
            let view = View {
                p: &p,
                rows: &srows,
                viewer: Some(me),
                domain_root: root_id,
                origin: &origin,
            };
            let mut out = Vec::with_capacity(uids.len());
            for &uid in &uids {
                let uj = view.user_json(&canvas_serializers::user::UserArgs {
                    user: uid,
                    includes: &includes,
                    course: Some(cid),
                    enrollments: None,
                    excludes: &excludes,
                })?;
                out.push(Value::Object(uj));
            }
            Ok(out)
        })
        .await?;

    Ok(ObservedUsersState {
        users_json: users_json?,
        selected_id,
        clear_cookie_name,
    })
}

/// `Account#self_enrollment_allowed?`: nearest account with non-blank `self_enrollment` setting.
/// `chain` is ordered from course's account up to root (`account_chain_settings` is root first).
fn self_enrollment_allowed(chain_root_first: &[pedb::AccountSettingRow], has_sis_id: bool) -> bool {
    for row in chain_root_first.iter().rev() {
        let s = Settings::parse(row.settings.as_deref());
        let blank = match s.get("self_enrollment") {
            None => true,
            Some(yaml_rust2::Yaml::Null) => true,
            Some(yaml_rust2::Yaml::Boolean(false)) => true,
            Some(yaml_rust2::Yaml::String(st)) => st.trim().is_empty(),
            _ => false,
        };
        if blank {
            continue;
        }
        return match s.word("self_enrollment") {
            Some("any") => true,
            Some("manually_created") => !has_sis_id,
            _ => false,
        };
    }
    false
}

/// `CoursesController#show` for `@context.elementary_subject_course?`.
pub(crate) async fn course_show_k5_subject(
    req: Req,
    shell: Shell,
    cid: i64,
    course: cdb::CourseFull,
    cookie_header: Option<String>,
) -> Result<Response, Fallback> {
    if shell.fake_student() {
        return Err(Fallback("student view masquerade bar"));
    }
    let pool = req.ctx.app.db.default_pool();
    if unported::account_notifications(pool).await? {
        return Err(Fallback("courses#show global announcements"));
    }
    if course.workflow_state == "created" {
        return Err(Fallback("courses#show claim created course"));
    }
    if course.horizon_course || course.homeroom_course {
        return Err(Fallback("horizon or homeroom course"));
    }
    if course.license.as_deref().is_some_and(|l| !l.is_empty() && l != "private") {
        return Err(Fallback("courses#show public license banner"));
    }
    if flag_enabled_on(
        &req,
        &shell,
        ContextRef::Account(course.account_id),
        "intelligent_insights_modernisation",
    )
    .await?
    {
        return Err(Fallback("courses#show intelligent_insights_modernisation"));
    }
    if cdb::course_has_tag_overrides(pool, cid).await? {
        return Err(Fallback("courses#show differentiation tag converter"));
    }

    let ctx = CourseShell::load_k5(&req, &shell, cid, SHOW_RIGHTS).await?;
    if !ctx.elementary_subject() {
        return Err(Fallback("not k5 subject course"));
    }
    let can_read = ctx.can("read");
    let can_read_as_admin = ctx.can("read_as_admin");
    if !can_read && can_read_as_admin {
        return Ok(crate::redirect::found(&format!("/courses/{cid}/settings")));
    }
    if !can_read {
        return Err(Fallback("courses#show not authorized"));
    }

    let me = shell.user.id;
    let now = req.ctx.clock.now_naive();
    let base_url = req.base_url();

    // Check pending enrollment invitation banner (`shared/dashboard_invitation`)
    let facts = cdb::course_home_facts(pool, cid, course.account_id, me, now).await?;
    if facts.has_pending_enrollment {
        return Err(Fallback("courses#show pending enrollment"));
    }

    let obs = load_course_observed_users(pool, &req, &shell, cid, cookie_header.as_deref()).await?;
    let observee_selected = obs.selected_id.is_some_and(|id| id != me);
    let enrollment = k5db::first_course_enrollment_detail(
        pool,
        cid,
        me,
        observee_selected.then(|| obs.selected_id.unwrap()),
    )
    .await?;

    let is_available = course.workflow_state == "available";
    let is_published = is_available || course.workflow_state == "completed";
    let is_student = is_available && cdb::user_is_student_in_course(pool, cid, me).await?;
    let is_student_or_fake_student =
        is_available && k5db::user_is_student_or_fake_student(pool, cid, me).await?;
    let is_instructor =
        cdb::course_user_is_instructor(pool, cid, me).await? || can_read_as_admin;

    let course_name = course.name.clone().unwrap_or_default();
    let course_code = course.course_code.clone().unwrap_or_else(|| course_name.clone());
    let cs = Settings::parse(course.settings.as_deref());
    let friendly_name = cs
        .str("alt_name")
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    let nickname = match friendly_name {
        Some(f) => Some(f),
        None => cdb::course_nickname_for_user(pool, me, cid).await?,
    };
    let display_name = nickname.as_deref().unwrap_or(&course_name);

    let email = cdb::user_primary_email(pool, me).await?;
    let can_add_observee = shell
        .facts
        .observation_links
        .iter()
        .any(|&(o, _)| o == shell.me());

    // `planner_enabled?`: limited access flag is already guarded in CourseShell::load_k5
    let roles = shell.roles();
    let is_observer_role = roles.contains(&"observer");
    let planner_enabled =
        k5db::user_has_student_enrollment(pool, me).await? || is_observer_role;

    // Classic hidden modules (`load_modules` + `_content_next`)
    // If a student visits a course with modules and missing progressions that have
    // completion requirements or prerequisites, defer to Rails so progression evaluation
    // runs before rendering `_content_next`.
    let course_mods = mdb::course_modules(pool, cid, can_read_as_admin).await?;
    let mut needs_student_prog_eval = false;
    if is_student && !course_mods.is_empty() {
        let mod_ids: Vec<i64> = course_mods.iter().map(|m| m.id).collect();
        let progs = mdb::progressions_for_user(pool, me, &mod_ids).await?;
        let prog_mids: HashSet<i64> =
            progs.iter().filter_map(|p| p.context_module_id).collect();
        if mod_ids.iter().any(|mid| !prog_mids.contains(mid)) {
            let has_reqs_or_prereqs = course_mods.iter().any(|m| {
                m.completion_requirements
                    .as_deref()
                    .is_some_and(|s| !s.trim().is_empty() && s.trim() != "--- []")
                    || m.prerequisites
                        .as_deref()
                        .is_some_and(|s| !s.trim().is_empty() && s.trim() != "--- []")
            });
            if has_reqs_or_prereqs {
                return Err(Fallback("courses#show k5 modules student progression"));
            }
            needs_student_prog_eval = true;
        }
    }

    let m = crate::routes::modules::progression::course_home_classic_k5(&req, &shell, cid).await?;

    // Course settings: images, color, hide_final_grades, restrict_quantitative_data
    if cs.get("image_id").is_some_and(|v| !v.is_null())
        || cs.get("banner_image_id").is_some_and(|v| !v.is_null())
    {
        return Err(Fallback("courses#show k5 attachment image"));
    }
    let image_url = cs
        .str("image_url")
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    let banner_image_url = cs
        .str("banner_image_url")
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    let course_color = cs
        .str("course_color")
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    let hide_final_grades = cs.truthy("hide_final_grade");

    let account_chain_asc = cdb::account_chain(pool, course.account_id).await?;
    let account_chain_root_first = pedb::account_chain_settings(pool, course.account_id).await?;

    // `restrict_quantitative_data?(@current_user)` (check_extra_permissions: false)
    let rqd_flag = flag_enabled_on(
        &req,
        &shell,
        ContextRef::Account(course.root_account_id),
        "restrict_quantitative_data",
    )
    .await?;
    let rqd_setting = course_inherited_bool(
        course.settings.as_deref(),
        &account_chain_root_first,
        "restrict_quantitative_data",
        false,
    );
    let rqd_for_user = if rqd_flag && rqd_setting {
        // Never restrict quantitative data for account admins (`account.grants_right?(user, :manage)`)
        let scope = canvas_policy::load::Scope {
            users: vec![UserId(me)],
            accounts: account_chain_asc.iter().map(|a| AccountId(a.id)).collect(),
            courses: vec![],
        };
        let afacts = canvas_policy::load::load(pool, &scope).await?;
        let fenv = FlagEnv {
            pool,
            registry: &req.ctx.app.flags,
            site_admin_id: Some(shell.site_admin),
            domain_root_account_id: Some(shell.root.id),
            local: req.ctx.app.test_mode,
        };
        let is_account_admin: bool = PolicyFlags::new(&req.ctx.app.flags)
            .settle(&fenv, |fl| {
                let p = Policy::new(&afacts, fl, now);
                p.grants(&afacts.accounts[&AccountId(course.account_id)], Some(UserId(me)), "manage")
            })
            .await?;
        !is_account_admin
    } else {
        false
    };

    // `grading_standard_or_default`
    let course_concluded = course.workflow_state == "completed"
        || course.conclude_at.is_some_and(|dt| dt < now);
    let gs_id = course.grading_standard_id.or_else(|| {
        if course_concluded {
            None
        } else {
            account_chain_asc.iter().find_map(|a| a.grading_standard_id)
        }
    });
    let (grading_scheme_val, points_based, scaling_factor) = if let Some(id) = gs_id {
        if let Some(gs) = k5db::grading_standard_by_id(pool, id).await? {
            let parsed = parse_standard_data(gs.data.as_deref(), gs.version)
                .ok_or(Fallback("k5 grading standard data yaml"))?;
            let arr: Vec<Value> = parsed.into_iter().map(|(k, v)| json!([k, v])).collect();
            (Value::Array(arr), gs.points_based, gs.scaling_factor)
        } else {
            let arr: Vec<Value> = DEFAULT_GRADING_SCHEME
                .iter()
                .map(|(k, v)| json!([k, v]))
                .collect();
            (Value::Array(arr), false, 1.0)
        }
    } else {
        let arr: Vec<Value> = DEFAULT_GRADING_SCHEME
            .iter()
            .map(|(k, v)| json!([k, v]))
            .collect();
        (Value::Array(arr), false, 1.0)
    };

    // `outcome_proficiency` (`CoursesController#show:2740`:
    // checks course-level only when `account_level_mastery_scales` is enabled)
    let mastery_scales = shell.flag(Owner::Root, "account_level_mastery_scales");
    let mut proficiency_id = if mastery_scales {
        k5db::active_outcome_proficiency_id(pool, "Course", cid).await?
    } else {
        None
    };
    if proficiency_id.is_none() {
        for acct in &account_chain_asc {
            if let Some(id) = k5db::active_outcome_proficiency_id(pool, "Account", acct.id).await? {
                proficiency_id = Some(id);
                break;
            }
        }
    }
    let outcome_proficiency = if let Some(pid) = proficiency_id {
        let ratings = k5db::outcome_proficiency_ratings(pool, pid).await?;
        let rjson: Vec<Value> = ratings
            .into_iter()
            .map(|r| {
                json!({
                    "description": r.description,
                    "points": r.points,
                    "mastery": r.mastery,
                    "color": r.color,
                })
            })
            .collect();
        json!({ "ratings": rjson })
    } else if mastery_scales {
        // Rails calls `OutcomeProficiency.find_or_create_default!(root_account)` here.
        return Err(Fallback("k5 create default outcome proficiency"));
    } else {
        Value::Null
    };

    // `course_overview` (`wiki.front_page`)
    let (overview_body, overview_url, overview_can_edit) = load_course_overview(
        pool, &req, &shell, &course, cid, me, now,
    )
    .await?;

    // `latest_announcement`
    let latest_announcement = if ctx.can("read_announcements") {
        load_latest_announcement(pool, &req, &shell, &ctx, cid, me, now).await?
    } else {
        Value::Null
    };

    // `self_enrollment`
    let self_enrollment_enabled = course.self_enrollment == Some(true)
        && self_enrollment_allowed(&account_chain_root_first, course.sis_source_id.is_some());
    let enroll_active = enrollment.as_ref().is_some_and(|e| e.workflow_state == "active");
    let (self_enroll_opt, self_enroll_url) = if is_available
        && self_enrollment_enabled
        && course.open_enrollment == Some(true)
        && !enroll_active
    {
        let code = k5db::course_self_enrollment_code(pool, cid)
            .await?
            .ok_or(Fallback("k5 self enrollment generate code"))?;
        (json!("enroll"), json!(format!("{base_url}/enroll/{code}")))
    } else if let Some(ref e) = enrollment
        && e.self_enrolled == Some(true)
        && e.workflow_state == "active"
    {
        (
            json!("unenroll"),
            json!(format!("/courses/{cid}/self_unenrollment/{}", e.uuid)),
        )
    } else {
        (Value::Null, Value::Null)
    };

    let has_active_groups = k5db::course_has_active_groups(pool, cid).await?;
    let tabs_json = ctx.subject_tabs_json(has_active_groups);
    let has_wiki_pages = k5db::course_has_wiki_pages(pool, course.wiki_id).await?;
    let has_syllabus_body = course
        .syllabus_body
        .as_deref()
        .is_some_and(|s| !s.trim().is_empty());
    let student_outcome_gradebook_enabled = flag_enabled_on(
        &req,
        &shell,
        ContextRef::Course(cid),
        "student_outcome_gradebook",
    )
    .await?;
    let show_immersive_reader = flag_enabled_on(
        &req,
        &shell,
        ContextRef::Account(course.root_account_id),
        "immersive_reader_wiki_pages",
    )
    .await?
        || flag_enabled_on(
            &req,
            &shell,
            ContextRef::User(me),
            "user_immersive_reader_wiki_pages",
        )
        .await?;

    // Build ENV in Rails' exact key order
    let mut env = Map::new();
    env.insert(
        "OBSERVER_OPTIONS".into(),
        json!({
            "OBSERVED_USERS_LIST": obs.users_json,
            "CAN_ADD_OBSERVEE": can_add_observee,
        }),
    );
    env.insert("INCOMPLETE_REGISTRATION".into(), Value::Null);
    env.insert("USER_EMAIL".into(), json!(email));
    let fenv = FlagEnv {
        pool,
        registry: &req.ctx.app.flags,
        site_admin_id: Some(shell.site_admin),
        domain_root_account_id: Some(shell.root.id),
        local: req.ctx.app.test_mode,
    };
    insert_tutorial_js_env(&mut env, pool, &fenv, &shell, true, ctx.can("manage")).await?;

    let course_env_obj = json!({
        "id": cid.to_string(),
        "long_name": format!("{course_name} - {course_code}"),
        "pages_url": format!("{base_url}/courses/{cid}/pages"),
        "is_student": is_student,
        "is_instructor": is_instructor,
        "is_published": is_published,
        "name": display_name,
        "image_url": image_url,
        "banner_image_url": banner_image_url,
        "color": course_color,
        "course_overview": {
            "body": overview_body,
            "url": overview_url,
            "canEdit": overview_can_edit,
        },
        "hide_final_grades": hide_final_grades,
        "student_outcome_gradebook_enabled": student_outcome_gradebook_enabled,
        "outcome_proficiency": outcome_proficiency,
        "show_student_view": ctx.can("use_student_view"),
        "student_view_path": format!("/courses/{cid}/student_view/1"),
        "settings_path": format!("/courses/{cid}/settings"),
        "groups_path": format!("/courses/{cid}/groups"),
        "latest_announcement": latest_announcement,
        "has_wiki_pages": has_wiki_pages,
        "has_syllabus_body": has_syllabus_body,
        "is_student_or_fake_student": is_student_or_fake_student,
        "self_enrollment": {
            "option": self_enroll_opt,
            "url": self_enroll_url,
        },
    });
    env.insert("COURSE".into(), course_env_obj);
    if cs.truthy("show_announcements_on_home_page") && ctx.can("read_announcements") {
        let limit = cs
            .get("home_page_announcement_limit")
            .and_then(|v| v.as_i64())
            .unwrap_or(3);
        env.insert("SHOW_ANNOUNCEMENTS".into(), json!(true));
        env.insert("ANNOUNCEMENT_LIMIT".into(), json!(limit));
    }

    // Split `m.env`: pre-view `load_modules` keys go before K5 keys; view keys go after
    const VIEW_MOD_KEYS: &[&str] = &[
        "COLLAPSED_MODULES",
        "IS_STUDENT",
        "COURSE_ID",
        "PUBLISH_MENU_PROGRESS_ID",
        "NO_MODULE_PROGRESSIONS",
        "FEATURE_MODULES_PERF",
        "EXPANDED_MODULES",
    ];
    let mut post_mod_env = Map::new();
    for (k, v) in m.env {
        if VIEW_MOD_KEYS.contains(&k.as_str()) {
            post_mod_env.insert(k, v);
        } else {
            env.insert(k, v);
        }
    }

    let manage_groups = ctx.can("manage_groups_add")
        || ctx.can("manage_groups_manage")
        || ctx.can("manage_groups_delete");
    env.insert(
        "PERMISSIONS".into(),
        json!({
            "manage": ctx.can("manage"),
            "manage_groups": manage_groups,
            "read_as_admin": can_read_as_admin,
            "read_announcements": ctx.can("read_announcements"),
        }),
    );
    env.insert("STUDENT_PLANNER_ENABLED".into(), json!(planner_enabled));
    env.insert("TABS".into(), Value::Array(tabs_json));
    env.insert("OBSERVED_USERS_LIST".into(), Value::Array(obs.users_json.clone()));
    env.insert("TAB_CONTENT_ONLY".into(), json!(false));
    env.insert("SHOW_IMMERSIVE_READER".into(), json!(show_immersive_reader));
    env.insert("GRADING_SCHEME".into(), grading_scheme_val);
    env.insert("POINTS_BASED".into(), json!(points_based));
    env.insert("SCALING_FACTOR".into(), json!(scaling_factor));
    env.insert("RESTRICT_QUANTITATIVE_DATA".into(), json!(rqd_for_user));
    for (k, v) in post_mod_env {
        env.insert(k, v);
    }

    // Side effects (ONLY after all fallbacks!)
    if needs_student_prog_eval {
        for cm in &course_mods {
            let root_acc = cm.root_account_id.unwrap_or(course.root_account_id);
            let _ = mdb::create_progression_if_missing(pool, cm.id, me, root_acc, now).await;
        }
    }
    let _ = cdb::log_course_asset_access(
        pool,
        me,
        cid,
        course.root_account_id,
        &format!("home:course_{cid}"),
        "home",
        "other",
        enrollment.as_ref().map(|e| e.r#type.as_str()),
        Some(&course_name),
        now,
    )
    .await;

    // Atom feed `<link>` in `<head>`
    let feed_code = if let Some(ref e) = enrollment {
        Some(format!("enrollment_{}", e.uuid))
    } else if is_available {
        cdb::course_uuid(pool, cid)
            .await?
            .map(|u| format!("course_{u}"))
    } else {
        None
    };
    let head_extra = match feed_code {
        Some(fc) => format!(
            "<link rel=\"alternate\" type=\"application/atom+xml\" title=\"Course Atom Feed\" href=\"/feeds/courses/{fc}.atom\" />"
        ),
        None => String::new(),
    };

    let content = format!(
        "<div id=\"course_home_content\">\n  <div id=\"course-dashboard-container\"></div>\n  <div id=\"k5-modules-container\" style=\"display: none; padding-top: 17px;\">\n    {}\n  </div>\n</div>\n<div id=\"wizard_box\"></div>",
        m.content
    );

    let mut css_bundles = ctx.k5_css_bundles(&shell);
    css_bundles.push("dashboard");
    if planner_enabled {
        css_bundles.push("react_todo_sidebar");
    }
    css_bundles.extend([
        "k5_common",
        "k5_course",
        "content_next",
        "context_modules2",
        "grade_summary",
        "course_show",
        "react_files",
        "context_modules",
    ]);
    if m.can_add_or_edit {
        css_bundles.push("select_content_dialog");
    }

    let mut js_bundles = vec![
        "k5_course",
        "context_modules",
        "course",
        "course_show",
        "module_student_view_peer_reviews",
        "module_dnd",
    ];
    if !m.instui_header {
        js_bundles.push("context_modules_publish_menu");
    }
    js_bundles.push("context_modules_publish_icon");
    if m.can_add_or_edit {
        js_bundles.push("select_content_dialog");
    }

    let student_view_button = ctx
        .can("use_student_view")
        .then(|| format!("/courses/{cid}/student_view/1"));
    let page = ctx.page_k5_subject_home(Page {
        title: Some(display_name.to_string()),
        js_bundles,
        css_bundles,
        env,
        crumbs: vec![],
        active_tab: Some("home"),
        content,
        right_side: None,
        head_extra,
        keyboard_navigation: m.keyboard_navigation,
        student_view_button,
        ..Page::default()
    });
    let mut res = page::render(&req, &shell, page).await?;
    apply_clear_observer_cookie(&mut res, &obs);
    Ok(res)
}

async fn load_course_overview(
    pool: &canvas_db::PgPool,
    req: &Req,
    shell: &Shell,
    course: &cdb::CourseFull,
    cid: i64,
    me: i64,
    now: NaiveDateTime,
) -> Result<(Value, Value, Value), Fallback> {
    let Some(wid) = course.wiki_id else {
        return Ok((Value::Null, Value::Null, Value::Null));
    };
    let Some(wiki) = pgdb::find_wiki(pool, wid).await? else {
        return Ok((Value::Null, Value::Null, Value::Null));
    };
    let url_val = wiki
        .front_page_url
        .as_deref()
        .map_or(Value::Null, |u| json!(u));
    let Some(fp_url) = wiki.get_front_page_url() else {
        return Ok((Value::Null, url_val, Value::Null));
    };
    let Some(pg) = pgdb::find_page_by_urls(pool, wid, &[fp_url.to_string()], false).await? else {
        // Wiki#front_page creates a temp_record when has_no_front_page is false
        // and the target page doesn't exist in DB yet.
        return Err(Fallback("k5 course overview temp front page"));
    };
    if pg.workflow_state == "deleted" {
        return Err(Fallback("k5 course overview deleted front page"));
    }
    let body_val = pg.body.as_deref().map_or(Value::Null, |b| json!(b));

    let wscope = WikiScope {
        users: vec![UserId(me)],
        accounts: vec![
            AccountId(shell.site_admin),
            AccountId(shell.root.id),
            AccountId(course.account_id),
            AccountId(course.root_account_id),
        ],
        courses: vec![CourseId(cid)],
        wikis: vec![wid],
        wiki_pages: vec![pg.id],
        ..Default::default()
    };
    let wfacts = load_wiki(pool, &wscope).await?;
    let fenv = FlagEnv {
        pool,
        registry: &req.ctx.app.flags,
        site_admin_id: Some(shell.site_admin),
        domain_root_account_id: Some(shell.root.id),
        local: req.ctx.app.test_mode,
    };
    let can_update: bool = PolicyFlags::new(&req.ctx.app.flags)
        .settle(&fenv, |fl| {
            let p = Policy::new(&wfacts, fl, now);
            let wp = p.wiki_page(pg.id);
            p.grants(wp, Some(UserId(me)), "update")
                || p.grants(wp, Some(UserId(me)), "update_content")
        })
        .await?;
    let restricted = if can_update {
        k5db::wiki_page_content_restricted(pool, pg.id).await?
    } else {
        false
    };
    Ok((body_val, url_val, json!(can_update && !restricted)))
}

async fn load_latest_announcement(
    pool: &canvas_db::PgPool,
    req: &Req,
    shell: &Shell,
    ctx: &CourseShell,
    cid: i64,
    me: i64,
    now: NaiveDateTime,
) -> Result<Value, Fallback> {
    let start_date = (now - Duration::days(14))
        .date()
        .and_hms_opt(0, 0, 0)
        .expect("midnight");
    let end_date = start_date + Duration::days(28);
    let skip_filter = ctx.can("read_as_admin")
        || ctx.can("manage_course_content_add")
        || ctx.can("manage_course_content_edit")
        || ctx.can("manage_course_content_delete")
        || k5db::user_observing_full_course(pool, cid, me).await?;

    let mut user_and_observed = vec![me];
    let mut visible_ungraded_ids = vec![];
    if !skip_filter {
        let obs = ddb::user_observer_associated_ids(pool, me, &[cid]).await?;
        for (_, sid) in obs {
            if !user_and_observed.contains(&sid) {
                user_and_observed.push(sid);
            }
        }
        visible_ungraded_ids =
            ddb::ungraded_discussion_topics_visible(pool, &user_and_observed, &[cid]).await?;
    }

    let cands = k5db::k5_latest_announcement_candidates(
        pool,
        cid,
        start_date,
        end_date,
        skip_filter,
        &visible_ungraded_ids,
        &user_and_observed,
    )
    .await?;
    if cands.len() >= 2 && cands[0].effective_date == cands[1].effective_date {
        return Err(Fallback("k5 latest announcement tie"));
    }
    let Some(cand) = cands.first() else {
        return Ok(Value::Null);
    };

    let drows = DiscussionRows::load(
        pool,
        &DiscussionNeed {
            topics: vec![cand.id],
            viewer: Some(me),
            include_assignment: true,
            include_context_enrollment_feed_code: false,
            batch_mode: false,
            ..DiscussionNeed::default()
        },
        shell.root.id,
        now,
    )
    .await?;
    let (gs, cw, mut fs) = drows.policy_scopes(Some(me), shell.root.id);
    let mut facts = if !fs.attachments.is_empty() || !fs.folders.is_empty() {
        fs.users.extend(gs.users.iter().copied());
        fs.accounts.extend(gs.accounts.iter().copied());
        fs.courses.extend(gs.courses.iter().copied());
        fs.groups.extend(gs.groups.iter().copied());
        canvas_policy::files_facts::load_files(pool, &fs).await?
    } else {
        load_groups(pool, &gs).await?
    };
    load_coursework(pool, &mut facts, &cw).await?;
    if drows
        .topics
        .get(&cand.id)
        .is_some_and(|t| t.could_be_locked)
    {
        facts.wiki.module_locks = canvas_policy::module_lock::load_module_locks(
            pool,
            &[("DiscussionTopic", cand.id)],
            &[UserId(me)],
        )
        .await?;
    }
    let enc_key = req
        .ctx
        .app
        .encryption_keys
        .first()
        .map(String::as_str)
        .ok_or(Fallback("no encryption key"))?;
    let jwt_key = jwt_encryption_key()?;
    let targs = TopicArgs {
        context: Some(ContextKind::Course(cid)),
        ..TopicArgs::default()
    };
    let fenv = FlagEnv {
        pool,
        registry: &req.ctx.app.flags,
        site_admin_id: Some(shell.site_admin),
        domain_root_account_id: Some(shell.root.id),
        local: req.ctx.app.test_mode,
    };
    let mut pflags = PolicyFlags::new(&req.ctx.app.flags);
    let obj = pflags
        .settle(&fenv, |fl| -> Result<Map<String, Value>, Fallback> {
            let p = Policy::new(&facts, fl, now);
            let v = View {
                p: &p,
                rows: &drows.base,
                viewer: Some(me),
                domain_root: shell.root.id,
                origin: &shell.base_url,
            };
            let dv = DiscussionView {
                view: &v,
                rows: &drows,
                encryption_key: enc_key,
                jwt_key,
            };
            dv.discussion_topic_api_json(cand.id, &targs)
                .map_err(|e| Fallback(e.0))
        })
        .await??;
    Ok(Value::Object(obj))
}

#[cfg(test)]
mod tests {
    use super::{cookie_value, self_enrollment_allowed};
    use canvas_db::page_env_store::AccountSettingRow;

    fn acct(id: i64, settings: Option<&str>) -> AccountSettingRow {
        AccountSettingRow {
            id,
            parent_account_id: None,
            root_account_id: 1,
            settings: settings.map(str::to_string),
        }
    }

    #[test]
    fn cookie_value_parses_k5_observer_cookie() {
        assert_eq!(
            cookie_value(Some("a=1; k5_observed_user_for_9=42; b=2"), "k5_observed_user_for_9"),
            Some("42")
        );
        assert_eq!(cookie_value(Some("a=1"), "k5_observed_user_for_9"), None);
        assert_eq!(cookie_value(None, "k5_observed_user_for_9"), None);
    }

    #[test]
    fn self_enrollment_allowed_inherits_nearest_non_blank() {
        let chain = vec![
            acct(1, Some("---\n:self_enrollment: any\n")),
            acct(2, Some("---\n:enable_as_k5_account:\n  :value: true\n")),
        ];
        assert!(self_enrollment_allowed(&chain, true));

        let manual = vec![
            acct(1, Some("---\n:self_enrollment: manually_created\n")),
            acct(2, None),
        ];
        assert!(self_enrollment_allowed(&manual, false));
        assert!(!self_enrollment_allowed(&manual, true));

        let blocked = vec![
            acct(1, Some("---\n:self_enrollment: any\n")),
            acct(2, Some("---\n:self_enrollment: none\n")),
        ];
        assert!(!self_enrollment_allowed(&blocked, false));
    }
}
