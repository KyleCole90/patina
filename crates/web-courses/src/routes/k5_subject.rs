//! K-5 (Canvas for Elementary) subject course home page (`GET /courses/:id`,
//! `CoursesController#show` when `@context.elementary_subject_course?`).

use crate::routes::courses::home_html;

use axum::http::{HeaderValue, header};
use axum::response::Response;
use canvas_db::courses_rows as cdb;
use canvas_db::discussions_store as ddb;
use canvas_db::feature_flags::ContextRef;
use canvas_db::grading_config_rows::{DEFAULT_GRADING_SCHEME, parse_standard_data};
use canvas_db::k5_rows as k5db;
use canvas_db::page_env_store as pedb;
use canvas_db::pages_store as pgdb;
use canvas_flags::{Env as FlagEnv, Target as FlagTarget};
use canvas_policy::coursework_facts::load as load_coursework;
use canvas_policy::enrollment_facts::load_groups;
use canvas_policy::facts::Settings;
use canvas_policy::ids::{AccountId, CourseId, UserId};
use canvas_policy::wiki_page::{WikiScope, load_wiki};
use canvas_policy::Policy;
use canvas_serializers::discussion::{ContextKind, DiscussionNeed, DiscussionRows, DiscussionView, TopicArgs};
use canvas_serializers::{Need, Rows, ProjectionError, View};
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
    "manage_tags_add",
    "manage_tags_manage",
    "manage_tags_delete",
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
    let target = FlagTarget::existing(&fenv, ctx_ref)
        .await
        .map_err(crate::api::raised::db_err)?;
    fenv.feature_enabled(&target, name)
        .await
        .map_err(crate::api::raised::db_err)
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

pub(crate) struct ObservedUsersState {
    pub(crate) users_json: Vec<Value>,
    pub(crate) selected_id: Option<i64>,
    clear_cookie_name: Option<String>,
}

pub(crate) fn apply_clear_observer_cookie(res: &mut Response, obs: &ObservedUsersState) {
    if let Some(ref name) = obs.clear_cookie_name {
        let val = format!("{name}=; path=/; max-age=0; expires=Thu, 01 Jan 1970 00:00:00 GMT");
        if let Ok(hv) = HeaderValue::from_str(&val) {
            res.headers_mut().append(header::SET_COOKIE, hv);
        }
    }
}

/// `ObserverEnrollmentsHelper#observed_users(@current_user, session, @context.id)`.
pub(crate) async fn load_course_observed_users(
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
        let names: Vec<String> = obs_rows.iter().map(|(_, n)| n.clone().unwrap_or_default()).collect();
        let ranks = crate::routes::calendar::icu_ranks(pool, &names).await?;
        let mut keyed: Vec<_> = ranks.into_iter().zip(obs_rows.drain(..)).map(|(k, (uid, sname))| (k, uid, sname)).collect();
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
    let users_json: Result<Vec<Value>, ProjectionError> = sflags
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

/// `courses#show` with `intelligent_insights_modernisation` on the course's
/// account: `CANVAS_COURSE_CRITERIA` in ENV, and the `remote_env` (`REMOTES`)
/// with `Services::CanvasCourseCriteria.launch_url`.
pub(super) async fn course_criteria_env(req: &Req, env: &mut Map<String, Value>, cid: i64, account_id: i64) -> Result<Value, Fallback> {
    let pool = req.ctx.app.db.default_pool();
    // `YAML.safe_load(DynamicSettings.find(tree: :private)["canvas_course_criteria.yml", failsafe: nil] || "{}")`
    let raw = crate::dynamic_settings::find(None)
        .tree("private")
        .get_failsafe(Some(pool), req.ctx.app.test_mode, "canvas_course_criteria.yml")
        .await;
    let config = match raw {
        Some(raw) => crate::api::raised::yaml(&raw)?,
        None => canvas_core::yaml::Value::Nil,
    };
    let launch_url = match config.get("launch_url") {
        Some(v) => crate::api::raised::yaml_json(v)?,
        None => Value::Null,
    };
    env.insert(
        "CANVAS_COURSE_CRITERIA".into(),
        json!({ "COURSE_ID": cid, "ACCOUNT_ID": account_id.to_string() }),
    );
    Ok(json!({ "canvas_course_criteria": { "launch_url": launch_url } }))
}

/// `courses#show`'s differentiation tag converter message: shown where the
/// account doesn't allow assigning to tags, the viewer may manage tags, and
/// the course has active tag overrides (`ACTIVE_TAG_CONVERSION_JOB` while a
/// conversion runs). Returns the view's `#course_home_content` div for it.
async fn tag_converter(
    pool: &canvas_db::PgPool,
    ctx: &CourseShell,
    course: &cdb::CourseFull,
    cid: i64,
    env: &mut Map<String, Value>,
) -> Result<&'static str, Fallback> {
    let chain = pedb::account_chain_settings(pool, course.account_id).await?;
    let allowed = crate::page::env_helpers::account_inherited_bool(&chain, "allow_assign_to_differentiation_tags", false);
    let can_manage = ctx.can("manage_tags_add") || ctx.can("manage_tags_manage") || ctx.can("manage_tags_delete");
    if allowed || !can_manage || !cdb::course_has_tag_overrides(pool, cid).await? {
        return Ok("");
    }
    if cdb::has_active_course_progress(pool, cid, "convert_tag_overrides_to_adhoc_overrides").await? {
        env.insert("ACTIVE_TAG_CONVERSION_JOB".into(), json!(true));
    }
    Ok("    <div id=\"differentiation-tag-converter-message-root\"></div>\n")
}

/// `courses/show`'s banner when `@context.public_license?` (any license but
/// `private`), above `#wizard_box`. A license `validate_license` would have
/// reset reads as `private`'s (`license_data`).
pub(super) fn with_license_banner(content: String, scheme: &str, l: &str, license: Option<&str>) -> String {
    let Some(lic) = license.filter(|l| *l != "private") else {
        return content;
    };
    let (key, default, url) = match lic {
        "public_domain" => ("cc.public_domain", "Public Domain", "http://en.wikipedia.org/wiki/Public_domain"),
        "cc_by" => ("cc.by", "CC Attribution", "http://creativecommons.org/licenses/by/4.0"),
        "cc_by_sa" => ("cc.by_sa", "CC Attribution Share Alike", "http://creativecommons.org/licenses/by-sa/4.0"),
        "cc_by_nc" => ("cc.by_nc", "CC Attribution Non-Commercial", "http://creativecommons.org/licenses/by-nc/4.0"),
        "cc_by_nc_sa" => ("cc.by_nc_sa", "CC Attribution Non-Commercial Share Alike", "http://creativecommons.org/licenses/by-nc-sa/4.0"),
        "cc_by_nd" => ("cc.by_nd", "CC Attribution No Derivatives", "http://creativecommons.org/licenses/by-nd/4.0"),
        "cc_by_nc_nd" => ("cc.by_nc_nd", "CC Attribution Non-Commercial No Derivatives", "http://creativecommons.org/licenses/by-nc-nd/4.0/"),
        _ => ("cc.private", "Private (Copyrighted)", "http://en.wikipedia.org/wiki/Copyright"),
    };
    let readable = html_escape(&crate::i18n::t(l, key, default, &[]));
    let path = format!("images/cc/{lic}.png");
    let img = page::assets::get().ok().and_then(|a| a.url_for_tag(scheme, &path)).unwrap_or_else(|| format!("/{path}"));
    let link = format!("<b><a href=\"{url}\">{readable}</a></b>");
    let notice = html_escape(&crate::i18n::t(
        l,
        "courses.show.license_notice",
        "This course content is offered under a %{license_type} license.  Content in this course can be considered under this license unless otherwise noted.",
        &[("license_type", "\u{0}LICENSE\u{0}")],
    ))
    .replace("\u{0}LICENSE\u{0}", &link);
    let banner = format!(
        "  <div class=\"public-license\" style=\"margin-top: 20px;\">\n\n    <a class=\"public-license-image-link\" href=\"{url}\"><img alt=\"{readable}\" src=\"{}\" /></a>\n    <span class=\"public-license-text\">{notice}</span>\n    <div class=\"clear\"></div>\n  </div>\n",
        html_escape(&img)
    );
    content.replacen("<div id=\"wizard_box\">", &format!("{banner}<div id=\"wizard_box\">"), 1)
}

/// Claim and invitation acceptance precede the action's rights check.
/// Once either saves, do not replay this request in Rails.
pub(crate) async fn course_show(
    req: Req,
    shell: Shell,
    cid: i64,
    course: cdb::CourseFull,
    cookie_header: Option<String>,
    parts: axum::http::request::Parts,
) -> Result<Response, Fallback> {
    let claimed = course.workflow_state == "created";
    let course = home_html::claim_created(&req, course).await?;
    let invite = match home_html::check_invitation(&req, &course, &parts, &shell).await
        .map_err(|e| if claimed { Fallback::after_write(e) } else { e })? {
        Ok(i) => i,
        Err(res) => return Ok(res),
    };
    let headers = parts.headers;
    let accepted = invite.is_some();
    let result = if course.homeroom_course {
        // write-safety: the result is mapped through after_write below for claims and invitations.
        course_show_k5_homeroom(req, shell, cid, course, cookie_header, headers, invite).await
    } else {
        // write-safety: the result is mapped through after_write below for claims and invitations.
        course_show_k5_subject(req, shell, cid, course, cookie_header, headers, invite).await
    };
    if claimed || accepted { result.map_err(Fallback::after_write) } else { result }
}

/// `CoursesController#show` for `@context.elementary_subject_course?`.
async fn course_show_k5_subject(
    req: Req,
    shell: Shell,
    cid: i64,
    course: cdb::CourseFull,
    cookie_header: Option<String>,
    headers: axum::http::HeaderMap,
    invite: Option<home_html::Invite>,
) -> Result<Response, Fallback> {
    // the `k5_dashboard` view renders no `shared/dashboard_messages`, so no
    // global announcements; `courses#show` sends horizon and homeroom
    // courses elsewhere first
    debug_assert!(!course.horizon_course && !course.homeroom_course);
    let pool = req.ctx.app.db.default_pool();
    let insights = flag_enabled_on(
        &req,
        &shell,
        ContextRef::Account(course.account_id),
        "intelligent_insights_modernisation",
    )
    .await?;

    // courses#show sets badge counts only once authorized
    let opts = crate::page::context::LoadOpts { k5: true, defer_badge: true, ..Default::default() };
    let mut ctx = CourseShell::load_for_show(&req, &shell, cid, SHOW_RIGHTS, opts, invite.as_ref().is_some_and(|i| i.preview.is_some())).await?;
    // `courses#show` dispatched here on the same `enable_as_k5_account`
    debug_assert!(ctx.elementary_subject());
    let can_read = ctx.can("read");
    let can_read_as_admin = ctx.can("read_as_admin");
    if !can_read && can_read_as_admin {
        return Ok(crate::redirect::found(&format!("/courses/{cid}/settings")));
    }
    if !can_read {
        if shell.anonymous {
            // `render_unauthorized_action` sends nobody to the login page
            return Err(Fallback::unauthorized_at(crate::page::error_pages::ErrorAt::new("Course", cid, None)));
        }
        return crate::routes::courses::home_html::render_show_unauthorized(&req, &shell, &headers, ctx, &course, invite.is_some()).await;
    }
    ctx.set_badge(&req, &shell).await?;

    let me = shell.user.id;
    let now = req.ctx.clock.now_naive();
    let base_url = req.base_url();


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
    // `user_is_student?` leaves out the student view's StudentViewEnrollment
    let is_student = is_available && !shell.fake_student() && cdb::user_is_student_in_course(pool, cid, me).await?;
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
    let m = crate::routes::modules::progression::course_home_classic_k5(&req, &shell, cid).await?;

    let image_origin = format!("{}://{}", crate::routes::context_pages::protocol(req.ctx.app.test_mode), shell.default_host);
    let image_url = crate::routes::dashboard::resolve_course_image(pool, cid, &cs, &image_origin).await?;
    let banner_image_url = crate::routes::dashboard::resolve_course_image_setting(
        pool, cid, &cs, &image_origin, "banner_image_id", "banner_image_url",
    ).await?;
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
        || course.conclude_at.is_some_and(|dt| dt < now.into());
    let gs_id = course.grading_standard_id.or_else(|| {
        if course_concluded {
            None
        } else {
            account_chain_asc.iter().find_map(|a| a.grading_standard_id)
        }
    });
    let (grading_scheme_val, points_based, scaling_factor) = if let Some(id) = gs_id {
        if let Some(gs) = k5db::grading_standard_by_id(pool, id).await? {
            let data = if let Some(parsed) = parse_standard_data(gs.data.as_deref(), gs.version) {
                Value::Array(parsed.into_iter().map(|(k, v)| json!([k, v])).collect())
            } else if let Some(raw) = gs.data.as_deref() {
                let value = crate::api::raised::yaml(raw)?;
                if gs.version != Some(2) && gs.version != Some(1) && value != canvas_core::yaml::Value::Nil {
                    return Err(Fallback::raised("RuntimeError", format!(
                        "Unknown GradingStandard data version: {}", gs.version.map(|v| v.to_string()).unwrap_or_default()
                    )));
                }
                crate::api::raised::yaml_json_utc(&value)?
            } else {
                Value::Null
            };
            (data, gs.points_based, gs.scaling_factor)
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
        let code = match k5db::course_self_enrollment_code(pool, cid).await? {
            Some(code) => code,
            None => crate::routes::courses::generate_self_enrollment_code(pool).await?.unwrap_or_default(),
        };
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
    let mut tabs_json = ctx.subject_tabs_json(has_active_groups);
    let course_path = format!("/courses/{cid}");
    for tab in &mut tabs_json {
        if let (Some(id), Some(label), Some(css)) = (tab["id"].as_i64(), tab["label"].as_str(), tab["css_class"].as_str()) {
            tab["label"] = json!(page::Tab::link(id, label, css, course_path.as_str()).localized(&shell.locale)?.label);
        }
    }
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
    // nobody logged in: Rails sets none of these (`check_incomplete_registration`
    // and the observer options need a user)
    if !shell.anonymous {
        env.insert(
            "OBSERVER_OPTIONS".into(),
            json!({
                "OBSERVED_USERS_LIST": obs.users_json,
                "CAN_ADD_OBSERVEE": can_add_observee,
            }),
        );
        env.insert("INCOMPLETE_REGISTRATION".into(), Value::Null);
        env.insert("USER_EMAIL".into(), json!(email));
    }
    // `set_badge_counts_for` runs before `set_tutorial_js_env`
    if let Some(badge) = ctx.badge() {
        env.insert("badge_counts".into(), json!({ "submissions": badge }));
    }
    let fenv = FlagEnv {
        pool,
        registry: &req.ctx.app.flags,
        site_admin_id: Some(shell.site_admin),
        domain_root_account_id: Some(shell.root.id),
        local: req.ctx.app.test_mode,
    };
    insert_tutorial_js_env(&mut env, pool, &fenv, &shell, true, ctx.can("manage")).await?;
    let remotes = if insights { Some(course_criteria_env(&req, &mut env, cid, course.account_id).await?) } else { None };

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
    let tag_converter = tag_converter(pool, &ctx, &course, cid, &mut env).await?;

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
    // `embed_mode`: the tab content alone, with no headers
    let embed_mode = crate::routes::submissions::value_to_boolean(req.params.get("embed"));
    env.insert("TAB_CONTENT_ONLY".into(), json!(embed_mode));
    env.insert("SHOW_IMMERSIVE_READER".into(), json!(show_immersive_reader));
    env.insert("GRADING_SCHEME".into(), grading_scheme_val);
    env.insert("POINTS_BASED".into(), json!(points_based));
    env.insert("SCALING_FACTOR".into(), json!(scaling_factor));
    env.insert("RESTRICT_QUANTITATIVE_DATA".into(), json!(rqd_for_user));
    for (k, v) in post_mod_env {
        env.insert(k, v);
    }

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
            "<link rel=\"alternate\" type=\"application/atom+xml\" title=\"{}\" href=\"/feeds/courses/{fc}.atom\" />",
            html_escape(&crate::i18n::t_inferred(&shell.locale, "Course Atom Feed", &[]))
        ),
        None => String::new(),
    };

    let banner = invite.as_ref().and_then(|i| i.banner.as_deref()).unwrap_or_default();
    let content = format!(
        "{banner}<div id=\"course_home_content\">\n{tag_converter}  <div id=\"course-dashboard-container\"></div>\n  <div id=\"k5-modules-container\" style=\"display: none; padding-top: 17px;\">\n    {}\n  </div>\n</div>\n<div id=\"wizard_box\"></div>",
        m.content
    );
    let content = with_license_banner(content, &req.scheme, shell.locale.as_str(), course.license.as_deref());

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
    let create_proficiency = mastery_scales && proficiency_id.is_none();
    if create_proficiency {
        let mut defaults = canvas_db::outcomes_rubrics_writes::default_proficiency_ratings();
        for rating in &mut defaults {
            rating.description = crate::i18n::t_inferred(&shell.locale, &rating.description, &[]);
        }
        let (_, ratings) = canvas_db::outcomes_rubrics_writes::upsert_outcome_proficiency(
            pool, "Account", course.root_account_id, course.root_account_id, &defaults, now,
        ).await.map_err(Fallback::after_write)?;
        let ratings: Vec<_> = ratings.into_iter().map(|r| json!({
            "description": r.description, "points": r.points, "mastery": r.mastery, "color": r.color,
        })).collect();
        env.get_mut("COURSE").expect("course env")["outcome_proficiency"] = json!({ "ratings": ratings });
    }
    let mut page = ctx.page_k5_subject_home(Page {
        flash_now: home_html::show_notice(&req, &shell.locale, invite.as_ref()),
        title: Some(display_name.to_string()),
        js_bundles,
        css_bundles,
        env,
        crumbs: vec![],
        active_tab: Some("home".into()),
        content,
        right_side: None,
        head_extra,
        keyboard_navigation: m.keyboard_navigation,
        raw_env_paths: m.raw_env_paths,
        student_view_button,
        no_headers: embed_mode,
        remotes,
        ..Page::default()
    });
    // js_env read the student's status before check_invitation accepted it.
    if invite.as_ref().is_some_and(|i| i.banner.is_none() && i.notice.is_some())
        && let Some(context) = &mut page.context {
        context.is_student = false;
    }
    let mut res = page::render(&req, &shell, page).await.map_err(|err| {
        if create_proficiency { Fallback::after_write(err) } else { err }
    })?;
    // `log_asset_access` needs a user
    if !shell.anonymous {
        let _ = cdb::log_course_asset_access(
            pool,
            me,
            cid,
            course.root_account_id,
            &format!("home:course_{cid}"),
            "home",
            "other",
            // `@context_enrollment.class.to_s`: "NilClass" without one
            Some(enrollment.as_ref().map_or("NilClass", |e| e.r#type.as_str())),
            Some(&course_name),
            now,
        )
        .await;
    }

    // `course_overview` reads `@context.wiki`, which creates the course's
    // wiki on first use (done here, once no Fallback can follow; a new wiki
    // has no front page, so the overview above is all nil either way)
    if course.wiki_id.is_none() {
        canvas_db::pages_store::ensure_wiki_for_context(
            pool,
            "Course",
            cid,
            course.name.as_deref().unwrap_or(""),
            course.root_account_id,
            now,
        )
        .await
        .map_err(Fallback::after_write)?;
    }
    if let Some(i) = invite {
        res.headers_mut().append(header::SET_COOKIE, i.cookie);
        res.extensions_mut().insert(page::FlashSwept);
    }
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
    // `Wiki#front_page`: the page, else an unsaved `temp_record` (published,
    // no body, the context's default editing roles)
    let pg = pgdb::find_page_by_urls(pool, wid, &[fp_url.to_string()], false).await?;
    let body_val = pg.as_ref().and_then(|p| p.body.as_deref()).map_or(Value::Null, |b| json!(b));
    let page_id = pg.as_ref().map_or(0, |p| p.id);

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
        wiki_pages: pg.as_ref().map(|p| p.id).into_iter().collect(),
        ..Default::default()
    };
    let mut wfacts = load_wiki(pool, &wscope).await?;
    if pg.is_none() {
        wfacts.wiki.wiki_pages.insert(
            0,
            canvas_policy::wiki_page::WikiPage {
                id: 0,
                wiki_id: wid,
                context: canvas_policy::wiki_page::WikiContext::Course(CourseId(cid)),
                workflow_state: "active".into(),
                editing_roles: None,
                unlock_at: None,
                lock_at: None,
                assignment_id: None,
                could_be_locked: false,
                only_visible_to_overrides: false,
            },
        );
    }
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
            let wp = p.wiki_page(page_id);
            p.grants(wp, Some(UserId(me)), "update")
                || p.grants(wp, Some(UserId(me)), "update_content")
        })
        .await?;
    // a temp record has no blueprint content tag
    let restricted = if can_update && page_id != 0 {
        k5db::wiki_page_content_restricted(pool, page_id).await?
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
    let Some(cand) = cands.first() else {
        return Ok(Value::Null);
    };

    let mut drows = DiscussionRows::load(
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
    // The latest announcement uses the same api_user_content rewrite as
    // the discussions API, including file verifiers and inline media.
    if let Some(topic) = drows.topics.get(&cand.id)
        && let Some(raw) = &topic.message
    {
        let location = topic.asset_string();
        let request = crate::user_content::Req {
            ctx: &req.ctx,
            origin: &shell.base_url,
            no_verifiers: req.params.get("no_verifiers").is_some(),
        };
        let content = crate::user_content::Content {
            ctx_type: "Course",
            ctx_id: cid,
            media_ctx: Some(("courses", cid)),
            location: Some(&location),
            viewer: Some(me),
            is_public: false,
        };
        let html = crate::user_content::rewrite_in(&request, raw, &content).await?;
        drows.base.user_content.insert(location, (raw.clone(), Ok(html)));
    }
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
        .encryption_keys.current().as_str();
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
            Ok(dv.discussion_topic_api_json(cand.id, &targs)?)
        })
        .await??;
    Ok(Value::Object(obj))
}

const HOMEROOM_SHOW_RIGHTS: &[&str] = &[
    "read",
    "read_as_admin",
    "manage",
    "manage_courses_publish",
    "manage_course_content_add",
    "manage_course_content_edit",
    "manage_course_content_delete",
    "read_announcements",
    "create_announcement",
    "manage_files_add",
    "manage_files_edit",
    "moderate_forum",
    "use_student_view",
    "participate_as_student",
    "manage_tags_add",
    "manage_tags_manage",
    "manage_tags_delete",
];

fn html_escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            _ => out.push(c),
        }
    }
    out
}

/// `CoursesController#show` for `@context.elementary_homeroom_course?`.
async fn course_show_k5_homeroom(
    req: Req,
    shell: Shell,
    cid: i64,
    course: cdb::CourseFull,
    cookie_header: Option<String>,
    headers: axum::http::HeaderMap,
    invite: Option<home_html::Invite>,
) -> Result<Response, Fallback> {
    // the `announcements` and `syllabus` views render no
    // `shared/dashboard_messages`, so no global announcements; `courses#show`
    // dispatched here for a homeroom course that isn't a horizon course
    debug_assert!(!course.horizon_course && course.homeroom_course);
    let pool = req.ctx.app.db.default_pool();
    let insights = flag_enabled_on(
        &req,
        &shell,
        ContextRef::Account(course.account_id),
        "intelligent_insights_modernisation",
    )
    .await?;

    let opts = page::LoadOpts { k5: true, defer_badge: true, ..Default::default() };
    let mut ctx = CourseShell::load_for_show(&req, &shell, cid, HOMEROOM_SHOW_RIGHTS, opts, invite.as_ref().is_some_and(|i| i.preview.is_some())).await?;
    // `courses#show` dispatched here on the same `enable_as_k5_account`
    debug_assert!(ctx.elementary_homeroom());
    let can_read = ctx.can("read");
    let can_read_as_admin = ctx.can("read_as_admin");
    if !can_read && can_read_as_admin {
        return Ok(crate::redirect::found(&format!("/courses/{cid}/settings")));
    }
    if !can_read {
        return home_html::render_show_unauthorized(&req, &shell, &headers, ctx, &course, invite.is_some()).await;
    }
    ctx.set_badge(&req, &shell).await?;
    let announcements = ctx.can("read_announcements");
    let tab = if announcements { "announcements" } else { "syllabus" };
    let me = shell.user.id;
    let now = req.ctx.clock.now_naive();
    let facts = cdb::course_home_facts(pool, cid, course.account_id, me, now).await?;
    let enrollment = cdb::first_course_enrollment_for_user(pool, cid, me).await?;
    let obs = load_course_observed_users(pool, &req, &shell, cid, cookie_header.as_deref()).await?;
    let is_student = course.workflow_state == "available" && !shell.fake_student()
        && canvas_db::courses_self_enroll::user_is_student(pool, cid, me, false).await?;
    let is_instructor = cdb::course_user_is_instructor(pool, cid, me).await? || can_read_as_admin;
    let is_published = course.workflow_state == "available";
    let enrollment_is_student = enrollment
        .as_ref()
        .is_some_and(|e| matches!(e.r#type.as_str(), "StudentEnrollment" | "StudentViewEnrollment"));

    let course_name = course.name.clone().unwrap_or_default();
    let course_code = course.course_code.clone().unwrap_or_else(|| course_name.clone());
    let cs = Settings::parse(course.settings.as_deref());
    let friendly = cs.str("alt_name").filter(|s| !s.is_empty()).map(str::to_string);
    let nick = match friendly {
        Some(f) => Some(f),
        None => cdb::course_nickname_for_user(pool, me, cid).await?,
    };
    let display_name = nick.as_deref().unwrap_or(&course_name);
    let display_short = nick.as_deref().unwrap_or(&course_code);

    let default_view = course
        .default_view
        .as_deref()
        .filter(|s| !s.is_empty())
        .unwrap_or("modules");
    let front_page_title = cdb::course_wiki_front_page_title(pool, cid).await?;
    let email = cdb::user_primary_email(pool, me).await?;
    let user_groups = cdb::course_user_groups(pool, cid, me).await?;
    let notifications_enabled = if enrollment.is_some() {
        cdb::course_notifications_enabled_for_user(pool, cid, me).await?
    } else {
        true
    };

    let mut env = Map::new();
    let observed_list = Value::Array(obs.users_json.clone());
    let can_add_observee = shell
        .root_settings
        .get("self_registration")
        .is_some_and(|v| matches!(v.as_str(), Some("all" | "observer")));
    env.insert(
        "OBSERVER_OPTIONS".into(),
        json!({
            "OBSERVED_USERS_LIST": observed_list,
            "CAN_ADD_OBSERVEE": can_add_observee,
        }),
    );
    env.insert("INCOMPLETE_REGISTRATION".into(), Value::Null);
    env.insert("USER_EMAIL".into(), json!(email));
    // `set_badge_counts_for` runs before `set_tutorial_js_env`
    if let Some(badge) = ctx.badge() {
        env.insert("badge_counts".into(), json!({ "submissions": badge }));
    }
    let fenv = FlagEnv {
        pool,
        registry: &req.ctx.app.flags,
        site_admin_id: Some(shell.site_admin),
        domain_root_account_id: Some(shell.root.id),
        local: req.ctx.app.test_mode,
    };
    insert_tutorial_js_env(&mut env, pool, &fenv, &shell, true, ctx.can("manage")).await?;
    let remotes = if insights { Some(course_criteria_env(&req, &mut env, cid, course.account_id).await?) } else { None };

    let base_url = req.base_url();
    env.insert(
        "COURSE".into(),
        json!({
            "id": cid.to_string(),
            "long_name": format!("{course_name} - {course_code}"),
            "pages_url": format!("{base_url}/courses/{cid}/pages"),
            "is_student": is_student,
            "is_instructor": is_instructor,
            "is_published": is_published,
            "front_page_title": front_page_title,
            "default_view": default_view,
        }),
    );

    if announcements && course.show_announcements_on_home_page.unwrap_or(false) {
        env.insert("SHOW_ANNOUNCEMENTS".into(), json!(true));
        env.insert(
            "ANNOUNCEMENT_LIMIT".into(),
            json!(course.home_page_announcement_limit.unwrap_or(5)),
        );
    }
    let tag_converter = tag_converter(pool, &ctx, &course, cid, &mut env).await?;

    // `load_announcements`
    let enr_feed = ddb::user_course_enrollment_feed(pool, cid, me).await?;
    let course_uuid = ddb::course_feed_uuid(pool, cid).await?;
    let enr_feed_code = enr_feed
        .as_ref()
        .and_then(|(u, _)| u.as_deref())
        .map(|u| format!("enrollment_{u}"));
    // `feed_code`: `"course_#{uuid || id}"`
    let course_feed_code = format!("course_{}", course_uuid.unwrap_or_else(|| cid.to_string()));
    let atom_feed_code = enr_feed_code.as_deref().unwrap_or(&course_feed_code);
    let (syllabus, sidebar) = if announcements {
        let can_create_ann = ctx.can("manage_course_content_add") || ctx.can("create_announcement");
        env.insert(
            "permissions".into(),
            json!({
                "create": can_create_ann,
                "moderate": can_create_ann,
                "manage_course_content_edit": ctx.can("manage_course_content_edit"),
                "manage_course_content_delete": ctx.can("manage_course_content_delete"),
            }),
        );
        env.insert("is_showing_announcements".into(), json!(true));
        env.insert(
            "atom_feed_url".into(),
            json!(format!("/feeds/announcements/{atom_feed_code}.atom")),
        );
        env.insert("ANNOUNCEMENTS_LOCKED".into(), json!(true));
        env.insert("COURSE_ID".into(), json!(cid.to_string()));
        (String::new(), String::new())
    } else {
        let syllabus_course = canvas_db::assignments_store::syllabus_course(pool, cid).await?;
        let view = crate::routes::assignments::syllabus_view(
            &req, &shell, &ctx, cid, &syllabus_course, Some(display_name),
        ).await?;
        env.extend(view.env);
        (view.content, view.right_side.unwrap_or_default())
    };
    let mut content = if announcements { format!(
        "<h1 class='screenreader-only'>{}</h1>\n",
        html_escape(display_name)
    ) } else { String::new() };
    if let Some(banner) = invite.as_ref().and_then(|i| i.banner.as_deref()) {
        content.push_str(banner);
    }
    if announcements && course.show_announcements_on_home_page.unwrap_or(false) {
        content.push_str("<div id=\"announcements_on_home_page\"></div>\n");
    }
    content.push_str(&format!("<div id=\"course_home_content\">\n{tag_converter}{syllabus}</div>\n<div id=\"wizard_box\"></div>"));
    let content = with_license_banner(content, &req.scheme, shell.locale.as_str(), course.license.as_deref());

    // `#right-side`: `courses/_course_show_secondary` only (homeroom omits Coming Up & Recent Feedback)
    let can_publish = ctx.can("manage_courses_publish");
    let can_content_add = ctx.can("manage_course_content_add");
    let unpublished = matches!(course.workflow_state.as_str(), "created" | "claimed");
    let unpublishable = !facts.has_unpublish_blocker;
    let a11y_scan_enabled = ctx.tab_enabled(page::nav::TAB_ACCESSIBILITY);

    let l = shell.locale.as_str();
    let mut right = String::from("<div id=\"course_show_secondary\">\n");
    if can_publish && (unpublished || unpublishable) {
        let status_hdr = html_escape(&crate::i18n::t(
            l,
            "courses.course_show_secondary.headers.course_status",
            "Course Status",
            &[],
        ));
        right.push_str(&format!(
            "    <div id=\"course_status\">\n      <h3>\n        {status_hdr}\n      </h3>\n      <div class=\"course_publish_button\" id=\"course_publish_button\"></div>\n    </div>\n"
        ));
    }
    if can_content_add {
        let import_lbl = html_escape(&crate::i18n::t(
            l,
            "courses.course_show_secondary.links.import",
            "Import Existing Content",
            &[],
        ));
        right.push_str(&format!(
            "  <a id=\"import_existing_content_btn\" class=\"btn button-sidebar-wide\" href=\"/courses/{cid}/content_migrations\">\n    <i class=\"icon-import\"></i>\n    {import_lbl}\n  </a>\n"
        ));
    }
    right.push_str("  <div class=\"course-options\">\n");
    if a11y_scan_enabled {
        let a11y_lbl = html_escape(&crate::i18n::t(
            l,
            "courses.course_show_secondary.links.course_check_accessibility",
            "Check Accessibility",
            &[],
        ));
        right.push_str(&format!(
            "        <a id=\"course_check_accessibility_btn\" href=\"/courses/{cid}/accessibility\" class=\"btn button-sidebar-wide accessibility_link\">\n          <i class=\"icon-a11y\"></i> {a11y_lbl}\n        </a>\n"
        ));
    }
    right.push_str("    </div>\n");
    home_html::self_enrollment_sidebar(pool, &course, enrollment.as_ref(), &base_url, l, &mut right).await?;
    if enrollment_is_student {
        let cal_lbl = html_escape(&crate::i18n::t(
            l,
            "courses.course_show_secondary.links.view_course_calendar",
            "View Course Calendar",
            &[],
        ));
        right.push_str(&format!(
            "    <a class=\"btn button-sidebar-wide\" href=\"{base_url}/calendar?include_contexts=course_{cid}\">\n      <i class=\"icon-calendar-day\"></i>\n      {cal_lbl}\n    </a>\n"
        ));
    }
    if enrollment.is_some() {
        let icon = if notifications_enabled { "unmuted" } else { "muted" };
        let notif_lbl = html_escape(&crate::i18n::t(
            l,
            "courses.course_show_secondary.links.view_course_notification_settings",
            "View Course Notifications",
            &[],
        ));
        right.push_str(&format!(
            "    <a id=\"view_course_notifications_btn\" class=\"btn button-sidebar-wide\" href=\"/courses/{cid}?view=notifications\">\n      <i class=\"icon-{icon}\"></i>\n      {notif_lbl}\n    </a>\n"
        ));
    }
    if enrollment_is_student {
        right.push_str("        <div class=\"todo-list Sidebar__TodoListContainer\"></div>\n");
    }
    if !user_groups.is_empty() {
        let groups_hdr = html_escape(&crate::i18n::t(
            l,
            "courses.group_list.headings.groups",
            "Course Groups",
            &[],
        ));
        right.push_str(&format!(
            "  <h2>{groups_hdr}</h2>\n  <ul class=\"unstyled_list group_list\" %>\n"
        ));
        for (gid, gname) in &user_groups {
            right.push_str(&format!(
                "      <li><a href=\"/groups/{gid}\">{}</a></li>\n",
                html_escape(gname)
            ));
        }
        right.push_str("  </ul>\n");
    }
    right.push_str("  </div>\n");

    right.push_str(&sidebar);
    let feed_code = if let Some(ref e) = enrollment {
        Some(format!("enrollment_{}", e.uuid))
    } else if is_published {
        Some(course_feed_code)
    } else {
        None
    };
    let head_extra = match feed_code {
        Some(fc) => {
            let feed_title = html_escape(&crate::i18n::t_inferred(l, "Course Atom Feed", &[]));
            format!(
                "<link rel=\"alternate\" type=\"application/atom+xml\" title=\"{feed_title}\" href=\"/feeds/courses/{fc}.atom\" />"
            )
        }
        None => String::new(),
    };

    let roles = shell.roles();
    let planner_enabled =
        k5db::user_has_student_enrollment(pool, me).await? || roles.contains(&"observer");
    let mut css_bundles = vec!["dashboard"];
    if planner_enabled {
        css_bundles.push("react_todo_sidebar");
    }
    if announcements {
        css_bundles.push("announcements_index");
    } else {
        css_bundles.extend(["syllabus", "tinymce"]);
    }
    css_bundles.push("course_show");
    css_bundles.push("course_show_secondary");

    let mut js_bundles = vec!["course", "course_show", "course_show_secondary"];
    if announcements { js_bundles.insert(0, "announcements"); }
    if announcements && course.show_announcements_on_home_page.unwrap_or(false) {
        js_bundles.push("announcements_on_home_page");
    }

    let student_view_button = ctx
        .can("use_student_view")
        .then(|| format!("/courses/{cid}/student_view/1"));

    let mut page = ctx.page_k5_mode(
        &shell,
        Page {
            title: Some(display_name.to_string()),
            js_bundles,
            deferred_js_bundles: if announcements { Vec::new() } else { vec!["syllabus"] },
            css_bundles,
            env,
            crumbs: vec![page::nav::Crumb::text(crate::i18n::t_inferred(l, if announcements { "Announcements" } else { "Important Info" }, &[]))],
            active_tab: Some(tab.into()),
            flash_now: home_html::show_notice(&req, &shell.locale, invite.as_ref()),
            content,
            right_side: Some(right),
            head_extra,
            student_view_button,
            remotes,
            ..Page::default()
        },
    );
    let crumb_href = format!("{base_url}/courses/{cid}");
    if let Some(first) = page.crumbs.first_mut() {
        first.name = display_short.to_string();
        first.url = Some(crumb_href);
    }
    page.crumb_ids = vec![Some(format!("crumb_course_{cid}")), None];
    // js_env read the student's status before check_invitation accepted it.
    if invite.as_ref().is_some_and(|i| i.banner.is_none() && i.notice.is_some())
        && let Some(context) = &mut page.context {
        context.is_student = false;
    }
    let mut res = page::render(&req, &shell, page).await?;
    // COURSE.front_page_title reads @context.wiki even when it has no
    // front page. Defer the lazy create until rendering succeeds.
    if course.wiki_id.is_none() {
        canvas_db::pages_store::ensure_wiki_for_context(
            pool, "Course", cid, course.name.as_deref().unwrap_or(""), course.root_account_id, now,
        ).await.map_err(Fallback::after_write)?;
    }
    // Log AssetUserAccess (`home:course_{cid}`)
    let _ = cdb::log_course_asset_access(
        pool,
        me,
        cid,
        course.root_account_id,
        &format!("home:course_{cid}"),
        "home",
        "other",
        // `@context_enrollment.class.to_s`: "NilClass" without one
        Some(enrollment.as_ref().map_or("NilClass", |e| e.r#type.as_str())),
        Some(&course_name),
        now,
    )
    .await;

    if let Some(i) = invite {
        res.headers_mut().append(header::SET_COOKIE, i.cookie);
        res.extensions_mut().insert(page::FlashSwept);
    }
    apply_clear_observer_cookie(&mut res, &obs);
    Ok(res)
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
