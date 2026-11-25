//! Course HTML editor shells for `DiscussionTopicsController#new` and `#edit`
//! (`GET /courses/:course_id/discussion_topics/new`,
//!  `GET /courses/:course_id/discussion_topics/:id/edit`).

use axum::response::Response;
use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use canvas_db::discussions_store as ddb;
use canvas_db::feature_flags::ContextRef;
use canvas_db::page_env_store::{self as penv, BlueprintStatus};
use canvas_flags::{Env as FlagEnv, Target};
use canvas_policy::Policy;
use canvas_policy::coursework_facts::{CourseworkScope, load as load_coursework};
use canvas_policy::enrollment_facts::{GroupScope, load_groups};
use canvas_policy::facts::Settings;
use canvas_policy::ids::{AccountId, CourseId, UserId};
use canvas_serializers::discussion::{ContextKind, DiscussionNeed, DiscussionRows, DiscussionView, TopicArgs};
use canvas_serializers::View;
use hmac::{Hmac, Mac};
use serde_json::{Map, Value, json};
use sha2::Sha256;

use super::{jwt_encryption_key, parse_local_id};
use crate::api::Fallback;
use crate::page::env_helpers::{
    ConditionalReleaseOpts, account_inherited_bool, course_date_range_json,
    insert_conditional_release_js_env, section_list_json,
};
use crate::page::rce::{RceContext, RceInputs, insert_rce_js_env};
use crate::page::{self, CourseShell, Crumb, Page, Req, Shell};
use crate::policy_flags::PolicyFlags;

const EDIT_EXTRA_RIGHTS: &[&'static str] = &[
    "read",
    "read_forum",
    "read_announcements",
    "manage",
    "read_as_admin",
    "moderate_forum",
    "post_to_forum",
    "create_forum",
    "create_announcement",
    "manage_course_content_add",
    "manage_course_content_edit",
    "manage_course_content_delete",
    "manage_assignments_add",
    "manage_assignments_edit",
    "manage_assignments_delete",
    "manage_tags_add",
    "manage_tags_edit",
    "manage_tags_delete",
    "manage_grades",
    "manage_grading_schemes",
    "set_grading_scheme",
    "manage_files_add",
    "manage_files_edit",
    "manage_files_delete",
    "manage_groups_add",
    "participate_as_student",
    "edit_discussion_anonymity",
    "edit_discussion_options",
    "edit_discussion_views",
];

fn flag_env<'a>(req: &'a Req, shell: &Shell) -> FlagEnv<'a> {
    FlagEnv {
        pool: req.ctx.app.db.default_pool(),
        registry: &req.ctx.app.flags,
        site_admin_id: Some(shell.site_admin),
        domain_root_account_id: Some(shell.root.id),
        local: req.ctx.app.test_mode,
    }
}

fn uuid_v4() -> String {
    let mut b = [0u8; 16];
    getrandom::fill(&mut b).expect("OS randomness");
    b[6] = (b[6] & 0x0f) | 0x40;
    b[8] = (b[8] & 0x3f) | 0x80;
    format!(
        "{:02x}{:02x}{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}{:02x}{:02x}{:02x}{:02x}",
        b[0], b[1], b[2], b[3], b[4], b[5], b[6], b[7], b[8], b[9], b[10], b[11], b[12], b[13], b[14], b[15]
    )
}

/// `AbstractAssignment.secure_params`: HS256 JWT with `{ "lti_assignment_id": "<uuid>" }`.
fn assignment_secure_params_jwt(jwt_key: &str) -> String {
    let header = URL_SAFE_NO_PAD.encode(br#"{"typ":"JWT","alg":"HS256"}"#);
    let payload_json = format!(r#"{{"lti_assignment_id":"{}"}}"#, uuid_v4());
    let payload = URL_SAFE_NO_PAD.encode(payload_json.as_bytes());
    let signing_input = format!("{header}.{payload}");
    let mut mac = Hmac::<Sha256>::new_from_slice(jwt_key.as_bytes()).expect("any key");
    mac.update(signing_input.as_bytes());
    let sig = URL_SAFE_NO_PAD.encode(mac.finalize().into_bytes());
    format!("{signing_input}.{sig}")
}

/// Shared implementation for `DiscussionTopicsController#new` (`raw_id: None`)
/// and `#edit` (`raw_id: Some(id)`).
pub(crate) async fn course_topic_edit_or_new_inner(
    req: Req,
    raw_course: String,
    raw_id: Option<String>,
) -> Result<Response, Fallback> {
    if raw_course.contains('.') || raw_id.as_deref().is_some_and(|s| s.contains('.')) {
        return Err(Fallback("discussion_topics#edit format suffix"));
    }
    if req.params.get("embed") == Some("true") {
        return Err(Fallback("discussion_topics#edit mobile_embed"));
    }
    let course_id = parse_local_id(&raw_course, "course_id")?;
    let topic_id = match raw_id {
        Some(ref s) => Some(parse_local_id(s, "topic_id")?),
        None => None,
    };

    let shell = Shell::load(&req).await?;
    let ctx = CourseShell::load(&req, &shell, course_id, EDIT_EXTRA_RIGHTS).await?;
    if !ctx.can("read") {
        return Err(Fallback("discussion_topics#edit unauthorized HTML"));
    }

    let pool = req.ctx.app.db.default_pool();
    let me = shell.user.id;
    let now = req.ctx.clock.now_naive();

    if penv::course_blueprint_status(pool, course_id).await? != BlueprintStatus::None {
        return Err(Fallback("blueprint course UI"));
    }

    let course_env = penv::course_env(pool, course_id)
        .await?
        .ok_or(Fallback("discussion_topics#edit course row"))?;
    let account_chain = penv::account_chain_settings(pool, course_env.account_id).await?;
    let course_settings = Settings::parse(course_env.settings.as_deref());

    let is_new = topic_id.is_none();
    let existing_topic = match topic_id {
        Some(tid) => {
            let Some(t) = ddb::find_topic(pool, "Course", course_id, tid, false).await? else {
                return Err(Fallback("discussion_topics#edit topic not found"));
            };
            if t.workflow_state == "deleted" {
                return Err(Fallback("discussion_topics#edit deleted topic"));
            }
            if t.root_topic_id.is_some() && t.group_category_id.is_some() {
                return Err(Fallback("discussion_topics#edit root_topic redirect"));
            }
            Some(t)
        }
        None => None,
    };

    let is_announcement = match &existing_topic {
        Some(t) => t.is_announcement(),
        None => req.params.get("is_announcement").is_some_and(|v| !v.is_empty()),
    };

    // Horizon course redirects non-announcements to modules
    if course_settings.truthy("horizon_course") && !is_announcement {
        let loc = format!("{}/courses/{course_id}/modules", shell.base_url);
        return Ok(crate::redirect::found(&loc));
    }

    let fenv = flag_env(&req, &shell);
    let course_target = Target::load(&fenv, ContextRef::Course(course_id))
        .await?
        .ok_or(Fallback("discussion_topics#edit course target"))?;
    let account_target = Target::load(&fenv, ContextRef::Account(course_env.account_id))
        .await?
        .ok_or(Fallback("discussion_topics#edit account target"))?;
    let root_target = Target::load(&fenv, ContextRef::Account(shell.root.id))
        .await?
        .ok_or(Fallback("discussion_topics#edit root target"))?;
    let site_admin_target = Target::load(&fenv, ContextRef::Account(shell.site_admin))
        .await?
        .ok_or(Fallback("discussion_topics#edit site_admin target"))?;

    // Check SIS / usage_rights / default_discussion_settings / grading_periods
    if fenv.feature_enabled(&course_target, "post_grades").await? {
        return Err(Fallback("discussion_topics#edit post_to_sis"));
    }
    if course_settings.truthy("usage_rights_required")
        || account_inherited_bool(&account_chain, "usage_rights_required", false)
    {
        return Err(Fallback("discussion_topics#edit usage_rights_required"));
    }
    if is_new && course_env.settings.as_deref().is_some_and(|s| s.contains("default_discussion_settings")) {
        return Err(Fallback("discussion_topics#new default_discussion_settings"));
    }
    if course_env.settings.as_deref().is_some_and(|s| s.contains("default_due_time"))
        || account_chain.iter().any(|a| a.settings.as_deref().is_some_and(|s| s.contains("default_due_time")))
    {
        return Err(Fallback("discussion_topics#edit default_due_time"));
    }
    let term_id = ddb::course_enrollment_term_id(pool, course_id).await?;
    let has_grading_periods = ddb::course_has_grading_periods(pool, course_id, term_id).await?;
    if has_grading_periods {
        return Err(Fallback("discussion_topics#edit grading_periods"));
    }
    if fenv.feature_enabled(&account_target, "new_sis_integrations").await?
        && account_chain.iter().any(|a| a.settings.as_deref().is_some_and(|s| s.contains("sis_")))
    {
        return Err(Fallback("discussion_topics#edit sis_settings"));
    }

    // Check authorization (`:create` for new, `:update` for existing) and `visible_for?`
    let (can_action, can_attach, is_visible) = if let Some(ref topic) = existing_topic {
        if topic.is_section_specific || topic.only_visible_to_overrides {
            // Section-specific visibility check — safe for managers/admins/author
            if topic.user_id != Some(me) && !ctx.can("manage") && !ctx.can("read_as_admin") {
                return Err(Fallback("discussion_topics#edit section/override visibility"));
            }
        }
        let gscope = GroupScope {
            users: vec![UserId(me)],
            accounts: vec![AccountId(shell.site_admin), AccountId(shell.root.id)],
            courses: vec![CourseId(course_id)],
            ..Default::default()
        };
        let mut facts = load_groups(pool, &gscope).await?;
        load_coursework(
            pool,
            &mut facts,
            &CourseworkScope {
                discussion_topics: vec![topic.id],
                assignments: topic.assignment_id.into_iter().collect(),
                ..Default::default()
            },
        )
        .await?;
        let mut pflags = PolicyFlags::new(&req.ctx.app.flags);
        let (cu, ca) = pflags
            .settle(&fenv, |fl| {
                let p = Policy::new(&facts, fl, now);
                let dt = &facts.coursework.discussion_topics[&topic.id];
                (p.grants(dt, Some(UserId(me)), "update"), p.grants(dt, Some(UserId(me)), "attach"))
            })
            .await?;
        let vis = topic.user_id == Some(me)
            || ctx.can("manage")
            || ctx.can("read_as_admin")
            || (if topic.is_announcement() {
                ctx.can("read_announcements")
            } else {
                ctx.can("read_forum")
            } && topic.published());
        (cu, ca, vis)
    } else {
        // Unsaved new topic policy (`DiscussionTopic#set_policy` + `Announcement#set_policy`)
        let allow_student_topics = course_settings.not_false("allow_student_discussion_topics");
        let allow_student_att = course_settings.not_false("allow_student_forum_attachments");
        let can_create = if is_announcement {
            ctx.can("read_announcements") && ctx.can("moderate_forum")
        } else {
            (ctx.can("create_forum") || ctx.can("moderate_forum"))
                && (ctx.can("read_as_admin") || allow_student_topics)
        };
        let can_attach = if is_announcement {
            ctx.can("read_announcements") && ctx.can("moderate_forum")
        } else {
            ctx.can("moderate_forum") || (allow_student_att && ctx.can("post_to_forum"))
        };
        let vis = if is_announcement {
            ctx.can("read_announcements")
        } else {
            ctx.can("read_forum")
        } || ctx.can("manage")
            || ctx.can("read_as_admin");
        (can_create, can_attach, vis)
    };

    if !can_action || !is_visible {
        return Err(Fallback("discussion_topics#edit unauthorized"));
    }

    // Side effect: `@context.try(:require_assignment_group) unless @topic.is_announcement`
    if !is_announcement {
        ddb::ensure_course_assignment_group(pool, course_id, course_env.root_account_id, now)
            .await?;
    }

    let vis_sec_ids = ddb::course_visible_section_ids(pool, course_id, me).await?;
    let user_has_restricted_vis = vis_sec_ids.is_some();
    let all_sections = penv::active_course_sections(pool, course_id).await?;
    let filtered_sections: Vec<_> = match &vis_sec_ids {
        None => all_sections,
        Some(allowed) => all_sections
            .into_iter()
            .filter(|s| allowed.contains(&s.id))
            .collect(),
    };

    let can_set_group = ctx.can("manage_groups_add");
    let default_disc_opts = fenv
        .feature_enabled(&root_target, "default_discussion_options")
        .await?;
    let can_create_asg = ctx.can("manage_assignments_add");
    let can_update_asg = ctx.can("manage_assignments_edit");
    let can_manage_assign_to_graded = if is_new {
        ctx.can("create_forum") && ctx.can("manage_assignments_add")
    } else {
        ctx.can("moderate_forum") && ctx.can("manage_assignments_edit")
    };
    let is_course_admin_or_unrestricted =
        ctx.can("manage") || ctx.can("read_as_admin") || !user_has_restricted_vis;
    let can_manage_assign_to_ungraded = if is_new {
        ctx.can("create_forum") && is_course_admin_or_unrestricted
    } else {
        ctx.can("moderate_forum") && is_course_admin_or_unrestricted
    };

    let mut hash = Map::new();
    hash.insert(
        "URL_ROOT".into(),
        json!(format!(
            "{}/api/v1/courses/{course_id}/discussion_topics",
            shell.base_url
        )),
    );
    hash.insert(
        "PERMISSIONS".into(),
        json!({
            "CAN_CREATE_ASSIGNMENT": can_create_asg,
            "CAN_UPDATE_ASSIGNMENT": can_update_asg,
            "CAN_ATTACH": can_attach,
            "CAN_MODERATE": ctx.can("moderate_forum"),
            "CAN_SET_GROUP": can_set_group,
            "CAN_EDIT_GRADES": ctx.can("manage_grades"),
            "CAN_MANAGE_CONTENT": ctx.can("manage_course_content_add"),
            "CAN_MANAGE_ASSIGN_TO_GRADED": can_manage_assign_to_graded,
            "CAN_MANAGE_ASSIGN_TO_UNGRADED": can_manage_assign_to_ungraded,
            "CAN_EDIT_DISCUSSION_ANONYMITY": !default_disc_opts || ctx.can("edit_discussion_anonymity"),
            "CAN_EDIT_DISCUSSION_OPTIONS": !default_disc_opts || ctx.can("edit_discussion_options"),
            "CAN_EDIT_DISCUSSION_VIEWS": !default_disc_opts || ctx.can("edit_discussion_views"),
        }),
    );

    let course_published = course_env.workflow_state == "available";
    let mut attrs: Map<String, Value> = if let Some(ref topic) = existing_topic {
        if let Some(aid) = topic.assignment_id {
            if ddb::assignment_has_active_overrides(pool, aid).await? {
                return Err(Fallback("discussion_topics#edit assignment_overrides"));
            }
        }
        let drows = DiscussionRows::load(
            pool,
            &DiscussionNeed {
                course: Some(course_id),
                topics: vec![topic.id],
                viewer: Some(me),
                include_assignment: true,
                batch_mode: true,
                include_context_enrollment_feed_code: true,
                ..DiscussionNeed::default()
            },
            shell.root.id,
            now,
        )
        .await?;
        let (mut gs, cw, mut fs) = drows.policy_scopes(Some(me), shell.root.id);
        gs.accounts
            .extend([AccountId(shell.site_admin), AccountId(shell.root.id)]);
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
        let enc_key = req
            .ctx
            .app
            .encryption_keys
            .first()
            .map(String::as_str)
            .ok_or(Fallback("no encryption key"))?;
        let jwt_key = jwt_encryption_key()?;
        let targs = TopicArgs {
            context: Some(ContextKind::Course(course_id)),
            user_can_moderate: Some(ctx.can("moderate_forum")),
            include_assignment: true,
            override_dates: false,
            batch_mode: true,
            ..TopicArgs::default()
        };
        let mut pflags = PolicyFlags::new(&req.ctx.app.flags);
        let mut obj = pflags
            .settle(&fenv, |fl| {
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
                dv.discussion_topic_api_json(topic.id, &targs)
            })
            .await?
            .map_err(|e| Fallback(e.0))?;

        let has_threaded = ddb::topic_has_threaded_replies(pool, topic.id).await?;
        obj.insert("has_threaded_replies".into(), json!(has_threaded));

        if let Some(aid) = topic.assignment_id {
            let has_subs = ddb::assignment_has_student_submissions(pool, aid).await?;
            if let Some(asg_obj) = obj.get_mut("assignment").and_then(Value::as_object_mut) {
                asg_obj.insert("assignment_overrides".into(), json!([]));
                asg_obj.insert("has_student_submissions".into(), json!(has_subs));
            }
        }
        obj
    } else {
        Map::new()
    };

    let can_group = if is_announcement {
        false
    } else {
        match &existing_topic {
            Some(t) => ddb::topic_can_unpublish(pool, course_id, t.id, t.assignment_id, t.root_topic()).await?,
            None => true,
        }
    };
    attrs.insert("is_announcement".into(), json!(is_announcement));
    attrs.insert("can_group".into(), json!(can_group));
    attrs.insert("course_published".into(), json!(course_published));

    // `handle_assignment_edit_params(hash[:ATTRIBUTES])`
    if let Some(title) = req.params.get("title") {
        attrs.insert("title".into(), json!(title));
    }
    let p_due = req.params.get("due_at");
    let p_pts = req.params.get("points_possible");
    let p_ag = req.params.get("assignment_group_id");
    if p_due.is_some() || p_pts.is_some() || p_ag.is_some() {
        if !attrs.contains_key("assignment") && can_create_asg {
            attrs.insert("assignment".into(), Value::Object(Map::new()));
        }
        if let Some(asg_obj) = attrs.get_mut("assignment").and_then(Value::as_object_mut) {
            if let Some(d) = p_due {
                let val = if d.is_empty() || d == "null" {
                    Value::Null
                } else {
                    json!(d)
                };
                asg_obj.insert("due_at".into(), val);
            }
            if let Some(pts) = p_pts {
                asg_obj.insert("points_possible".into(), json!(pts));
            }
            if let Some(ag) = p_ag {
                asg_obj.insert("assignment_group_id".into(), json!(ag));
            }
        }
    }
    hash.insert("ATTRIBUTES".into(), Value::Object(attrs));

    let is_anonymous = existing_topic.as_ref().is_some_and(|t| t.anonymous());
    let group_categories: Vec<Value> = if can_set_group && !is_anonymous {
        let extra_gc = existing_topic.as_ref().and_then(|t| t.group_category_id);
        ddb::course_group_categories_for_edit(pool, course_id, extra_gc)
            .await?
            .into_iter()
            .map(|(id, name)| json!({ "id": id, "name": name }))
            .collect()
    } else {
        vec![]
    };

    let assign_to_tags =
        account_inherited_bool(&account_chain, "allow_assign_to_differentiation_tags", false);
    let can_manage_tags = ctx.can("manage_tags_add")
        || ctx.can("manage_tags_edit")
        || ctx.can("manage_tags_delete");
    let lock_all_ann = course_settings.truthy("lock_all_announcements")
        || account_inherited_bool(&account_chain, "lock_all_announcements", false);
    let homeroom = course_settings.truthy("homeroom_course");
    let is_module_item = match &existing_topic {
        Some(t) => ddb::has_context_module_tag(pool, t.id, t.assignment_id).await?,
        None => false,
    };

    let react_disc_post = fenv
        .feature_enabled(&course_target, "react_discussions_post")
        .await?;
    let grading_scheme_updates = fenv
        .feature_enabled(&site_admin_target, "grading_scheme_updates")
        .await?;
    let archived_grading_schemes = fenv
        .feature_enabled(&site_admin_target, "archived_grading_schemes")
        .await?;
    let disc_checkpoints = fenv
        .feature_enabled(&account_target, "discussion_checkpoints")
        .await?;
    let asg_edit_not_on_ann = fenv
        .feature_enabled(&site_admin_target, "assignment_edit_placement_not_on_announcements")
        .await?;

    let sis_name = account_chain
        .first()
        .and_then(|a| a.settings.as_deref())
        .and_then(|raw| canvas_core::yaml::decode(raw).ok())
        .and_then(|v| v.get("sis_name").and_then(|x| x.as_str()).map(str::to_string))
        .unwrap_or_else(|| "SIS".to_string());

    let query_suffix = req
        .fullpath
        .split_once('?')
        .map(|(_, q)| format!("?{q}"))
        .unwrap_or_default();
    let cancel_to = if let Some(ref t) = existing_topic {
        if t.is_announcement() {
            format!("{}/courses/{course_id}/announcements/{}{query_suffix}", shell.base_url, t.id)
        } else {
            format!("{}/courses/{course_id}/discussion_topics/{}{query_suffix}", shell.base_url, t.id)
        }
    } else if is_announcement {
        format!("{}/courses/{course_id}/announcements{query_suffix}", shell.base_url)
    } else {
        format!("{}/courses/{course_id}/discussion_topics{query_suffix}", shell.base_url)
    };

    let mut env = Map::new();
    let domain = shell
        .base_url
        .split("://")
        .nth(1)
        .unwrap_or(&shell.base_url);
    insert_rce_js_env(
        &mut env,
        &RceInputs {
            pool,
            test_mode: req.ctx.app.test_mode,
            domain,
            has_user: true,
            context: RceContext::Course {
                account_id: course_env.account_id,
                can_upload_files: ctx.can("manage_files_add"),
                can_edit_files: ctx.can("manage_files_edit"),
                read_as_admin: ctx.can("read_as_admin"),
                files_tab_enabled: ctx.tab_enabled(page::nav::TAB_FILES),
            },
            account_chain: Some(&account_chain),
        },
    )
    .await?;

    let asg_id = existing_topic.as_ref().and_then(|t| t.assignment_id);
    env.insert("ASSIGNMENT_ID".into(), json!(asg_id));
    env.insert("CONTEXT_ACTION_SOURCE".into(), json!("discussion_topic"));
    env.insert("CONTEXT_ID".into(), json!(course_id));
    env.insert("GROUP_CONTEXT_TYPE".into(), Value::Null);
    env.insert("DISCUSSION_TOPIC".into(), Value::Object(hash));
    env.insert("GROUP_CATEGORIES".into(), Value::Array(group_categories));
    env.insert("ALLOW_ASSIGN_TO_DIFFERENTIATION_TAGS".into(), json!(assign_to_tags));
    env.insert("CAN_MANAGE_DIFFERENTIATION_TAGS".into(), json!(can_manage_tags));
    env.insert("HAS_GRADING_PERIODS".into(), json!(has_grading_periods));
    env.insert("ANNOUNCEMENTS_LOCKED".into(), json!(lock_all_ann || homeroom));
    env.insert(
        "CREATE_ANNOUNCEMENTS_UNLOCKED".into(),
        json!(shell.prefs.truthy("create_announcements_unlocked")),
    );
    env.insert("USAGE_RIGHTS_REQUIRED".into(), json!(false));
    env.insert("IS_MODULE_ITEM".into(), json!(is_module_item));
    env.insert(
        "PERMISSIONS".into(),
        json!({
            "manage_files": ctx.can("manage_files_add") || ctx.can("manage_files_edit") || ctx.can("manage_files_delete"),
            "manage_grading_schemes": ctx.can("manage_grading_schemes"),
            "set_grading_scheme": ctx.can("set_grading_scheme"),
        }),
    );
    env.insert("REACT_DISCUSSIONS_POST".into(), json!(react_disc_post));
    env.insert(
        "allow_student_anonymous_discussion_topics".into(),
        json!(course_settings.truthy("allow_student_anonymous_discussion_topics")),
    );
    env.insert("context_is_not_group".into(), json!(true));
    env.insert("GRADING_SCHEME_UPDATES_ENABLED".into(), json!(grading_scheme_updates));
    env.insert("ARCHIVED_GRADING_SCHEMES_ENABLED".into(), json!(archived_grading_schemes));
    env.insert("DISCUSSION_CHECKPOINTS_ENABLED".into(), json!(disc_checkpoints));
    env.insert(
        "ASSIGNMENT_EDIT_PLACEMENT_NOT_ON_ANNOUNCEMENTS".into(),
        json!(asg_edit_not_on_ann),
    );
    env.insert("ANNOUNCEMENTS_COMMENTS_DISABLED".into(), json!(lock_all_ann));
    env.insert("DISCUSSION_DEFAULT_EXPAND_ENABLED".into(), json!(true));
    env.insert("DISCUSSION_DEFAULT_SORT_ENABLED".into(), json!(true));
    env.insert("DISCUSSION_CONTENT_LOCKED".into(), json!(false));
    env.insert("DEFAULT_DISCUSSION_SETTINGS".into(), Value::Null);
    env.insert("SECTION_LIST".into(), section_list_json(&filtered_sections, true));
    env.insert("USER_HAS_RESTRICTED_VISIBILITY".into(), json!(user_has_restricted_vis));
    if let Some(ref topic) = existing_topic {
        if topic.is_section_specific {
            let sel_ids = ddb::topic_section_visibility_ids(pool, topic.id).await?;
            let sel: Vec<Value> = filtered_sections
                .iter()
                .filter(|s| sel_ids.contains(&s.id))
                .map(|s| json!({ "id": s.id, "name": s.name }))
                .collect();
            env.insert("SELECTED_SECTION_LIST".into(), Value::Array(sel));
        }
    }
    env.insert("POST_TO_SIS".into(), json!(false));
    env.insert(
        "STUDENT_PLANNER_ENABLED".into(),
        json!(
            ctx.can("manage_course_content_add")
                || ctx.can("manage_course_content_edit")
                || ctx.can("manage_course_content_delete")
        ),
    );
    env.insert("SECTION_SPECIFIC_DISCUSSIONS_ENABLED".into(), json!(true));
    env.insert("MAX_NAME_LENGTH_REQUIRED_FOR_ACCOUNT".into(), json!(false));
    env.insert("MAX_NAME_LENGTH".into(), json!(0));
    env.insert("DUE_DATE_REQUIRED_FOR_ACCOUNT".into(), json!(false));
    env.insert("SIS_NAME".into(), json!(sis_name));
    env.insert("VALID_DATE_RANGE".into(), course_date_range_json(&course_env));
    env.insert("CANCEL_TO".into(), json!(cancel_to));
    env.insert("allow_self_signup".into(), json!(true));
    env.insert("group_user_type".into(), json!("student"));
    env.insert("COURSE_ID".into(), json!(course_id));
    if grading_scheme_updates {
        let gsid = ddb::course_default_grading_standard_id(
            pool,
            course_id,
            course_env.account_id,
            course_env.workflow_state == "completed",
        )
        .await?;
        env.insert("COURSE_DEFAULT_GRADING_SCHEME_ID".into(), json!(gsid));
    }
    let restrict_qd = course_env
        .settings
        .as_deref()
        .and_then(|raw| canvas_core::yaml::decode(raw).ok())
        .and_then(|v| v.get("restrict_quantitative_data").cloned());
    env.insert(
        "RESTRICT_QUANTITATIVE_DATA".into(),
        match restrict_qd {
            Some(canvas_core::yaml::Value::Bool(b)) => json!(b),
            _ => Value::Null,
        },
    );
    env.insert("context_id".into(), json!(course_id));
    env.insert("context_type".into(), json!("Course"));
    if is_new || asg_id.is_none() {
        let jwt_key = jwt_encryption_key()?;
        env.insert(
            "ASSIGNMENT_SECURE_PARAMS".into(),
            json!(assignment_secure_params_jwt(jwt_key)),
        );
    }

    insert_conditional_release_js_env(
        &mut env,
        pool,
        &course_env,
        &account_chain,
        true,
        &ConditionalReleaseOpts {
            include_active_rules: false,
            can_read_or_manage_assignments: false,
        },
    )
    .await?;
    // Rails passes @topic.assignment, adding that assignment's rule to the env
    if asg_id.is_some() && env.contains_key("CONDITIONAL_RELEASE_SERVICE_ENABLED") {
        return Err(Fallback("discussion_topics#edit conditional release assignment"));
    }

    let (active_tab, crumbs) = if let Some(ref topic) = existing_topic {
        let sec = if topic.is_announcement() {
            Crumb::link(
                "Announcements",
                format!("{}/courses/{course_id}/announcements", shell.base_url),
            )
        } else {
            Crumb::link(
                "Discussions",
                format!("{}/courses/{course_id}/discussion_topics", shell.base_url),
            )
        };
        let topic_crumb = Crumb::link(
            topic.title.clone().unwrap_or_default(),
            format!(
                "{}/courses/{course_id}/discussion_topics/{}",
                shell.base_url, topic.id
            ),
        );
        (
            if topic.is_announcement() {
                "announcements"
            } else {
                "discussions"
            },
            vec![sec, topic_crumb, Crumb::text("Edit")],
        )
    } else {
        (
            if is_announcement {
                "announcements"
            } else {
                "discussions"
            },
            vec![],
        )
    };

    let page_title = match (is_announcement, is_new) {
        (true, true) => "New Announcement",
        (true, false) => "Edit Announcement",
        (false, true) => "New Discussion Topic",
        (false, false) => "Edit Discussion Topic",
    };

    let page = ctx.page(Page {
        title: Some(page_title.to_string()),
        js_bundles: vec!["discussion_topic_edit_v2"],
        css_bundles: vec![
            "discussions_index",
            "learning_outcomes",
            "conditional_release_editor",
        ],
        env,
        crumbs,
        active_tab: Some(active_tab),
        context_in_env: true,
        instui_topnav: true,
        content: String::new(),
        ..Page::default()
    });
    page::render(&req, &shell, page).await
}
