//! The part of `routes::pages::api_handlers` other areas use; the rest is in
//! rust/crates/web-modules/src/routes/pages/api_handlers.rs.

use std::collections::HashSet;
use canvas_db::pages_store as db;
use canvas_db::pages_store::{NewWikiPage, UpdateWikiPage, WikiPageRow, WikiRow};
use serde_json::{Value, json};
use super::json::opt_time;
use super::PageContext;
use crate::api::{Call, Fallback};

pub const MAX_TITLE_LEN: usize = 255;

/// WikiPage#destroy, including a page reached through Assignment#destroy.
pub async fn delete_page_rows(
    call: &Call, page: &WikiPageRow, context_type: &str, context_id: i64, permanent_links: bool, leading: &[&str],
) -> Result<WikiPageRow, Fallback> {
    let pool = call.ctx.app.db.default_pool();
    let now = call.ctx.clock.now_naive();
    let zone = crate::time_parse::request_zone(&call.ctx).await?;
    let mut tx = canvas_db::shards::begin_translated(pool, context_id).await.map_err(crate::api::raised::db_err)?;
    // `has_many :versions, dependent: :destroy` runs in `before_destroy` inside `SoftDeletable#destroy`,
    // then `save!` runs `set_revised_at` + `simply_versioned_create_version`.
    db::delete_versions_for_page(&mut tx, page.id).await?;
    let deleted = db::update_wiki_page(
        &mut tx,
        &UpdateWikiPage {
            id: page.id,
            title: page.title.as_deref().unwrap_or(""),
            url: page.url.as_deref().unwrap_or(""),
            body: page.body.as_deref(),
            workflow_state: "deleted",
            user_id: page.user_id,
            editing_roles: page.editing_roles.as_deref(),
            revised_at: Some(now),
            todo_date: page.todo_date,
            publish_at: page.publish_at,
            now,
        },
    )
    .await?;
    if !permanent_links {
        db::delete_lookups(&mut tx, deleted.id).await?;
    }
    // `simply_versioned when:` only `workflow_state` (excluded) changed
    // unless `set_revised_at` moved `revised_at`.
    if page.revised_at != Some(now) {
        let yaml = super::json::page_version_yaml(&mut tx, &deleted, false, leading, &zone).await?;
        db::insert_version(&mut tx, deleted.id, &yaml, now).await?;
    }
    db::touch_wiki_and_context(&mut tx, page.wiki_id, context_type, context_id, now).await?;
    tx.commit().await?;
    crate::master_courses::mark_downstream_if_child(
        pool,
        "WikiPage",
        deleted.id,
        page.migration_id.as_deref(),
        canvas_db::master_courses::RestrictedModel::WikiPage,
        &["workflow_state"],
        true,
        now,
    )
    .await?;

    Ok(deleted)
}

/// `WikiPage#duplicate` and its `save!`: the copy (and its assignment's), its
/// lookup, block editor and version. Callers have authorized the copy.
pub async fn duplicate_page_rows(
    call: &Call,
    ctx: &PageContext,
    wiki: &WikiRow,
    page: &WikiPageRow,
    title: Option<String>,
    now: chrono::NaiveDateTime,
) -> Result<WikiPageRow, Fallback> {
    duplicate_page_with_assignment(call, ctx, wiki, page, title, None, now).await
}

/// When Assignment#duplicate is the caller, the assignment already exists
/// when WikiPage#default_submission_values and the page version run.
pub async fn duplicate_page_with_assignment(
    call: &Call, ctx: &PageContext, wiki: &WikiRow, page: &WikiPageRow, title: Option<String>,
    saved_assignment: Option<i64>, now: chrono::NaiveDateTime,
) -> Result<WikiPageRow, Fallback> {
    let pool = call.ctx.app.db.default_pool();
    let orig_title = page.title.as_deref().unwrap_or("");
    let copy_title = match title {
        Some(title) => title,
        None => compute_copy_title(pool, wiki.id, orig_title).await?,
    };
    let base_url = crate::stringex::url_for(&copy_title);

    // `result.assignment = assignment.duplicate(duplicate_wiki_page: false, copy_title:)`,
    // before the page is written so a fallback there leaves nothing behind
    let zone = crate::time_parse::request_zone(&call.ctx).await?;
    let new_assignment = match page.assignment_id.filter(|_| saved_assignment.is_none()) {
        Some(aid) => Some(
            crate::routes::assignments::duplicate_assignment(&call, ctx.id(), ctx.root_account_id(), aid, &copy_title, now).await?,
        ),
        None => None,
    };
    let mut tx = canvas_db::shards::begin_translated(pool, ctx.id()).await.map_err(|e| Fallback::after_write(crate::api::raised::db_err(e)))?;
    let existing_urls =
        db::existing_urls_with_prefix(&mut tx, ctx.context_type(), ctx.id(), &base_url, None)
            .await?;
    let final_url = if existing_urls.iter().any(|u| u == &base_url) {
        let mut n = 2u32;
        loop {
            let cand = format!("{base_url}-{n}");
            if !existing_urls.iter().any(|u| u == &cand) {
                break cand;
            }
            n += 1;
        }
    } else {
        base_url
    };

    let mut dup = db::insert_wiki_page(
        &mut tx,
        &NewWikiPage {
            wiki_id: wiki.id,
            context_type: ctx.context_type(),
            context_id: ctx.id(),
            root_account_id: ctx.root_account_id(),
            title: &copy_title,
            url: &final_url,
            body: page.body.as_deref(),
            workflow_state: "unpublished",
            user_id: page.user_id,
            editing_roles: page.editing_roles.as_deref(),
            protected_editing: page.protected_editing.unwrap_or(false),
            todo_date: page.todo_date,
            publish_at: None,
            now,
        },
    )
    .await?;

    let lid = db::create_lookup(
        &mut tx,
        dup.id,
        ctx.context_type(),
        ctx.id(),
        ctx.root_account_id(),
        &final_url,
        now,
    )
    .await?;
    dup.current_lookup_id = Some(lid);
    if let Some(aid) = saved_assignment {
        canvas_db::assignments_submittable::link_page_assignment_in(&mut tx, dup.id, aid, now).await?;
        dup.assignment_id = Some(aid);
        dup.old_assignment_id = Some(aid);
    } else if let Some((aid, _)) = &new_assignment {
        db::set_wiki_page_assignment(&mut tx, dup.id, *aid).await?;
        dup.assignment_id = Some(*aid);
    }

    // Duplicate block_editor if present
    if let Some(be) = db::find_block_editors(pool, &[page.id]).await?.pop() {
        db::upsert_block_editor(
            &mut tx,
            dup.id,
            ctx.root_account_id(),
            be.time,
            be.editor_version.as_deref(),
            Some(&be.blocks),
            now,
        )
        .await?;
    }

    let yaml = super::json::page_version_yaml(&mut tx, &dup, true, &[], &zone).await?;
    db::insert_version(&mut tx, dup.id, &yaml, now).await?;
    if let Some((aid, Some(version))) = new_assignment {
        canvas_db::assignment_versions::insert_version(&mut tx, aid, &version, now)
            .await
            .map_err(Fallback::after_write)?;
    }
    db::touch_wiki_and_context(&mut tx, wiki.id, ctx.context_type(), ctx.id(), now).await?;
    tx.commit().await?;
    Ok(dup)
}

/// `DuplicatingObjects#get_copy_title(self, "Copy", self.title)`.
pub async fn compute_copy_title(
    pool: &canvas_db::PgPool,
    wiki_id: i64,
    entity_title: &str,
) -> Result<String, Fallback> {
    let normalize = |s: &str| s.replace(' ', "-").to_lowercase();
    let norm = normalize(entity_title);
    let is_multiple_copy = if let Some(idx) = norm.rfind("copy-") {
        norm[idx + 5..].bytes().all(|b| b.is_ascii_digit())
    } else {
        false
    };
    let (potential_title, mut num_to_try) = if norm.ends_with("copy") || is_multiple_copy {
        let digits: String = norm
            .chars()
            .rev()
            .take_while(|c| c.is_ascii_digit())
            .collect::<String>()
            .chars()
            .rev()
            .collect();
        let next = digits.parse::<u32>().map(|n| n + 1).unwrap_or(2);
        (entity_title.to_string(), next)
    } else {
        (format!("{entity_title} Copy"), 2)
    };
    let title_base = if is_multiple_copy {
        potential_title
            .trim_end_matches(|c: char| c.is_ascii_digit())
            .to_string()
    } else {
        format!("{potential_title} ")
    };
    let search_prefix = &title_base[..title_base.len().saturating_sub(1)];
    let existing: HashSet<String> = db::titles_starting_with(pool, wiki_id, search_prefix)
        .await?
        .into_iter()
        .map(|t| normalize(&t))
        .collect();
    if !existing.contains(&normalize(&potential_title)) {
        return Ok(potential_title);
    }
    loop {
        let attempt = format!("{title_base}{num_to_try}");
        if !existing.contains(&normalize(&attempt)) {
            return Ok(attempt);
        }
        num_to_try += 1;
    }
}

pub fn horizon(ctx: &PageContext) -> bool {
    ctx.course().is_some_and(|c| c.horizon_course)
}

/// `hash["estimated_duration"]` for a horizon course page, last in `wiki_page_json`.
pub async fn insert_estimated_duration(pool: &canvas_db::PgPool, ctx: &PageContext, page_json: &mut Value, page_id: i64) -> Result<(), Fallback> {
    if !horizon(ctx) {
        return Ok(());
    }
    if let (Some(obj), Some((id, secs, created, updated))) =
        (page_json.as_object_mut(), db::wiki_page_estimated_duration(pool, page_id).await?)
    {
        obj.insert(
            "estimated_duration".into(),
            json!({ "id": id, "duration": secs, "created_at": opt_time(Some(created)), "updated_at": opt_time(Some(updated)) }),
        );
    }
    Ok(())
}

/// `WikiPage#ensure_unique_title`. A duplicate title ending in -digits fails validation.
pub async fn unique_page_title(
    conn: &mut canvas_db::PgConnection,
    context_type: &str,
    context_id: i64,
    title: String,
    exclude: Option<i64>,
) -> Result<Option<String>, canvas_db::Error> {
    if !db::existing_title_match(conn, context_type, context_id, &title, exclude).await? {
        return Ok(Some(title));
    }
    if ends_with_dash_digits(&title) {
        return Ok(None);
    }
    let mut n = 2u32;
    loop {
        let suffix = format!("-{n}");
        let prefix: String = title.chars().take(MAX_TITLE_LEN.saturating_sub(suffix.len())).collect();
        let candidate = format!("{prefix}{suffix}");
        if !db::existing_title_match(conn, context_type, context_id, &candidate, exclude).await? {
            return Ok(Some(candidate));
        }
        n += 1;
    }
}

pub fn ends_with_dash_digits(s: &str) -> bool {
    let Some(pos) = s.rfind('-') else {
        return false;
    };
    let tail = &s[pos + 1..];
    !tail.is_empty() && tail.bytes().all(|b| b.is_ascii_digit())
}
