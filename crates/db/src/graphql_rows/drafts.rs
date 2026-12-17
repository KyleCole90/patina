//! SubmissionDraft rows are keyed by submission and attempt. Rails can keep
//! an empty draft when validation of the requested submission type fails.
use crate::shards::{WriteScope, relative_to};
use canvas_core::id::GlobalId;
use sqlx::PgPool;

pub async fn draft_files(
    pool: &PgPool,
    ids: &[i64],
    user: i64,
) -> Result<(Vec<i64>, Vec<(i64, Option<String>, Option<String>)>), sqlx::Error> {
    // CreateSubmissionDraft#get_attachment_ids accepts both the replacement
    // and the original ID. The membership test is followed by per-file policy.
    let pairs: Vec<(i64,Option<i64>)> = sqlx::query_as(
        "SELECT a.id, old.id FROM attachments a
         LEFT JOIN attachments old ON old.replacement_attachment_id=a.id
         WHERE (a.id=ANY($1) OR old.id=ANY($1)) AND a.file_state='available'
           AND ((a.context_type='User' AND a.context_id=$2)
             OR (a.context_type='Group' AND EXISTS (
                  SELECT 1 FROM group_memberships gm JOIN groups g ON g.id=gm.group_id
                  WHERE gm.user_id=$2 AND gm.workflow_state='accepted' AND g.workflow_state<>'deleted')))",
    ).bind(ids).bind(user).fetch_all(pool).await?;
    let valid: Vec<_> = pairs
        .into_iter()
        .flat_map(|(id, old)| std::iter::once(id).chain(old))
        .collect();
    let invalid: Vec<i64> = sqlx::query_scalar(
        "SELECT id FROM attachments WHERE id=ANY($1) AND NOT (id=ANY($2)) ORDER BY id",
    )
    .bind(ids)
    .bind(&valid)
    .fetch_all(pool)
    .await?;
    let active = sqlx::query_as("SELECT id, filename, content_type FROM attachments WHERE id=ANY($1) AND file_state='available' ORDER BY id")
        .bind(&valid).fetch_all(pool).await?;
    Ok((invalid, active))
}

pub async fn has_annotation(pool: &PgPool, submission: i64) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM canvadocs_annotation_contexts c
          JOIN submissions s ON s.id=c.submission_id JOIN assignments a ON a.id=s.assignment_id
          WHERE s.id=$1 AND c.submission_attempt IS NULL AND c.attachment_id=a.annotatable_attachment_id)"
    ).bind(submission).fetch_one(pool).await
}

pub enum Edit {
    Media(Option<String>),
    Body(Option<String>),
    Url(Option<String>),
    Files(Vec<i64>),
    Tool(i64, String, Option<String>),
    Annotation,
}

impl Edit {
    fn active_type(&self) -> &'static str {
        match self {
            Self::Media(_) => "media_recording",
            Self::Body(_) => "online_text_entry",
            Self::Url(_) => "online_url",
            Self::Files(_) => "online_upload",
            Self::Tool(..) => "basic_lti_launch",
            Self::Annotation => "student_annotation",
        }
    }
}

/// The join row lives on the draft's shard. Switchman also keeps a
/// shadow on the attachment shard for queries in the opposite direction.
async fn mirror(
    pool: &PgPool,
    parent: &WriteScope,
    links: Vec<(i64, i64, i64)>,
    insert: bool,
) -> Result<(), sqlx::Error> {
    for (link, draft, file) in links {
        let target = GlobalId(file).shard();
        if target == 0 || target == parent.active_shard() {
            continue;
        }
        let source = if parent.active_shard() == 0 {
            crate::shards::default_shard_id(pool).await?
        } else {
            parent.active_shard()
        };
        if source == target {
            continue;
        }
        let mut shadow = WriteScope::for_shard(pool, target).await?;
        let key = relative_to(link, source, target)?;
        if insert {
            sqlx::query("INSERT INTO submission_draft_attachments(id,submission_draft_id,attachment_id) VALUES ($1,$2,$3)")
                .bind(key).bind(relative_to(draft,source,target)?).bind(GlobalId(file).local())
                .execute(&mut *shadow.tx).await?;
        } else {
            sqlx::query("DELETE FROM submission_draft_attachments WHERE id=$1")
                .bind(key)
                .execute(&mut *shadow.tx)
                .await?;
        }
        shadow.tx.commit().await?;
    }
    Ok(())
}

pub(super) async fn remove_files(
    pool: &PgPool,
    scope: &mut WriteScope,
    drafts: &[i64],
    keep: &[i64],
) -> Result<(), sqlx::Error> {
    let links = sqlx::query_as(
        "DELETE FROM submission_draft_attachments WHERE submission_draft_id=ANY($1)
         AND NOT (attachment_id=ANY($2)) RETURNING id,submission_draft_id,attachment_id",
    )
    .bind(drafts)
    .bind(keep)
    .fetch_all(&mut *scope.tx)
    .await?;
    mirror(pool, scope, links, false).await
}

pub async fn save(
    pool: &PgPool,
    submission: i64,
    attempt: i32,
    edit: Option<Edit>,
) -> Result<i64, sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, submission).await?;
    let sid = scope.stored(submission)?;
    // Old data can have duplicates. Serialize first_or_create on the parent,
    // and keep the first row on the mutation's validation retry.
    sqlx::query("SELECT id FROM submissions WHERE id=$1 FOR UPDATE")
        .bind(sid)
        .fetch_one(&mut *scope.tx)
        .await?;
    let rows: Vec<i64> = sqlx::query_scalar(
        "SELECT id FROM submission_drafts WHERE submission_id=$1 AND submission_attempt=$2 ORDER BY id FOR UPDATE",
    )
        .bind(sid).bind(attempt).fetch_all(&mut *scope.tx).await?;
    let id = if let Some((&first, duplicates)) = rows.split_first() {
        if !duplicates.is_empty() && edit.is_some() {
            remove_files(pool, &mut scope, duplicates, &[]).await?;
            sqlx::query("DELETE FROM submission_drafts WHERE id=ANY($1)")
                .bind(duplicates)
                .execute(&mut *scope.tx)
                .await?;
        }
        first
    } else {
        sqlx::query_scalar("INSERT INTO submission_drafts(submission_id,submission_attempt) VALUES ($1,$2) RETURNING id")
            .bind(sid).bind(attempt).fetch_one(&mut *scope.tx).await?
    };
    if let Some(edit) = edit {
        let kind = edit.active_type();
        let mut text = None;
        let mut tool = None;
        let mut uuid = None;
        match edit {
            Edit::Files(ids) => {
                let ids = scope.stored_slice(&ids)?;
                remove_files(pool, &mut scope, &[id], &ids).await?;
                let links=sqlx::query_as("INSERT INTO submission_draft_attachments(submission_draft_id,attachment_id)
                     SELECT $1,file_id FROM unnest($2::bigint[]) file_id
                     WHERE NOT EXISTS (SELECT 1 FROM submission_draft_attachments WHERE submission_draft_id=$1 AND attachment_id=file_id)
                     RETURNING id,submission_draft_id,attachment_id")
                    .bind(id).bind(&ids).fetch_all(&mut *scope.tx).await?;
                mirror(pool, &scope, links, true).await?;
            }
            Edit::Tool(tool_id, url, lookup) => {
                text = Some(url);
                tool = Some(scope.stored(tool_id)?);
                uuid = lookup;
            }
            Edit::Body(value) | Edit::Media(value) | Edit::Url(value) => text = value,
            Edit::Annotation => {}
        }
        sqlx::query("UPDATE submission_drafts SET active_submission_type=$2,
            body=CASE WHEN $2='online_text_entry' THEN $3 ELSE body END,
            media_object_id=CASE WHEN $2='media_recording' THEN $3 ELSE media_object_id END,
            url=CASE WHEN $2='online_url' THEN $3 ELSE url END,
            context_external_tool_id=CASE WHEN $2='basic_lti_launch' THEN $4 ELSE context_external_tool_id END,
            lti_launch_url=CASE WHEN $2='basic_lti_launch' THEN $3 ELSE lti_launch_url END,
            resource_link_lookup_uuid=CASE WHEN $2='basic_lti_launch' THEN $5::text::uuid ELSE resource_link_lookup_uuid END
            WHERE id=$1")
            .bind(id).bind(kind).bind(text).bind(tool).bind(uuid).execute(&mut *scope.tx).await?;
    }
    let result = scope.returned(id)?;
    scope.tx.commit().await?;
    Ok(result)
}
