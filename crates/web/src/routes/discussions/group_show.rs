//! `DiscussionTopicsController#show` for a group (`GET /groups/:group_id/discussion_topics/:id`),
//! ungraded topics without module items.

use axum::http::header;
use axum::response::Response;
use base64::Engine as _;
use canvas_db::discussions_store::{self as ddb, TopicParticipantUpsert};
use canvas_db::feature_flags::ContextRef;
use canvas_db::page_env_store as penv;
use canvas_flags::{Env as FlagEnv, Target};
use canvas_policy::Policy;
use canvas_policy::coursework_facts::{CourseworkScope, load as load_coursework};
use canvas_policy::enrollment_facts::{GroupScope, load_groups};
use canvas_policy::facts::Settings;
use canvas_policy::ids::{AccountId, CourseId, UserId};
use serde_json::{Map, Value, json};

use super::parse_local_id;
use crate::api::Fallback;
use crate::page::env_helpers::{
    ConditionalReleaseOpts, account_inherited_bool, insert_conditional_release_js_env,
    insert_student_context_cards_js_env,
};
use crate::page::rce::{RceInputs, ToolContext, insert_rce_js_env};
use crate::page::{self, Crumb, GroupShell, Page, Req, Shell};
use crate::policy_flags::PolicyFlags;

const RIGHTS: &[&'static str] = &[
    "read",
    "read_forum",
    "read_announcements",
    "manage",
    "read_as_admin",
    "moderate_forum",
    "post_to_forum",
    "create_forum",
    "manage_tags_add",
    "manage_tags_edit",
    "manage_tags_delete",
    "manage_files_add",
    "manage_files_edit",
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

fn auto_discovery_link(kind: &str, href: &str, title: &str) -> String {
    let mime = if kind == "atom" { "application/atom+xml" } else { "application/rss+xml" };
    format!(
        r#"<link rel="alternate" type="{mime}" title="{}" href="{}" />"#,
        page::nav::esc(title),
        page::nav::esc(href),
    )
}

/// `flash[:error]` and a redirect to the group's topic or announcement list.
fn unreadable_redirect(
    req: &Req,
    headers: &header::HeaderMap,
    base_url: &str,
    group_id: i64,
    announcement: bool,
) -> Result<Response, Fallback> {
    let list = if announcement { "announcements" } else { "discussion_topics" };
    let mut res = crate::routes::modules::redirect_302(&format!("{base_url}/groups/{group_id}/{list}"), true)?;
    super::pages::flash_unreadable(req, headers, &mut res, announcement);
    Ok(res)
}

pub(crate) async fn group_topic_show_inner(
    mut req: Req,
    raw_group: String,
    raw_id: String,
    headers: header::HeaderMap,
) -> Result<Response, Fallback> {
    crate::api::format::segment(&raw_group)?;
    let (raw_id, non_html) = super::pages::show_id(&raw_id, req.html_format)?;
    // `layout: (params[:embed] == "true") ? "mobile_embed" : true`
    let is_mobile_embed = req.params.get("embed") == Some("true");
    req.html_format = !non_html;
    if non_html && req.ctx.login.is_none() {
        return Err(Fallback::UNAUTHORIZED);
    }
    let group_id = crate::api::find::group_id(&req.ctx, &raw_group).await?.ok_or(Fallback::NOT_FOUND)?;
    let topic_id = parse_local_id(&raw_id)?;
    req.ctx.localized = true;
    let shell = if is_mobile_embed { Shell::load_allow_embed(&req).await? } else { Shell::load(&req).await? };
    let ctx = GroupShell::load(&req, &shell, group_id, RIGHTS).await?;
    if non_html {
        // the 406 comes after the read-state writes: nothing it can't render may follow them
        crate::page::error_pages::not_acceptable_unported(&req, &headers, Some(&shell))?;
    }
    if !ctx.can("read") {
        return super::pages::render_group_unauthorized(
            &req,
            &shell,
            ctx,
            &headers,
            Map::new(),
            None,
            false,
            true,
        )
        .await;
    }
    // `None` for a group in an account
    let course_id = ctx.parent_course.as_ref().map(|c| c.id);

    let pool = req.ctx.app.db.default_pool();
    let me = shell.user.id;
    let now = req.ctx.clock.now_naive();
    let Some(topic) = ddb::find_topic(pool, "Group", group_id, topic_id, false).await? else {
        return super::pages::group_topic_not_found(&req, &shell, ctx, &headers).await;
    };
    if topic.workflow_state == "deleted" {
        let loc = format!("{}/groups/{group_id}/discussion_topics", shell.base_url);
        return super::pages::redirect_with_notice(&req, &headers, &loc, "That topic has been deleted");
    }
    // a graded child topic shares its root's assignment (`belongs_to`, so a
    // deleted one too)
    let asg = match topic.assignment_id {
        Some(aid) => ddb::group_topic_assignment(pool, aid).await?.map(|a| (aid, a)),
        None => None,
    };
    let asg_course_id = asg.as_ref().map(|(_, a)| a.context_id);
    let preferred = req.params.get("module_item_id").and_then(|s| s.parse::<i64>().ok());
    let sequence_tag = ddb::find_topic_module_tag(
        pool, topic.id, topic.root_topic_id, topic.assignment_id, preferred,
    ).await?;

    let fenv = flag_env(&req, &shell);
    let gscope = GroupScope {
        users: vec![UserId(me)],
        accounts: vec![AccountId(shell.site_admin), AccountId(shell.root.id), AccountId(ctx.account_id)],
        courses: course_id.into_iter().chain(asg_course_id.filter(|c| Some(*c) != course_id)).map(CourseId).collect(),
        groups: vec![group_id],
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
    super::pages::load_topic_modules(&req, &mut facts, me).await?;
    let (can_read, can_attach_topic, topic_admin, course_admin, can_reply, can_update_asg, course_grader) =
        PolicyFlags::new(&req.ctx.app.flags)
        .settle(&fenv, |features| {
            let p = Policy::new(&facts, features, now);
            let u = Some(UserId(me));
            let dt = &facts.coursework.discussion_topics[&topic.id];
            let c = course_id.map(|cid| &facts.courses[&CourseId(cid)]);
            // `AssignmentPresenter#can_view_speed_grader_link?` on the assignment's course
            let ac = asg_course_id.map(|cid| &facts.courses[&CourseId(cid)]);
            let a = topic.assignment_id.and_then(|aid| facts.coursework.assignments.get(&aid));
            (
                p.grants(dt, u, "read") && p.topic_visible(dt, u),
                p.grants(dt, u, "attach"),
                p.grants(dt, u, "read_as_admin"),
                c.is_some_and(|c| p.grants(c, u, "read_as_admin")),
                p.grants(dt, u, "reply"),
                a.is_some_and(|a| p.grants(a, u, "update")),
                ac.map(|c| (p.grants(c, u, "manage_grades") || p.grants(c, u, "view_all_grades"), p.grants(c, u, "read_as_admin"))),
            )
        })
        .await?;

    let ann_hidden_by_date = topic.is_announcement()
        && topic.user_id != Some(me)
        && !ctx.can("manage")
        && !ctx.can("read_as_admin")
        && (topic.lock_at.is_some_and(|t| now > t) || topic.unlock_at.is_some_and(|t| t > now));
    let readable = can_read && !ann_hidden_by_date;
    if !readable && !non_html {
        ddb::log_asset_access(
            pool, me, "Group", group_id, topic.root_account_id, &format!("discussion_topic_{}", topic.id),
            "topics", "topics", topic.title.as_deref(), ctx.has_membership_row.then_some("GroupMembership"), now,
        ).await?;
        return unreadable_redirect(&req, &headers, &shell.base_url, group_id, topic.is_announcement()).map_err(Fallback::after_write);
    }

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
    let account_ids: Vec<i64> = account_chain.iter().map(|a| a.id).collect();
    let lock = super::pages::topic_lock(&req, &shell, &facts, topic.id, !topic_admin).await?;
    let locked_no_view = !readable || (!topic_admin && lock.blocks_view());

    let root_target = Target::existing(&fenv, ContextRef::Account(ctx.group.root_account_id)).await?;
    // `Group#feature_enabled?` and `discussion_checkpoints_enabled?` defer to the context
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
    let site_admin_target = Target::existing(&fenv, ContextRef::Account(shell.site_admin)).await?;

    let unfiled_folder_id = if readable {
        Some(canvas_db::files_store::get_or_create_unfiled_folder(pool, "User", me, 0, now).await?.id)
    } else {
        None
    };

    let existing_part =
        ddb::topic_participants_for_user(pool, &[topic.id], me).await?.into_iter().next();
    let cur_state = existing_part.as_ref().map(|p| p.workflow_state.as_str()).unwrap_or("unread");
    if let Some(cid) = course_id.filter(|_| !locked_no_view) {
        super::module_action::topic_module_action(
            &req.ctx, cid, me, &topic, super::module_action::ModuleAction::Read,
        ).await?;
    }
    if cur_state != "read" && !locked_no_view {
        // write-safety: Rails' rerun finds it read (a stream item's `asset_type`
        // is the base class, for announcements too)
        ddb::update_stream_item_read_state(pool, "DiscussionTopic", topic.id, me, "read").await?;
        let default_unread = ddb::subentry_counts_by_topic(pool, &[topic.id])
            .await?
            .into_iter()
            .next()
            .map(|(_, c)| c as i32)
            .unwrap_or(0);
        // write-safety: Rails' rerun finds the participant
        ddb::upsert_topic_participant(
            pool,
            &TopicParticipantUpsert {
                topic_id: topic.id,
                user_id: me,
                root_account_id: topic.root_account_id,
                default_unread_count: default_unread,
                default_subscribed: topic.user_id == Some(me) && !topic.is_announcement(),
                summary_enabled: topic.summary_enabled,
                new_state: Some("read"),
                offset: 0,
                new_count: topic.is_announcement().then_some(0),
                subscribed: None,
                now,
            },
        )
        .await?;
    }

    if non_html {
        // `respond_to { format.html }` raises before `log_page_view` records the access
        let topic_title = topic.title.clone().unwrap_or_default();
        let l = shell.locale.as_str();
        let title = crate::i18n::join_title(l, &[&crate::i18n::t(l, "titles.topic", "Topic", &[]), &topic_title]);
        let active_tab = if topic.is_announcement() { "announcements" } else { "discussions" };
        let announcement = topic.is_announcement();
        let layout = move |p: Page| {
            let mut p = ctx.page(Page { title: Some(title), instui_topnav: true, ..p });
            if readable {
                p.js_bundles.insert(0, "discussion_topics_post");
                p.css_bundles = vec!["discussions_index", "learning_outcomes", "enhanced_rubrics"];
            } else {
                p.flash_now.push(("error", super::pages::unreadable_message(announcement).to_owned()));
            }
            p
        };
        let nf = crate::page::error_pages::NotFound { layout: Some(Box::new(layout)), active_tab: Some(active_tab), ..Default::default() };
        let mut response = crate::page::error_pages::render_not_acceptable(&mut req, Some(&shell), &headers, nf)
            .await.map_err(|f| Fallback::after_write(f.0))?;
        if !readable {
            super::pages::flash_unreadable(&req, &headers, &mut response, topic.is_announcement());
        }
        return Ok(response);
    }

    // `asset_string` names the base class: an Announcement is a discussion_topic
    let asset_str = format!("discussion_topic_{}", topic.id);
    ddb::log_asset_access(
        pool,
        me,
        "Group",
        group_id,
        ctx.group.root_account_id,
        &asset_str,
        "topics",
        "topics",
        topic.title.as_deref(),
        ctx.has_membership_row.then_some("GroupMembership"),
        now,
    )
    .await?;

    let mut env = Map::new();
    let base = &shell.base_url;
    let domain = base.split("://").nth(1).unwrap_or(base);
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
    if ctx.can("manage") {
        insert_student_context_cards_js_env(
            &mut env,
            pool,
            base,
            ToolContext::Group(group_id),
            &account_ids,
            |r| ctx.try_can(r),
            false,
        )
        .await?;
    }

    let mut current_page: i64 = 0;
    let mut deep_link_val: Option<Value> = None;
    if let Some(eid) = req.params.get("entry_id").and_then(|s| s.parse::<i64>().ok()) {
        if let Some((entry, top_created_at)) = ddb::find_entry_for_deep_link(pool, topic.id, eid).await? {
            deep_link_val = Some(json!({
                "root_entry_id": entry.root_entry_id,
                "parent_id": entry.parent_id,
                "entry_id": entry.id,
            }));
            let sort_order = if topic.sort_order_locked {
                topic.sort_order.as_str()
            } else {
                match existing_part.as_ref().map(|p| p.sort_order.as_str()) {
                    Some("inherit") => topic.sort_order.as_str(),
                    Some(other) => other,
                    None => "asc",
                }
            };
            let before =
                ddb::count_root_entries_before(pool, topic.id, top_created_at, sort_order == "desc").await?;
            current_page = before / 20;
        }
    }
    env.insert("per_page".into(), json!(20));
    env.insert("split_screen_view_initial_page_size".into(), json!(5));
    env.insert("current_page".into(), json!(current_page));
    if let Some(dl) = deep_link_val {
        env.insert("discussions_deep_link".into(), dl);
    }
    if let (Some((kind, id)), Some(cid)) = (sequence_tag, course_id) {
        env.insert("SEQUENCE".into(), json!({
            "ASSET_TYPE": if kind == "Assignment" { "Assignment" } else { "Discussion" },
            "ASSET_ID": id,
            "COURSE_ID": cid,
        }));
    }

    // `allows_speed_grader?` and `can_view_speed_grader_link?` (course not concluded)
    if let (Some((aid, a)), Some((grades, admin))) = (&asg, course_grader) {
        let cid = a.context_id;
        let concluded = canvas_db::notify_store::course_concluded(pool, cid, now).await?;
        let grader = if concluded { admin } else { grades };
        if a.workflow_state == "published" && grader && ddb::course_allows_speed_grader(pool, cid).await? {
            env.insert(
                "SPEEDGRADER_URL_TEMPLATE".into(),
                json!(format!("/courses/{cid}/gradebook/speed_grader?assignment_id={aid}&student_id=%3Astudent_id")),
            );
        }
    }

    // an account doesn't respond to `allow_student_forum_attachments`
    let allow_student_att = course_id.is_some() && course_settings.not_false("allow_student_forum_attachments");
    let available_for = topic.published() && lock == super::pages::TopicLock::Open;
    let can_attach_entries =
        can_attach_topic || (allow_student_att && ctx.can("post_to_forum") && available_for);
    let disc_checkpoints = fenv.feature_enabled(&course_account_target, "discussion_checkpoints").await?;
    // `user_can_summarize?` and insights need a course
    let is_instructor = match course_id {
        Some(cid) => course_admin || ddb::user_is_course_instructor(pool, cid, me).await?,
        None => false,
    };
    let user_can_summarize = !topic.is_announcement()
        && is_instructor
        && fenv.feature_enabled(&course_target, "discussion_summary").await?;
    let user_can_insights = !topic.is_announcement()
        && is_instructor
        && fenv.feature_enabled(&course_target, "discussion_insights").await?;
    let user_uuid = shell.user.uuid.as_deref().unwrap_or("");
    let raw_key = format!("{user_uuid}vyfW=;[p-0?:{{P_=HUpgraqe;njalkhpvoiulkimmaqewg");
    let b64 = base64::engine::general_purpose::STANDARD.encode(raw_key.as_bytes());
    let mut cache_key = String::with_capacity(b64.len() + 4);
    for chunk in b64.as_bytes().chunks(60) {
        cache_key.push_str(std::str::from_utf8(chunk).unwrap_or(""));
        cache_key.push('\n');
    }
    let summary_enabled =
        existing_part.as_ref().map(|p| p.summary_enabled).unwrap_or(topic.summary_enabled);

    env.insert("course_id".into(), json!(course_id));
    env.insert("context_type".into(), json!(topic.context_type));
    env.insert("context_id".into(), json!(group_id));
    let mut edit_url = format!("/groups/{group_id}/discussion_topics/{}/edit", topic.id);
    if is_mobile_embed {
        edit_url.push_str("?embed=true");
    }
    env.insert("EDIT_URL".into(), json!(edit_url));
    env.insert(
        "INSIGHTS_URL".into(),
        json!(format!("/groups/{group_id}/discussion_topics/{}/insights", topic.id)),
    );
    // graded topics only exist in course groups
    let asg_course = asg_course_id.unwrap_or_default();
    env.insert(
        "PEER_REVIEWS_URL".into(),
        asg.as_ref().map_or(Value::Null, |(aid, _)| json!(format!("/courses/{asg_course}/assignments/{aid}/peer_reviews"))),
    );
    env.insert(
        "ALLOW_ASSIGN_TO_DIFFERENTIATION_TAGS".into(),
        json!(account_inherited_bool(&account_chain, "allow_assign_to_differentiation_tags", false)),
    );
    env.insert(
        "CAN_MANAGE_DIFFERENTIATION_TAGS".into(),
        json!(ctx.can("manage_tags_add") || ctx.can("manage_tags_edit") || ctx.can("manage_tags_delete")),
    );
    env.insert("discussion_topic_id".into(), json!(topic.id));
    env.insert("manual_mark_as_read".into(), json!(shell.prefs.truthy("manual_mark_as_read")));
    env.insert("discussion_topic_menu_tools".into(), json!([]));
    env.insert("rce_mentions_in_discussions".into(), json!(!topic.anonymous()));
    env.insert(
        "discussion_grading_view".into(),
        json!(fenv.feature_enabled(&site_admin_target, "discussion_grading_view").await?),
    );
    env.insert(
        "discussion_entry_version_history".into(),
        json!(fenv.feature_enabled(&site_admin_target, "discussion_entry_version_history").await?),
    );
    env.insert("discussion_translation_available".into(), json!(false));
    env.insert("discussion_translation_feedback".into(), json!(false));
    env.insert("ai_translation_improvements".into(), json!(true));
    env.insert("cedar_translation".into(), json!(true));
    env.insert("discussion_translation_languages".into(), json!([]));
    env.insert("discussion_anonymity_enabled".into(), json!(true));
    env.insert("user_can_summarize".into(), json!(user_can_summarize));
    env.insert("user_can_access_insights".into(), json!(user_can_insights));
    env.insert(
        "discussion_pin_post".into(),
        json!(fenv.feature_enabled(&course_target, "discussion_pin_post").await?),
    );
    env.insert("discussion_summary_enabled".into(), json!(summary_enabled));
    env.insert("should_show_deeply_nested_alert".into(), json!(true));
    env.insert("can_attach_entries".into(), json!(can_attach_entries));
    env.insert(
        "DISCUSSION".into(),
        json!({
            "GRADED_RUBRICS_URL": asg.as_ref().map(|(aid, _)| format!("/courses/{asg_course}/assignments/{aid}/rubric")),
            "CONTEXT_RUBRICS_URL": if can_update_asg { format!("/courses/{asg_course}/rubrics") } else { String::new() },
            "ATTACHMENTS_FOLDER_ID": unfiled_folder_id,
            "ASSIGNMENT": asg.as_ref().map(|(aid, _)| format!("assignment_{aid}")),
            "preferences": {
                "discussions_splitscreen_view": shell.prefs.truthy("discussions_splitscreen_view"),
            },
        }),
    );
    env.insert(
        "apollo_caching".into(),
        json!(fenv.feature_enabled(&site_admin_target, "apollo_caching").await?),
    );
    env.insert("discussion_cache_key".into(), json!(cache_key));
    env.insert(
        "checkpointed_discussion_without_feature_flag".into(),
        asg.as_ref().map_or(Value::Null, |(_, a)| json!(a.has_sub_assignments && !disc_checkpoints)),
    );
    env.insert("DISCUSSION_CHECKPOINTS_ENABLED".into(), json!(disc_checkpoints));
    env.insert("DISCUSSION_DEFAULT_EXPAND_ENABLED".into(), json!(true));
    env.insert("DISCUSSION_DEFAULT_SORT_ENABLED".into(), json!(true));
    env.insert(
        "restore_discussion_entry".into(),
        json!(fenv.feature_enabled(&course_target, "restore_discussion_entry").await?),
    );
    env.insert("enhanced_rubrics_enabled".into(), json!(false));
    env.insert("PERMISSIONS".into(), json!({ "manage_rubrics": can_update_asg }));
    if let Some((aid, _)) = &asg {
        // `asset_processor_eula_js_env_for_discussion` for a group member who can reply
        if ctx.has_membership_row && can_reply && fenv.feature_enabled(&root_target, "lti_asset_processor_discussions").await? {
            let urls = if fenv.feature_enabled(&root_target, "lti_asset_processor").await? {
                crate::routes::lti::eula_launch_urls(pool, &shell.default_host, me, *aid).await?
            } else {
                json!([])
            };
            env.insert("ASSET_PROCESSOR_EULA_LAUNCH_URLS".into(), urls);
        }
    }
    // `ConditionalRelease::Service.enabled_in_context?` is false for an account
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

    let mut head_extra = String::new();
    let membership_uuid = if ctx.has_membership_row {
        ddb::user_group_membership_uuid(pool, group_id, me).await?
    } else {
        None
    };
    let feed = if let Some(uuid) = membership_uuid {
        Some(format!("group_membership_{uuid}"))
    } else if ctx.group.workflow_state == "available" {
        Some(format!("group_{}", ctx.group.uuid))
    } else {
        None
    };
    let l = shell.locale.as_str();
    if let Some(fc) = feed {
        let atom_title = crate::i18n::t(
            l,
            "discussion_topics.discussion_atom_feed_title",
            "Discussion Atom Feed",
            &[],
        );
        head_extra.push_str(&auto_discovery_link(
            "atom",
            &format!("/feeds/topics/{}/{fc}.atom", topic.id),
            &atom_title,
        ));
        if topic.podcast_enabled {
            let rss_title = crate::i18n::t(
                l,
                "discussion_topics.discussion_podcast_feed_title",
                "Discussion Podcast Feed",
                &[],
            );
            head_extra.push('\n');
            head_extra.push_str(&auto_discovery_link(
                "rss",
                &format!("/feeds/topics/{}/{fc}.rss", topic.id),
                &rss_title,
            ));
        }
    }

    let title = topic.title.clone().unwrap_or_default();
    let (active_tab, section_crumb) = if topic.is_announcement() {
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
    let topic_crumb =
        Crumb::link(title.clone(), format!("/groups/{group_id}/discussion_topics/{}", topic.id));
    let topic_prefix = crate::i18n::t(l, "titles.topic", "Topic", &[]);
    let page = ctx.page(Page {
        title: Some(crate::i18n::join_title(l, &[&topic_prefix, &title])),
        js_bundles: vec!["discussion_topics_post"],
        css_bundles: vec!["discussions_index", "learning_outcomes", "enhanced_rubrics"],
        body_classes: if is_mobile_embed { vec!["mobile-embed"] } else { vec![] },
        mobile_embed: is_mobile_embed,
        env,
        crumbs: vec![section_crumb, topic_crumb],
        active_tab: Some(active_tab.into()),
        context_in_env: true,
        instui_topnav: true,
        head_extra,
        content: String::new(),
        ..Page::default()
    });
    page::render(&req, &shell, page).await
}
