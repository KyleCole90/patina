//! Group HTML editor shells for `DiscussionTopicsController#new` and `#edit`
//! (`GET /groups/:group_id/discussion_topics/new`,
//!  `GET /groups/:group_id/discussion_topics/:id/edit`).

use canvas_db::discussions_store as ddb;
use canvas_db::feature_flags::ContextRef;
use canvas_db::page_env_store as penv;
use canvas_flags::{Env as FlagEnv, Target};
use canvas_policy::Policy;
use canvas_policy::coursework_facts::{CourseworkScope, load as load_coursework};
use canvas_policy::enrollment_facts::{GroupScope, load_groups};
use canvas_policy::facts::Settings;
use canvas_policy::ids::{AccountId, CourseId, UserId};
use canvas_serializers::View;
use canvas_serializers::discussion::{ContextKind, DiscussionNeed, DiscussionRows, DiscussionView, TopicArgs};
use serde_json::{Map, Value, json};

use super::edit_page::assignment_secure_params_jwt;
use super::{jwt_encryption_key, parse_local_id};
use crate::api::Fallback;
use crate::page::env_helpers::{ConditionalReleaseOpts, account_inherited_bool, insert_conditional_release_js_env};
use crate::page::rce::{RceInputs, insert_rce_js_env};
use crate::page::{self, Crumb, GroupShell, Page, Req, Shell};
use crate::policy_flags::PolicyFlags;
use axum::response::Response;

const RIGHTS: &[&'static str] = &[
    "read",
    "read_forum",
    "read_announcements",
    "manage",
    "read_as_admin",
    "moderate_forum",
    "post_to_forum",
    "create_forum",
    "manage_course_content_add",
    "manage_course_content_edit",
    "manage_course_content_delete",
    "manage_tags_add",
    "manage_tags_edit",
    "manage_tags_delete",
    "manage_grades",
    "manage_grading_schemes",
    "set_grading_scheme",
    "manage_files_add",
    "manage_files_edit",
    "manage_files_delete",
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

pub(crate) async fn group_topic_edit_or_new_inner(
    mut req: Req,
    raw_group: String,
    raw_id: Option<String>,
    headers: axum::http::HeaderMap,
) -> Result<Response, Fallback> {
    crate::api::format::segment(&raw_group)?;
    if let Some(id) = &raw_id {
        crate::api::format::segment(id)?;
    }
    let is_mobile_embed = req.params.get("embed") == Some("true");
    let group_id = crate::api::find::group_id(&req.ctx, &raw_group).await?.ok_or(Fallback::NOT_FOUND)?;
    let topic_id = match raw_id {
        Some(ref s) => Some(parse_local_id(s)?),
        None => None,
    };
    if req.ctx.login.is_none() {
        if !req.html_format {
            return Err(Fallback::LOGIN_REQUIRED);
        }
        let cookie = headers.get(axum::http::header::COOKIE).and_then(|v| v.to_str().ok());
        return crate::routes::auth::login_redirect::unauthorized_to_login(&req, cookie);
    }
    req.ctx.localized = true;
    let shell = if is_mobile_embed {
        Shell::load_allow_embed(&req).await?
    } else {
        Shell::load(&req).await?
    };
    let ctx = GroupShell::load(&req, &shell, group_id, RIGHTS).await?;
    if !ctx.can("read") {
        return super::pages::render_group_unauthorized(&req, &shell, ctx, &headers, Map::new(), None, false, true)
            .await;
    }
    let course_id = ctx.parent_course.as_ref().map(|c| c.id);

    let pool = req.ctx.app.db.default_pool();
    let me = shell.user.id;
    let now = req.ctx.clock.now_naive();

    let existing_topic = match topic_id {
        Some(tid) => {
            let Some(t) = ddb::find_topic(pool, "Group", group_id, tid, false).await? else {
                return super::pages::group_topic_not_found(&req, &shell, ctx, &headers).await;
            };
            if let (Some(rt), Some(_), Some(cid)) = (t.root_topic_id, t.group_category_id, course_id) {
                return crate::routes::modules::redirect_302(
                    &format!("{}/courses/{cid}/discussion_topics/{rt}/edit", shell.base_url),
                    true,
                );
            }
            Some(t)
        }
        None => None,
    };
    let is_new = existing_topic.is_none();
    let is_announcement = match &existing_topic {
        Some(t) => t.is_announcement(),
        None => req.params.get("is_announcement").is_some_and(|v| !v.is_empty()),
    };

    let course_env = match course_id {
        Some(cid) => Some(penv::course_env(pool, cid).await?.ok_or(Fallback::NOT_FOUND)?),
        None => None,
    };
    let course_chain = match &course_env {
        Some(ce) => Some(penv::account_chain_settings(pool, ce.account_id).await?),
        None => None,
    };
    let course_settings = Settings::parse(course_env.as_ref().and_then(|c| c.settings.as_deref()));
    let account_chain = penv::account_chain_settings(pool, ctx.account_id).await?;

    let fenv = flag_env(&req, &shell);
    let course_target = Target::existing(
        &fenv,
        match course_id {
            Some(cid) => ContextRef::Course(cid),
            None => ContextRef::Account(ctx.account_id),
        },
    )
    .await?;
    let course_account_target = Target::existing(
        &fenv,
        ContextRef::Account(course_env.as_ref().map_or(ctx.account_id, |c| c.account_id)),
    )
    .await?;
    let root_target = Target::existing(&fenv, ContextRef::Account(shell.root.id)).await?;
    let site_admin_target = Target::existing(&fenv, ContextRef::Account(shell.site_admin)).await?;

    let post_to_sis = page::sis_grade_export_enabled(&req, &shell, course_id, ctx.account_id).await?;
    let active_grading_periods = match course_id {
        Some(cid) => super::edit_page::grading_periods(&req, &shell, cid, None).await?,
        None => None,
    };
    let sis = super::edit_page::SisAssignmentSettings::load(
        fenv.feature_enabled(&course_account_target, "new_sis_integrations").await?,
        &account_chain,
    );
    let usage_rights_required = match &course_chain {
        Some(cc) => {
            course_settings.truthy("usage_rights_required")
                || account_inherited_bool(cc, "usage_rights_required", false)
        }
        None => false,
    };
    let default_disc_opts = fenv.feature_enabled(&root_target, "default_discussion_options").await?;

    let allow_student_att =
        course_env.is_some() && course_settings.not_false("allow_student_forum_attachments");
    let (can_action, can_attach, is_visible) = if let Some(ref topic) = existing_topic {
        let gscope = GroupScope {
            users: vec![UserId(me)],
            accounts: vec![
                AccountId(shell.site_admin),
                AccountId(shell.root.id),
                AccountId(ctx.account_id),
            ],
            courses: course_id.into_iter().map(CourseId).collect(),
            groups: vec![group_id],
            ..Default::default()
        };
        let mut facts = load_groups(pool, &gscope).await?;
        load_coursework(
            pool,
            &mut facts,
            &CourseworkScope { discussion_topics: vec![topic.id], assignments: topic.assignment_id.into_iter().collect(), ..Default::default() },
        )
        .await?;
        let (cu, ca, vis) = PolicyFlags::new(&req.ctx.app.flags)
            .settle(&fenv, |fl| {
                let p = Policy::new(&facts, fl, now);
                let dt = &facts.coursework.discussion_topics[&topic.id];
                let user = Some(UserId(me));
                (p.grants(dt, user, "update"), p.grants(dt, user, "attach"), p.topic_visible(dt, user))
            })
            .await?;
        (cu, ca, vis)
    } else if is_announcement {
        let mod_ann = ctx.can("read_announcements") && ctx.can("moderate_forum");
        (
            ctx.can("create_forum") || mod_ann,
            // `Announcement`'s policy replaces `DiscussionTopic`'s
            mod_ann,
            ctx.can("read_announcements") || ctx.can("manage") || ctx.can("read_as_admin"),
        )
    } else {
        let moderator = ctx.can("read_forum") && ctx.can("moderate_forum");
        (
            ctx.can("create_forum") || ctx.can("moderate_forum"),
            moderator || (allow_student_att && (ctx.can("create_forum") || ctx.can("post_to_forum"))),
            ctx.can("read_forum") || ctx.can("manage") || ctx.can("read_as_admin"),
        )
    };
    let mut env = Map::new();
    let domain = shell.base_url.split("://").nth(1).unwrap_or(&shell.base_url);
    insert_rce_js_env(
        &mut env,
        &RceInputs {
            pool,
            test_mode: req.ctx.app.test_mode,
            domain,
            has_user: true,
            context: ctx.rce_context(),
            account_chain: Some(&account_chain),
        },
    )
    .await?;
    if !can_action || !is_visible {
        return super::pages::render_group_unauthorized(&req, &shell, ctx, &headers, env, None, true, false)
            .await;
    }

    let mut hash = Map::new();
    hash.insert(
        "URL_ROOT".into(),
        json!(format!("/api/v1/groups/{group_id}/discussion_topics")),
    );
    hash.insert(
        "PERMISSIONS".into(),
        json!({
            "CAN_CREATE_ASSIGNMENT": false,
            "CAN_UPDATE_ASSIGNMENT": false,
            "CAN_ATTACH": can_attach,
            "CAN_MODERATE": ctx.can("moderate_forum"),
            "CAN_SET_GROUP": false,
            "CAN_EDIT_GRADES": ctx.can("manage_grades"),
            "CAN_MANAGE_CONTENT": ctx.can("manage_course_content_add"),
            "CAN_MANAGE_ASSIGN_TO_GRADED": false,
            "CAN_MANAGE_ASSIGN_TO_UNGRADED": false,
            "CAN_EDIT_DISCUSSION_ANONYMITY": !default_disc_opts || ctx.can("edit_discussion_anonymity"),
            "CAN_EDIT_DISCUSSION_OPTIONS": !default_disc_opts || ctx.can("edit_discussion_options"),
            "CAN_EDIT_DISCUSSION_VIEWS": !default_disc_opts || ctx.can("edit_discussion_views"),
        }),
    );

    let mut attrs: Map<String, Value> = if let Some(ref topic) = existing_topic {
        let drows = DiscussionRows::load(
            pool,
            &DiscussionNeed {
                group: Some(group_id),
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
        gs.accounts.extend([AccountId(shell.site_admin), AccountId(shell.root.id)]);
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
            .encryption_keys.current().as_str();
        let jwt_key = jwt_encryption_key()?;
        let targs = TopicArgs {
            context: Some(ContextKind::Group(group_id)),
            user_can_moderate: Some(ctx.can("moderate_forum")),
            include_assignment: true,
            include_usage_rights: usage_rights_required,
            override_dates: false,
            batch_mode: true,
            ..TopicArgs::default()
        };
        let zone = shell.zone()?;
        let mut obj = PolicyFlags::new(&req.ctx.app.flags)
            .settle(&fenv, |fl| -> Result<Map<String, Value>, Fallback> {
                canvas_serializers::locked_for::in_zone(crate::time_parse::to_local(&zone), || {
                    let p = Policy::new(&facts, fl, now);
                    let v = View {
                        p: &p,
                        rows: &drows.base,
                        viewer: Some(me),
                        domain_root: shell.root.id,
                        origin: &shell.base_url,
                    };
                    let dv = DiscussionView { view: &v, rows: &drows, encryption_key: enc_key, jwt_key };
                    let mut obj = dv.discussion_topic_api_json(topic.id, &targs)?;
                    if let Some(aid) = topic.assignment_id
                        && let Some(asg) = obj.get_mut("assignment").and_then(Value::as_object_mut)
                    {
                        let overrides = super::edit_page::edit_overrides(&dv, aid, me)?;
                        asg.insert("assignment_overrides".into(), Value::Array(overrides));
                    }
                    Ok(obj)
                })
            })
            .await??;
        if let Some(aid) = topic.assignment_id
            && let Some(asg) = obj.get_mut("assignment").and_then(Value::as_object_mut)
        {
            let submitted = ddb::assignment_has_student_submissions(pool, aid).await?;
            asg.insert("has_student_submissions".into(), json!(submitted));
        }
        obj.insert(
            "has_threaded_replies".into(),
            json!(ddb::topic_has_threaded_replies(pool, topic.id).await?),
        );
        obj
    } else {
        Map::new()
    };
    let can_group = if is_announcement {
        false
    } else {
        match (&existing_topic, course_id) {
            (Some(t), Some(cid)) => {
                ddb::topic_can_unpublish(pool, cid, t.id, t.assignment_id, t.root_topic()).await?
            }
            _ => true,
        }
    };
    attrs.insert("is_announcement".into(), json!(is_announcement));
    attrs.insert("can_group".into(), json!(can_group));
    let course_published = course_env.as_ref().map_or(true, |ce| ce.workflow_state == "available");
    attrs.insert("course_published".into(), json!(course_published));
    super::edit_page::handle_assignment_edit_params(&req, &mut attrs, false);
    hash.insert("ATTRIBUTES".into(), Value::Object(attrs));

    let sis_name = account_chain
        .first()
        .and_then(|a| a.settings.as_deref())
        .and_then(|raw| canvas_core::yaml::decode(raw).ok())
        .and_then(|v| v.get("sis_name").and_then(|x| x.as_str()).map(str::to_string))
        .unwrap_or_else(|| "SIS".to_string());
    let query = req.params.to_query(&[]);
    let query_suffix = if query.is_empty() { query } else { format!("?{query}") };
    let base = &shell.base_url;
    let cancel_to = match &existing_topic {
        Some(t) if t.is_announcement() => {
            format!("{base}/groups/{group_id}/announcements/{}{query_suffix}", t.id)
        }
        Some(t) => format!("{base}/groups/{group_id}/discussion_topics/{}{query_suffix}", t.id),
        None if is_announcement => format!("{base}/groups/{group_id}/announcements{query_suffix}"),
        None => format!("{base}/groups/{group_id}/discussion_topics{query_suffix}"),
    };

    let is_module_item = match &existing_topic {
        Some(t) => ddb::has_context_module_tag(pool, t.id, t.assignment_id).await?,
        None => false,
    };
    env.insert("ASSIGNMENT_ID".into(), json!(existing_topic.as_ref().and_then(|t| t.assignment_id)));
    env.insert("CONTEXT_ACTION_SOURCE".into(), json!("discussion_topic"));
    env.insert("CONTEXT_ID".into(), json!(group_id));
    env.insert("GROUP_CONTEXT_TYPE".into(), json!(ctx.group.context_type));
    env.insert("DISCUSSION_TOPIC".into(), Value::Object(hash));
    env.insert("GROUP_CATEGORIES".into(), json!([]));
    env.insert(
        "ALLOW_ASSIGN_TO_DIFFERENTIATION_TAGS".into(),
        json!(account_inherited_bool(&account_chain, "allow_assign_to_differentiation_tags", false)),
    );
    env.insert(
        "CAN_MANAGE_DIFFERENTIATION_TAGS".into(),
        json!(ctx.can("manage_tags_add") || ctx.can("manage_tags_edit") || ctx.can("manage_tags_delete")),
    );
    env.insert("HAS_GRADING_PERIODS".into(), json!(active_grading_periods.is_some()));
    env.insert("ANNOUNCEMENTS_LOCKED".into(), json!(false));
    env.insert(
        "CREATE_ANNOUNCEMENTS_UNLOCKED".into(),
        json!(shell.prefs.truthy("create_announcements_unlocked")),
    );
    env.insert("USAGE_RIGHTS_REQUIRED".into(), json!(usage_rights_required));
    env.insert("IS_MODULE_ITEM".into(), json!(is_module_item));
    env.insert(
        "PERMISSIONS".into(),
        json!({
            "manage_files": ctx.can("manage_files_add") || ctx.can("manage_files_edit") || ctx.can("manage_files_delete"),
            "manage_grading_schemes": ctx.can("manage_grading_schemes"),
            "set_grading_scheme": ctx.can("set_grading_scheme"),
        }),
    );
    env.insert(
        "REACT_DISCUSSIONS_POST".into(),
        json!(fenv.feature_enabled(&course_target, "react_discussions_post").await?),
    );
    env.insert(
        "allow_student_anonymous_discussion_topics".into(),
        json!(course_settings.truthy("allow_student_anonymous_discussion_topics")),
    );
    env.insert("context_is_not_group".into(), json!(false));
    env.insert(
        "GRADING_SCHEME_UPDATES_ENABLED".into(),
        json!(fenv.feature_enabled(&site_admin_target, "grading_scheme_updates").await?),
    );
    env.insert(
        "ARCHIVED_GRADING_SCHEMES_ENABLED".into(),
        json!(fenv.feature_enabled(&site_admin_target, "archived_grading_schemes").await?),
    );
    env.insert(
        "DISCUSSION_CHECKPOINTS_ENABLED".into(),
        json!(fenv.feature_enabled(&course_account_target, "discussion_checkpoints").await?),
    );
    env.insert(
        "ASSIGNMENT_EDIT_PLACEMENT_NOT_ON_ANNOUNCEMENTS".into(),
        json!(
            fenv.feature_enabled(&site_admin_target, "assignment_edit_placement_not_on_announcements")
                .await?
        ),
    );
    let comments_disabled = match &course_chain {
        Some(chain) => crate::page::env_helpers::course_inherited_bool(
            course_env.as_ref().and_then(|c| c.settings.as_deref()), chain, "lock_all_announcements", false,
        ),
        None => account_inherited_bool(&account_chain, "lock_all_announcements", false),
    };
    env.insert("ANNOUNCEMENTS_COMMENTS_DISABLED".into(), json!(comments_disabled));
    env.insert("DISCUSSION_DEFAULT_EXPAND_ENABLED".into(), json!(true));
    env.insert("DISCUSSION_DEFAULT_SORT_ENABLED".into(), json!(true));
    env.insert("DISCUSSION_CONTENT_LOCKED".into(), json!(false));
    env.insert("DEFAULT_DISCUSSION_SETTINGS".into(), Value::Null);
    env.insert("SECTION_LIST".into(), json!([]));
    env.insert("POST_TO_SIS".into(), json!(post_to_sis));
    if post_to_sis && is_new {
        let default = account_inherited_bool(&account_chain, "sis_default_grade_export", false);
        env.insert("POST_TO_SIS_DEFAULT".into(), json!(default));
    }
    env.insert(
        "STUDENT_PLANNER_ENABLED".into(),
        json!(
            ctx.can("manage_course_content_add")
                || ctx.can("manage_course_content_edit")
                || ctx.can("manage_course_content_delete")
        ),
    );
    env.insert("SECTION_SPECIFIC_DISCUSSIONS_ENABLED".into(), json!(false));
    sis.insert(&mut env);
    env.insert("SIS_NAME".into(), json!(sis_name));
    env.insert("CANCEL_TO".into(), json!(cancel_to));
    if let Some(periods) = active_grading_periods {
        env.insert("active_grading_periods".into(), Value::Array(periods));
    }
    if ctx.can("read") {
        env.insert("context_id".into(), json!(group_id));
        env.insert("context_type".into(), json!("Group"));
    }
    if is_new || existing_topic.as_ref().is_some_and(|t| t.assignment_id.is_none()) {
        env.insert(
            "ASSIGNMENT_SECURE_PARAMS".into(),
            json!(assignment_secure_params_jwt(crate::security_yml::signing_key()?)),
        );
    }
    if let (Some(ce), Some(cc)) = (&course_env, &course_chain) {
        insert_conditional_release_js_env(
            &mut env,
            pool,
            ce,
            cc,
            true,
            &ConditionalReleaseOpts { active_rules_at: None, can_read_or_manage_assignments: false },
        )
        .await?;
    }

    let l = shell.locale.as_str();
    let (active_tab, crumbs) = match &existing_topic {
        Some(topic) => {
            let (tab, sec) = if topic.is_announcement() {
                (
                    "announcements",
                    Crumb::link(
                        crate::i18n::t(l, "crumbs.announcements", "Announcements", &[]),
                        format!("/groups/{group_id}/announcements"),
                    ),
                )
            } else {
                (
                    "discussions",
                    Crumb::link(
                        crate::i18n::t(l, "crumbs.discussions", "Discussions", &[]),
                        format!("/groups/{group_id}/discussion_topics"),
                    ),
                )
            };
            let tc = Crumb::link(
                topic.title.clone().unwrap_or_default(),
                format!("/groups/{group_id}/discussion_topics/{}", topic.id),
            );
            (
                tab,
                vec![
                    sec,
                    tc,
                    Crumb::text(crate::i18n::t(l, "discussion_topics.edit_crumb", "Edit", &[])),
                ],
            )
        }
        None => ("", vec![]),
    };
    let page_title = match (is_announcement, is_new) {
        (true, true) => crate::i18n::t(l, "title.new_announcement", "New Announcement", &[]),
        (true, false) => crate::i18n::t(l, "title.edit_announcement", "Edit Announcement", &[]),
        (false, true) => crate::i18n::t(l, "title.new_topic", "New Discussion Topic", &[]),
        (false, false) => crate::i18n::t(l, "title.edit_topic", "Edit Discussion Topic", &[]),
    };
    // respond_to can choose HTML via */* while js_env still sees the
    // original JSON XHR format.
    if !req.html_format && !crate::api::format::negotiated_accept(&headers)
        .is_some_and(crate::api::format::browser_like_accept)
    {
        let layout = move |p: Page| {
            let mut p = ctx.page(Page { title: Some(page_title), instui_topnav: true, ..p });
            p.js_bundles.insert(0, "discussion_topic_edit_v2");
            p.css_bundles = vec!["discussions_index", "learning_outcomes", "conditional_release_editor"];
            p
        };
        let nf = page::error_pages::NotFound {
            layout: Some(Box::new(layout)),
            active_tab: (!active_tab.is_empty()).then_some(active_tab),
            ..Default::default()
        };
        return page::error_pages::render_not_acceptable(&mut req, Some(&shell), &headers, nf).await;
    }
    let page = ctx.page(Page {
        title: Some(page_title),
        context_crumbs: 1,
        js_bundles: vec!["discussion_topic_edit_v2"],
        css_bundles: vec!["discussions_index", "learning_outcomes", "conditional_release_editor"],
        env,
        crumbs,
        active_tab: (!active_tab.is_empty()).then_some(active_tab.into()),
        context_in_env: true,
        instui_topnav: true,
        mobile_embed: is_mobile_embed,
        content: String::new(),
        ..Page::default()
    });
    super::pages::render_editor(&req, &shell, page, &headers).await
}
