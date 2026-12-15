//! AbstractAssignment#save_submittable on a Mastery Paths page.
use super::{Advantage, ServiceCall, store};
use crate::api::Fallback;
use crate::routes::{calendar::tz::CalTz, modules, pages};
use canvas_db::pages_store::{self as pages_db, WikiPageRow};
use canvas_policy::{enrollment_facts::GroupScope, ids::AccountId};

pub(super) async fn plan(call: &ServiceCall, adv: &Advantage, id: i64) -> Result<Option<WikiPageRow>, Fallback> {
    let Some(page_id) = store::assignment_wiki_page_id(&call.pool, id).await? else { return Ok(None) };
    let course = canvas_db::modules_rows::find_course(&call.pool, adv.course.id).await?.ok_or(Fallback::NOT_FOUND)?;
    let Some(wiki_id) = course.wiki_id else { return Ok(None) };
    let mut scope = GroupScope::default();
    scope.accounts.push(AccountId(course.account_id));
    let root = call.domain_root_account_id.unwrap_or(course.root_account_id);
    let mut perm = modules::ModPerm::load_env(&call.app, &call.clock, root, scope, None, &[], &[]).await?;
    if !modules::course_conditional_release_enabled(&mut perm, &course).await? {
        return Ok(None);
    }
    Ok(pages_db::find_page_by_id(&call.pool, wiki_id, page_id, false).await?)
}

pub(super) async fn save(call: &ServiceCall, page: &WikiPageRow, title: &str, published: bool, zone: &CalTz) -> Result<(), Fallback> {
    let mut tx = call.pool.begin().await?;
    let now = call.now_naive();
    let renamed = page.title.as_deref() != Some(title);
    let state = if published { "active" } else { "unpublished" };
    let url = if renamed {
        modules::wiki_slug(&mut tx, page.context_id, page.id, crate::stringex::url_for(title)).await?
    } else {
        page.url.clone().unwrap_or_default()
    };
    let mut saved = pages_db::update_wiki_page(&mut tx, &pages_db::UpdateWikiPage {
        id: page.id, title, url: &url, body: page.body.as_deref(), workflow_state: state, user_id: page.user_id,
        editing_roles: page.editing_roles.as_deref(), revised_at: if renamed { Some(now) } else { page.revised_at },
        todo_date: page.todo_date, publish_at: page.publish_at, now,
    }).await?;
    if renamed {
        saved.current_lookup_id = Some(pages_db::create_lookup(
            &mut tx, page.id, "Course", page.context_id, page.root_account_id.ok_or(Fallback::AFTER_WRITE)?, &url, now,
        ).await?);
    }
    if renamed || page.workflow_state != state {
        let leading = ["assignment_id", "title", "updated_at", "url", "publish_at", "context_type", "old_assignment_id", "body", "revised_at"];
        let yaml = pages::json::page_version_yaml(&mut tx, &saved, false, &leading, zone).await.map_err(Fallback::after_write)?;
        pages_db::insert_version(&mut tx, page.id, &yaml, now).await?;
    }
    pages_db::touch_wiki_and_context(&mut tx, page.wiki_id, "Course", page.context_id, now).await?;
    tx.commit().await?;
    if renamed {
        canvas_db::modules_rows::sync_content_tags_title(&call.pool, "WikiPage", page.id, title, now).await?;
    }
    Ok(())
}
