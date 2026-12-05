//! Whether a module item's content can be locked for anyone, for
//! `ContextModulesController#reevaluate_modules_if_locked`.

use sqlx::PgPool;

/// `false` when `content.locked_for?(user)` is `false` for every user, read
/// from the row alone: no dates (on the content, its assignment or an
/// override), `could_be_locked` unset, nothing locked by hand, and no
/// submission-type object or root topic whose own lock applies. `None` for a
/// content type this doesn't model.
pub async fn content_could_be_locked(
    pool: &PgPool,
    content_type: &str,
    content_id: i64,
) -> Result<Option<bool>, sqlx::Error> {
    let sql = match content_type {
        "Assignment" => {
            "SELECT a.could_be_locked IS TRUE OR a.unlock_at IS NOT NULL OR a.lock_at IS NOT NULL
                OR a.submission_types ~ '(online_quiz|discussion_topic|wiki_page|external_tool)'
                OR EXISTS (SELECT 1 FROM assignment_overrides o WHERE o.assignment_id = a.id AND o.workflow_state = 'active')
             FROM assignments a WHERE a.id = $1"
        }
        "WikiPage" => {
            "SELECT w.could_be_locked IS TRUE OR w.unlock_at IS NOT NULL OR w.lock_at IS NOT NULL
                OR w.assignment_id IS NOT NULL
                OR EXISTS (SELECT 1 FROM assignment_overrides o WHERE o.wiki_page_id = w.id AND o.workflow_state = 'active')
             FROM wiki_pages w WHERE w.id = $1"
        }
        "DiscussionTopic" => {
            "SELECT t.could_be_locked IS TRUE OR t.unlock_at IS NOT NULL OR t.lock_at IS NOT NULL
                OR t.delayed_post_at IS NOT NULL OR t.assignment_id IS NOT NULL OR t.root_topic_id IS NOT NULL
                OR t.locked IS TRUE OR t.workflow_state = 'locked'
                OR EXISTS (SELECT 1 FROM assignment_overrides o WHERE o.discussion_topic_id = t.id AND o.workflow_state = 'active')
             FROM discussion_topics t WHERE t.id = $1"
        }
        "Attachment" => {
            "WITH RECURSIVE chain AS (
                SELECT f.id, f.parent_folder_id, f.locked, f.lock_at, f.unlock_at FROM folders f
                  WHERE f.id = (SELECT folder_id FROM attachments WHERE id = $1)
                UNION ALL
                SELECT f.id, f.parent_folder_id, f.locked, f.lock_at, f.unlock_at FROM folders f
                  JOIN chain c ON f.id = c.parent_folder_id
             )
             SELECT a.could_be_locked IS TRUE OR a.unlock_at IS NOT NULL OR a.lock_at IS NOT NULL OR a.locked IS TRUE
                OR EXISTS (SELECT 1 FROM chain WHERE locked IS TRUE OR lock_at IS NOT NULL OR unlock_at IS NOT NULL)
             FROM attachments a WHERE a.id = $1"
        }
        _ => return Ok(None),
    };
    let row: Option<(Option<bool>,)> = sqlx::query_as(sql).bind(content_id).fetch_optional(pool).await?;
    Ok(Some(row.and_then(|r| r.0).unwrap_or(true)))
}
