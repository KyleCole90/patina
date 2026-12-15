//! The part of `routes::pages::html` other areas use; the rest is in
//! rust/crates/web-modules/src/routes/pages/html.rs.

use canvas_db::feature_flags::ContextRef;
use canvas_db::page_env_store::{self as pedb, BlueprintStatus};
use canvas_db::pages_store as db;
use canvas_db::pages_store::{CourseRow, WikiPageRow, WikiRow};
use canvas_flags::{Env, Target};
use canvas_policy::Policy;
use canvas_policy::ids::{CourseId, UserId};
use canvas_policy::wiki_page::WikiPageLockInfo;
use canvas_serializers::{Need, Rows};
use serde_json::{Map, Value, json};

use super::json::{PageJsonOpts, build_wiki_page_json_raw};
use super::PageContext;
use crate::api::Fallback;
use crate::page::wiki_env::EditorFeature;
use crate::page::{Req, Shell};
use crate::policy_flags::PolicyFlags;

pub async fn flag_on(fenv: &Env<'_>, target: ContextRef, name: &str) -> Result<bool, Fallback> {
    match Target::load(fenv, target).await? {
        Some(t) => Ok(fenv.feature_enabled(&t, name).await?),
        None => Ok(false),
    }
}

pub const WIKI_PAGE_MC_LOCK_KEYS: &[&str] = &[
    "content",
    "settings",
    "state",
    "points",
    "due_dates",
    "availability_dates",
];

pub async fn wiki_page_master_course_api_data(
    pool: &canvas_db::PgPool,
    course_id: i64,
    pg: &WikiPageRow,
    include_defaults: bool,
) -> Result<Option<Map<String, Value>>, Fallback> {
    use canvas_db::discussions_store as ddb;
    use crate::routes::discussions::edit_page::{default_restrictions_for_type, parse_mc_restrictions};

    match pedb::course_blueprint_status(pool, course_id).await? {
        BlueprintStatus::Master => {
            let Some(tpl) = ddb::find_full_master_template(pool, course_id).await? else {
                return Ok(None);
            };
            let raw = ddb::master_content_tag_restrictions_by_content(
                pool,
                tpl.id,
                "WikiPage",
                &[pg.id],
            )
            .await?
            .into_iter()
            .next()
            .and_then(|(_, r)| r);
            let restrictions = parse_mc_restrictions(raw.as_deref());
            let is_restricted = restrictions.values().any(|v| v.as_bool() == Some(true));
            let mut m = Map::new();
            m.insert("is_master_course_master_content".into(), json!(true));
            m.insert("restricted_by_master_course".into(), json!(is_restricted));
            if is_restricted {
                m.insert("master_course_restrictions".into(), Value::Object(restrictions));
            }
            if include_defaults {
                let defaults = default_restrictions_for_type(&tpl, "WikiPage");
                m.insert("default_restrictions".into(), Value::Object(defaults));
            }
            Ok(Some(m))
        }
        BlueprintStatus::Child => {
            if let Some(mid) = pg
                .migration_id
                .as_deref()
                .filter(|m| m.starts_with("mastercourse_"))
            {
                let raw = ddb::child_content_restrictions_by_migration_ids(
                    pool,
                    &[mid.to_string()],
                )
                .await?
                .into_iter()
                .next()
                .and_then(|(_, r)| r);
                let restrictions = parse_mc_restrictions(raw.as_deref());
                let all_locked = restrictions.get("all").and_then(Value::as_bool) == Some(true);
                let is_restricted = all_locked
                    || WIKI_PAGE_MC_LOCK_KEYS
                        .iter()
                        .any(|k| restrictions.get(*k).and_then(Value::as_bool) == Some(true));
                let mut m = Map::new();
                m.insert("is_master_course_child_content".into(), json!(true));
                m.insert("restricted_by_master_course".into(), json!(is_restricted));
                if is_restricted {
                    m.insert("master_course_restrictions".into(), Value::Object(restrictions));
                }
                Ok(Some(m))
            } else {
                Ok(Some(Map::new()))
            }
        }
        BlueprintStatus::None => Ok(None),
    }
}

/// WikiPage.temp_record is never inserted. The synthetic id lets the
/// normal page policy evaluate the temporary page too.
pub fn add_temporary_page_facts(facts: &mut canvas_policy::facts::Facts, pg: &WikiPageRow) {
    facts.wiki.wiki_pages.insert(
        0,
        canvas_policy::wiki_page::WikiPage {
            id: 0,
            wiki_id: pg.wiki_id,
            context: canvas_policy::wiki_page::WikiContext::Course(CourseId(pg.context_id)),
            workflow_state: pg.workflow_state.clone(),
            editing_roles: pg.editing_roles.clone(),
            unlock_at: None,
            lock_at: None,
            assignment_id: None,
            could_be_locked: false,
            only_visible_to_overrides: false,
        },
    );
}

#[allow(clippy::too_many_arguments)]
pub fn temporary_course_page(
    cid: i64, root_id: i64, wid: i64, title: String, url: String,
    editing_roles: String, workflow_state: String, body: Option<String>, now: chrono::NaiveDateTime,
) -> WikiPageRow {
    WikiPageRow {
        id: 0,
        wiki_id: wid,
        title: Some(title),
        body,
        workflow_state,
        user_id: None,
        created_at: now,
        updated_at: now,
        url: Some(url),
        protected_editing: Some(false),
        editing_roles: Some(editing_roles),
        revised_at: None,
        could_be_locked: Some(false),
        cloned_item_id: None,
        migration_id: None,
        assignment_id: None,
        old_assignment_id: None,
        todo_date: None,
        context_id: cid,
        context_type: "Course".to_string(),
        root_account_id: Some(root_id),
        publish_at: None,
        current_lookup_id: None,
        unlock_at: None,
        lock_at: None,
        only_visible_to_overrides: false,
    }
}

pub async fn determine_editor_feature(
    fenv: &Env<'_>,
    course: &CourseRow,
) -> Result<EditorFeature, Fallback> {
    let bce_acct = flag_on(fenv, ContextRef::Account(course.account_id), "block_content_editor").await?;
    let bce = bce_acct && flag_on(fenv, ContextRef::Course(course.id), "block_content_editor_eap").await?;
    if bce {
        return Ok(EditorFeature::BlockContentEditor);
    }
    let be = flag_on(fenv, ContextRef::Account(course.account_id), "block_editor").await?;
    if be {
        return Ok(EditorFeature::BlockEditor);
    }
    Ok(EditorFeature::None)
}

/// `locked_for?(user, check_policies: true, deep_check_if_needed: true)` for a user or
/// nobody. Where the facts can't decide, the module progressions are evaluated as Rails
/// does and the `lock_at` check follows.
pub async fn eval_page_lock_deep_for(
    req: &Req,
    fenv: &Env<'_>,
    facts: &canvas_policy::facts::Facts,
    page_id: i64,
    me: Option<UserId>,
    now: chrono::NaiveDateTime,
) -> Result<WikiPageLockInfo, Fallback> {
    let Some(wp) = facts.wiki.wiki_pages.get(&page_id).filter(|_| page_id != 0) else {
        return Ok(WikiPageLockInfo::Unlocked);
    };
    let mut flags = PolicyFlags::new(&req.ctx.app.flags);
    let outcome = flags.settle(fenv, |fl| Policy::new(facts, fl, now).wiki_page_lock_info(wp, me, true, true)).await?;
    // (nobody is locked out before any evaluation, so only a user gets here)
    let (WikiPageLockInfo::NeedsEvaluation, Some(uid)) = (&outcome, me) else {
        return Ok(outcome);
    };
    let lf = &facts.wiki.module_locks;
    if let Some(module) = crate::routes::modules::progression::item_locked_deep(&req.ctx, lf, "WikiPage", page_id, uid.0).await? {
        return Ok(WikiPageLockInfo::Module { asset_string: format!("wiki_page_{page_id}"), module });
    }
    Ok(flags.settle(fenv, |fl| Policy::new(facts, fl, now).wiki_page_lock_after_modules(wp, me)).await?)
}

/// CoursesController#show sets the same wiki ENV as a page view, without
/// marking the page as read for module completion.
pub async fn course_home_wiki_json(
    req: &Req,
    shell: &Shell,
    fenv: &Env<'_>,
    facts: &canvas_policy::facts::Facts,
    wiki: &WikiRow,
    pg: &WikiPageRow,
    perm_links: bool,
) -> Result<(Value, String), Fallback> {
    let course = db::find_course(req.ctx.app.db.default_pool(), pg.context_id).await?.ok_or(Fallback::NOT_FOUND)?;
    let editor = determine_editor_feature(fenv, &course).await?;
    wiki_env_json(req, shell, fenv, facts, &course, wiki, pg, perm_links, editor, false).await
}

#[allow(clippy::too_many_arguments)]
pub async fn wiki_env_json(
    req: &Req,
    shell: &Shell,
    fenv: &Env<'_>,
    facts: &canvas_policy::facts::Facts,
    course: &CourseRow,
    wiki: &WikiRow,
    pg: &WikiPageRow,
    perm_links: bool,
    editor_feature: EditorFeature,
    record_read: bool,
) -> Result<(Value, String), Fallback> {
    let pool = req.ctx.app.db.default_pool();
    let now = req.ctx.clock.now_naive();
    let me = (!shell.anonymous).then_some(UserId(shell.user.id));
    let deep_lock = eval_page_lock_deep_for(req, fenv, facts, pg.id, me, now).await?;
    let page_is_locked = deep_lock != WikiPageLockInfo::Unlocked;
    // `context_module_action(nil, ...)` does nothing
    if record_read && pg.id != 0 && !page_is_locked && me.is_some() {
        crate::routes::discussions::module_action::context_module_action(
            &req.ctx,
            course.id,
            shell.user.id,
            &[("WikiPage", pg.id)],
            crate::routes::discussions::module_action::ModuleAction::Read,
        )
        .await?;
    }
    let lookup_slug = if perm_links && pg.id != 0 {
        if let Some(lid) = pg.current_lookup_id {
            db::lookup_slugs(pool, &[lid]).await?.pop().map(|(_, s)| s)
        } else {
            None
        }
    } else {
        None
    };
    let effective_url = if perm_links {
        lookup_slug.clone().or_else(|| pg.url.clone()).unwrap_or_default()
    } else {
        pg.url.clone().unwrap_or_default()
    };
    let block_editor = if editor_feature != EditorFeature::None && pg.id != 0 {
        db::find_block_editors(pool, &[pg.id]).await?.into_iter().next()
    } else {
        None
    };
    let user_ids: Vec<i64> = pg.user_id.into_iter().collect();
    let need = Need {
        course: Some(course.id),
        users: user_ids,
        ..Need::default()
    };
    let rows = Rows::load(pool, &need, shell.root.id).await?;
    let has_brand_overrides = db::account_has_brand_config(pool, course.root_account_id).await?;
    let rewritten_body = if !page_is_locked && !(editor_feature != EditorFeature::None && block_editor.is_some()) {
        Some(
            super::json::resolve_page_body(
                &crate::user_content::Req { ctx: &req.ctx, origin: &shell.base_url, no_verifiers: false },
                "Course",
                course.id,
                pg.id,
                me.map(|u| u.0),
                has_brand_overrides,
                pg.body.as_deref(),
            )
            .await?,
        )
    } else {
        None
    };
    let can_edit_page = if pg.id != 0 {
        PolicyFlags::new(&req.ctx.app.flags)
            .settle(fenv, |fl| {
                let p = Policy::new(facts, fl, now);
                let wp = p.wiki_page(pg.id);
                p.grants(wp, me, "update") || p.grants(wp, me, "update_content")
            })
            .await?
    } else {
        false
    };
    let master_course_data = if can_edit_page {
        wiki_page_master_course_api_data(pool, course.id, pg, false)
            .await?
            .filter(|m| !m.is_empty())
    } else {
        None
    };
    let opts = PageJsonOpts {
        include_body: true,
        block_editor_flag: editor_feature == EditorFeature::BlockEditor,
        block_content_editor_enabled: editor_feature == EditorFeature::BlockContentEditor,
        permanent_page_links: perm_links,
        has_brand_overrides,

        deep_lock: Some(deep_lock),
        rewritten_body,
        master_course_data,
    };
    let cdn_origin = req.cdn_host.as_deref().map(|h| format!("{}://{h}", req.scheme));
    let ctx_wrap = PageContext::Course(course.clone());
    let zone = shell.zone()?;
    let mut page_json = PolicyFlags::new(&req.ctx.app.flags)
        .settle(fenv, |fl| canvas_serializers::locked_for::in_zone(crate::time_parse::to_local(&zone), || {
            let p = Policy::new(facts, fl, now);
            build_wiki_page_json_raw(
                me.map(|u| u.0),
                shell.root.id,
                &shell.base_url,
                cdn_origin.as_deref(),
                &ctx_wrap,
                wiki,
                pg,
                lookup_slug.as_deref(),
                block_editor.as_ref(),
                &p,
                &rows,
                opts.clone(),
            )
        }))
        .await??;
    if let Some(aid) = pg.assignment_id {
        let asg_json =
            super::assignment_json::page_assignments_json_for_req(req, shell, course, &[aid])
                .await?;
        if let (Some(obj), Some(a)) = (page_json.as_object_mut(), asg_json.get(&aid)) {
            obj.insert("assignment".into(), a.clone());
        }
    }
    if course.horizon_course && flag_on(fenv, ContextRef::Account(course.account_id), "horizon_course_setting").await? {
        super::api_handlers::insert_estimated_duration(pool, &ctx_wrap, &mut page_json, pg.id).await?;
        if let Some(duration) = page_json.get_mut("estimated_duration").and_then(Value::as_object_mut) {
            crate::page::env_helpers::localize_times(duration, &["created_at", "updated_at"], &zone);
        }
    }
    Ok((page_json, effective_url))
}
