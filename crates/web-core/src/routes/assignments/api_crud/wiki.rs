//! WikiPage#save and unlink! from AbstractAssignment's callbacks.

use canvas_db::{assignments_store, assignments_submittable, pages_store as db, serializer_rows::Course};
use chrono::NaiveDateTime;

use crate::api::{Call, Fallback};
use crate::routes::{calendar::tz::CalTz, pages::json::page_version_yaml};

/// A missing title means this assignment stopped governing its page.
pub async fn save(
    call: &Call, course: &Course, assignment_id: i64, title: Option<&str>, published: bool,
    zone: &CalTz, now: NaiveDateTime,
) -> Result<(), Fallback> {
    let pool = call.ctx.app.db.default_pool();
    let id = assignments_store::assignment_wiki_page_id(pool, assignment_id).await?;
    if title.is_none() && id.is_none() {
        return Ok(());
    }
    let name = canvas_db::checkpoint_writes::course_name(pool, course.id).await?;
    let wiki = db::ensure_wiki_for_context(pool, "Course", course.id, &name, course.root_account_id, now).await?;
    let existing = match id {
        Some(id) => db::find_page_by_id(pool, wiki.id, id, false).await?,
        None => None,
    };
    let unlink = title.is_none();
    let state = if unlink { "deleted" } else if published { "active" } else { "unpublished" };
    let Some(title) = title.or_else(|| existing.as_ref()?.title.as_deref()) else {
        return Ok(());
    };
    let renamed = existing.as_ref().is_none_or(|p| p.title.as_deref() != Some(title));
    let mut tx = pool.begin().await?;
    let url = if renamed {
        let base = crate::stringex::url_for(title);
        let taken = db::existing_urls_with_prefix(&mut tx, "Course", course.id, &base, id).await?;
        let mut url = base.clone();
        let mut n = 2;
        while taken.contains(&url) {
            url = format!("{base}-{n}");
            n += 1;
        }
        url
    } else {
        existing.as_ref().and_then(|p| p.url.clone()).unwrap_or_default()
    };
    let mut page = match &existing {
        Some(p) => db::update_wiki_page(&mut tx, &db::UpdateWikiPage {
            id: p.id, title, url: &url, body: p.body.as_deref(), workflow_state: state,
            user_id: p.user_id, editing_roles: p.editing_roles.as_deref(),
            revised_at: Some(now), todo_date: p.todo_date, publish_at: p.publish_at, now,
        }).await?,
        None => db::insert_wiki_page(&mut tx, &db::NewWikiPage {
            wiki_id: wiki.id, context_type: "Course", context_id: course.id,
            root_account_id: course.root_account_id, title, url: &url, body: None,
            workflow_state: state, user_id: call.ctx.login.as_ref().map(|l| l.user.id),
            editing_roles: None, protected_editing: false, todo_date: None, publish_at: None, now,
        }).await?,
    };
    page.assignment_id = (!unlink).then_some(assignment_id);
    page.old_assignment_id = page.assignment_id.or(page.old_assignment_id);
    if let Some(id) = page.assignment_id {
        assignments_submittable::link_page_assignment_in(&mut tx, page.id, id, now).await?;
    } else {
        assignments_submittable::unlink_page_assignment(&mut tx, page.id).await?;
    }
    if renamed {
        page.current_lookup_id = Some(db::create_lookup(
            &mut tx, page.id, "Course", course.id, course.root_account_id, &url, now,
        ).await?);
    }
    if unlink {
        db::delete_versions_for_page(&mut tx, page.id).await?;
        assignments_submittable::remove_module_links(&mut tx, "WikiPage", page.id, now).await?;
    }
    if renamed || unlink || existing.as_ref().is_some_and(|p| p.workflow_state != state) {
        let leading: &[&str] = if existing.is_none() {
            &[]
        } else if unlink {
            &["assignment_id", "publish_at", "context_type", "title", "body", "revised_at"]
        } else {
            &["assignment_id", "title", "updated_at", "url", "publish_at", "context_type", "old_assignment_id", "body", "revised_at"]
        };
        // save_submittable assigns updated_at before save. Psych emits
        // distinct Time objects even on the first version.
        let yaml = page_version_yaml(&mut tx, &page, false, leading, zone)
            .await.map_err(Fallback::after_write)?;
        db::insert_version(&mut tx, page.id, &yaml, now).await?;
    }
    db::touch_wiki_and_context(&mut tx, wiki.id, "Course", course.id, now).await?;
    tx.commit().await?;
    Ok(())
}
