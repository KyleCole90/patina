//! Extra database queries for `RubricAssessmentsController` (`update`, `destroy`,
//! `remind`, `export`, and Account/User/Assignment context lookups).

use chrono::NaiveDateTime;
use sqlx::{FromRow, PgPool};

use crate::speedgrader_rows::{SgRubricAssessment, SgRubricAssociation};

#[derive(Clone, Debug, FromRow)]
pub struct AccountBasic {
    pub id: i64,
    pub root_account_id: Option<i64>,
    pub workflow_state: String,
}

#[derive(Clone, Debug, FromRow)]
pub struct AssessmentRequestFull {
    pub id: i64,
    pub rubric_assessment_id: Option<i64>,
    pub user_id: i64,
    pub asset_id: i64,
    pub asset_type: String,
    pub assessor_asset_id: i64,
    pub assessor_asset_type: String,
    pub workflow_state: String,
    pub created_at: NaiveDateTime,
    pub updated_at: NaiveDateTime,
    pub uuid: Option<String>,
    pub rubric_association_id: Option<i64>,
    pub assessor_id: i64,
    pub peer_review_sub_assignment_id: Option<i64>,
}

#[derive(Clone, Debug, FromRow)]
pub struct RubricAssessmentFull {
    pub id: i64,
    pub user_id: Option<i64>,
    pub rubric_id: i64,
    pub rubric_association_id: Option<i64>,
    pub score: Option<f64>,
    pub data: Option<String>,
    pub created_at: Option<NaiveDateTime>,
    pub updated_at: Option<NaiveDateTime>,
    pub artifact_id: i64,
    pub artifact_type: String,
    pub assessment_type: String,
    pub assessor_id: Option<i64>,
    pub artifact_attempt: Option<i32>,
    pub hide_points: bool,
    pub root_account_id: Option<i64>,
    pub rubric_assessment_imports_id: Option<i64>,
}

#[derive(Clone, Debug, FromRow)]
pub struct ExportUserRow {
    pub id: i64,
    pub sortable_name: Option<String>,
}

#[derive(Clone, Debug, FromRow)]
pub struct ExportAssessmentRow {
    pub user_id: Option<i64>,
    pub data: Option<String>,
}

pub async fn account_by_id(pool: &PgPool, id: i64) -> Result<Option<AccountBasic>, sqlx::Error> {
    sqlx::query_as::<_, AccountBasic>(
        "SELECT id, root_account_id, workflow_state
         FROM accounts
         WHERE id = $1 AND workflow_state <> 'deleted'",
    )
    .bind(id)
    .fetch_optional(pool)
    .await
}

pub async fn user_exists(pool: &PgPool, id: i64) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar::<_, bool>("SELECT EXISTS(SELECT 1 FROM users WHERE id = $1)")
        .bind(id)
        .fetch_one(pool)
        .await
}

pub async fn find_rubric_association_in_context(
    pool: &PgPool,
    context_type: &str,
    context_id: i64,
    assoc_id: i64,
    active_only: bool,
) -> Result<Option<SgRubricAssociation>, sqlx::Error> {
    let sql = if active_only {
        "SELECT id, rubric_id, association_id, association_type, use_for_grading, created_at,
                updated_at, title, summary_data, purpose, url, context_id, context_type,
                hide_score_total, bookmarked, context_code, hide_points, hide_outcome_results,
                root_account_id, workflow_state
         FROM rubric_associations
         WHERE context_type = $1 AND context_id = $2 AND id = $3 AND workflow_state = 'active'"
    } else {
        "SELECT id, rubric_id, association_id, association_type, use_for_grading, created_at,
                updated_at, title, summary_data, purpose, url, context_id, context_type,
                hide_score_total, bookmarked, context_code, hide_points, hide_outcome_results,
                root_account_id, workflow_state
         FROM rubric_associations
         WHERE context_type = $1 AND context_id = $2 AND id = $3"
    };
    sqlx::query_as::<_, SgRubricAssociation>(sql)
        .bind(context_type)
        .bind(context_id)
        .bind(assoc_id)
        .fetch_optional(pool)
        .await
}

pub async fn find_rubric_association_by_id(
    pool: &PgPool,
    assoc_id: i64,
) -> Result<Option<SgRubricAssociation>, sqlx::Error> {
    sqlx::query_as::<_, SgRubricAssociation>(
        "SELECT id, rubric_id, association_id, association_type, use_for_grading, created_at,
                updated_at, title, summary_data, purpose, url, context_id, context_type,
                hide_score_total, bookmarked, context_code, hide_points, hide_outcome_results,
                root_account_id, workflow_state
         FROM rubric_associations
         WHERE id = $1",
    )
    .bind(assoc_id)
    .fetch_optional(pool)
    .await
}

pub async fn find_rubric_assessment_in_association(
    pool: &PgPool,
    assoc_id: i64,
    assessment_id: i64,
) -> Result<Option<SgRubricAssessment>, sqlx::Error> {
    sqlx::query_as::<_, SgRubricAssessment>(
        "SELECT id, user_id, rubric_id, rubric_association_id, score, data, created_at,
                updated_at, artifact_id, artifact_type, assessment_type, assessor_id,
                artifact_attempt, hide_points, root_account_id
         FROM rubric_assessments
         WHERE rubric_association_id = $1 AND id = $2
         ORDER BY id ASC
         LIMIT 1",
    )
    .bind(assoc_id)
    .bind(assessment_id)
    .fetch_optional(pool)
    .await
}

pub async fn find_rubric_assessment_in_rubric(
    pool: &PgPool,
    rubric_id: i64,
    assessment_id: i64,
) -> Result<Option<RubricAssessmentFull>, sqlx::Error> {
    sqlx::query_as::<_, RubricAssessmentFull>(
        "SELECT id, user_id, rubric_id, rubric_association_id, score, data, created_at,
                updated_at, artifact_id, artifact_type, assessment_type, assessor_id,
                artifact_attempt, hide_points, root_account_id, rubric_assessment_imports_id
         FROM rubric_assessments
         WHERE rubric_id = $1 AND id = $2
         LIMIT 1",
    )
    .bind(rubric_id)
    .bind(assessment_id)
    .fetch_optional(pool)
    .await
}

#[derive(Clone, Debug, FromRow)]
pub struct LinkedAssessmentRequestRow {
    pub id: i64,
    pub workflow_state: String,
    pub peer_review_sub_assignment_id: Option<i64>,
    pub assessor_id: i64,
}

pub async fn linked_assessment_requests_for_destroy(
    pool: &PgPool,
    rubric_assessment_id: i64,
) -> Result<Vec<LinkedAssessmentRequestRow>, sqlx::Error> {
    sqlx::query_as::<_, LinkedAssessmentRequestRow>(
        "SELECT id, workflow_state, peer_review_sub_assignment_id, assessor_id
         FROM assessment_requests
         WHERE rubric_assessment_id = $1
         ORDER BY id ASC",
    )
    .bind(rubric_assessment_id)
    .fetch_all(pool)
    .await
}

pub async fn active_outcome_result_ids_for_assessment(
    pool: &PgPool,
    rubric_assessment_id: i64,
) -> Result<Vec<i64>, sqlx::Error> {
    sqlx::query_scalar::<_, i64>(
        "SELECT id
         FROM learning_outcome_results
         WHERE artifact_type = 'RubricAssessment' AND artifact_id = $1
           AND workflow_state <> 'deleted'
         ORDER BY id ASC",
    )
    .bind(rubric_assessment_id)
    .fetch_all(pool)
    .await
}

/// Hard-delete a `RubricAssessment` and its `dependent: :destroy` children
/// (`assessment_requests`, `learning_outcome_results` soft-delete + version,
/// `versions`) and touch its `artifact`.
pub async fn destroy_rubric_assessment(
    pool: &PgPool,
    ra: &RubricAssessmentFull,
    ar_ids: &[i64],
    lor_ids: &[i64],
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    use crate::assignment_versions as av;
    let mut scope = crate::shards::WriteScope::for_parent(pool, ra.id).await?;

    if !ar_ids.is_empty() {
        sqlx::query(
            "DELETE FROM ignores
             WHERE asset_type = 'AssessmentRequest' AND asset_id = ANY($1)",
        )
        .bind(scope.stored_slice(ar_ids)?)
        .execute(&mut *scope.tx)
        .await?;
        let si_ids: Vec<i64> = sqlx::query_scalar(
            "SELECT id FROM stream_items
             WHERE asset_type = 'AssessmentRequest' AND asset_id = ANY($1)",
        )
        .bind(scope.stored_slice(ar_ids)?)
        .fetch_all(&mut *scope.tx)
        .await?;
        if !si_ids.is_empty() {
            sqlx::query(
                "DELETE FROM stream_item_instances WHERE stream_item_id = ANY($1)",
            )
            .bind(&si_ids)
            .execute(&mut *scope.tx)
            .await?;
            sqlx::query("DELETE FROM stream_items WHERE id = ANY($1)")
                .bind(&si_ids)
                .execute(&mut *scope.tx)
                .await?;
        }
        sqlx::query("DELETE FROM assessment_requests WHERE id = ANY($1)")
            .bind(scope.stored_slice(ar_ids)?)
            .execute(&mut *scope.tx)
            .await?;
    }

    for &lor_id in lor_ids {
        let local_lor = scope.stored(lor_id)?;
        sqlx::query(
            "DELETE FROM learning_outcome_question_results
             WHERE learning_outcome_result_id = $1",
        )
        .bind(local_lor)
        .execute(&mut *scope.tx)
        .await?;
        // `SoftDeletable#destroy` runs `before_destroy` (including `simply_versioned`'s
        // `has_many :versions, dependent: :destroy`) before `save!`, which then writes
        // a fresh version #1 capturing `workflow_state = 'deleted'`.
        sqlx::query(
            "DELETE FROM versions
             WHERE versionable_type = 'LearningOutcomeResult' AND versionable_id = $1",
        )
        .bind(local_lor)
        .execute(&mut *scope.tx)
        .await?;
        sqlx::query(
            "UPDATE learning_outcome_results
             SET workflow_state = 'deleted', updated_at = $2
             WHERE id = $1",
        )
        .bind(local_lor)
        .bind(now)
        .execute(&mut *scope.tx)
        .await?;
        let attrs = av::load_row_attrs(&mut scope.tx, "learning_outcome_results", local_lor)
            .await
            .map_err(|e| match e {
                av::VersionError::Db(db) => db,
                av::VersionError::Unsupported(s) => sqlx::Error::Protocol(s.into()),
            })?;
        let yaml = attrs.version_yaml(&["workflow_state", "updated_at"]);
        av::insert_typed_version(&mut scope.tx, "LearningOutcomeResult", local_lor, &yaml, i32::MAX, now)
            .await?;
    }

    sqlx::query(
        "DELETE FROM versions
         WHERE versionable_type = 'RubricAssessment' AND versionable_id = $1",
    )
    .bind(scope.stored(ra.id)?)
    .execute(&mut *scope.tx)
    .await?;

    sqlx::query("DELETE FROM rubric_assessments WHERE id = $1")
        .bind(scope.stored(ra.id)?)
        .execute(&mut *scope.tx)
        .await?;

    match ra.artifact_type.as_str() {
        "Submission" => {
            sqlx::query("UPDATE submissions SET updated_at = $2 WHERE id = $1")
                .bind(scope.stored(ra.artifact_id)?)
                .bind(now)
                .execute(&mut *scope.tx)
                .await?;
        }
        "Assignment" => {
            sqlx::query("UPDATE assignments SET updated_at = $2 WHERE id = $1")
                .bind(scope.stored(ra.artifact_id)?)
                .bind(now)
                .execute(&mut *scope.tx)
                .await?;
        }
        "ModeratedGrading::ProvisionalGrade" => {
            sqlx::query(
                "UPDATE moderated_grading_provisional_grades SET updated_at = $2 WHERE id = $1",
            )
            .bind(scope.stored(ra.artifact_id)?)
            .bind(now)
            .execute(&mut *scope.tx)
            .await?;
        }
        _ => {}
    }

    scope.tx.commit().await?;
    Ok(())
}

pub async fn find_assessment_request_in_association(
    pool: &PgPool,
    assoc_id: i64,
    req_id: i64,
) -> Result<Option<AssessmentRequestFull>, sqlx::Error> {
    sqlx::query_as::<_, AssessmentRequestFull>(
        "SELECT id, rubric_assessment_id, user_id, asset_id, asset_type, assessor_asset_id,
                assessor_asset_type, workflow_state, created_at, updated_at, uuid,
                rubric_association_id, assessor_id, peer_review_sub_assignment_id
         FROM assessment_requests
         WHERE rubric_association_id = $1 AND id = $2
         LIMIT 1",
    )
    .bind(assoc_id)
    .bind(req_id)
    .fetch_optional(pool)
    .await
}

pub async fn update_assessment_request_reminder(
    pool: &PgPool,
    req_id: i64,
    uuid_val: &str,
    now: NaiveDateTime,
) -> Result<AssessmentRequestFull, sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, req_id).await?;
    let mut __res = {
    sqlx::query_as::<_, AssessmentRequestFull>(
        "UPDATE assessment_requests
         SET updated_at = $2, uuid = COALESCE(uuid, $3)
         WHERE id = $1
         RETURNING id, rubric_assessment_id, user_id, asset_id, asset_type, assessor_asset_id,
                   assessor_asset_type, workflow_state, created_at, updated_at, uuid,
                   rubric_association_id, assessor_id, peer_review_sub_assignment_id",
    )
    .bind(scope.stored(req_id)?)
    .bind(now)
    .bind(uuid_val)
    .fetch_one(&mut *scope.tx)
    .await

    }?;
    __res.id = scope.returned(__res.id)?;
    __res.rubric_assessment_id = scope.returned_opt(__res.rubric_assessment_id)?;
    __res.user_id = scope.returned(__res.user_id)?;
    __res.asset_id = scope.returned(__res.asset_id)?;
    __res.assessor_asset_id = scope.returned(__res.assessor_asset_id)?;
    __res.rubric_association_id = scope.returned_opt(__res.rubric_association_id)?;
    __res.assessor_id = scope.returned(__res.assessor_id)?;
    __res.peer_review_sub_assignment_id = scope.returned_opt(__res.peer_review_sub_assignment_id)?;
    scope.tx.commit().await?;
    Ok(__res)
}

pub async fn delete_completed_ar_ignores(
    pool: &PgPool,
    req_id: i64,
    assessor_id: i64,
) -> Result<(), sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, req_id).await?;
    let __res = {
    sqlx::query(
        "DELETE FROM ignores
         WHERE asset_type = 'AssessmentRequest' AND asset_id = $1 AND user_id = $2",
    )
    .bind(scope.stored(req_id)?)
    .bind(scope.stored(assessor_id)?)
    .execute(&mut *scope.tx)
    .await
    .map(drop)

    }?;
    scope.tx.commit().await?;
    Ok(__res)
}

/// `StreamItem.generate_all(ar, [assessor_id])` on update: updates the existing
/// `stream_items` row for this `AssessmentRequest` if present, otherwise inserts it.
pub async fn upsert_assessment_request_stream_item(
    pool: &PgPool,
    request_id: i64,
    course_id: Option<i64>,
    assessor_id: i64,
    data_yaml: &str,
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, course_id.unwrap_or(request_id)).await?;
    let existing: Option<i64> = sqlx::query_scalar(
        "SELECT id FROM stream_items
         WHERE asset_type = 'AssessmentRequest' AND asset_id = $1
         ORDER BY id ASC LIMIT 1",
    )
    .bind(scope.stored(request_id)?)
    .fetch_optional(&mut *scope.tx)
    .await?;
    let ctx_type = course_id.map(|_| "Course");
    let item_id = if let Some(id) = existing {
        sqlx::query(
            "UPDATE stream_items
             SET data = $2, updated_at = $3, context_type = $4, context_id = $5
             WHERE id = $1",
        )
        .bind(id)
        .bind(data_yaml)
        .bind(now)
        .bind(ctx_type)
        .bind(scope.stored_opt(course_id)?)
        .execute(&mut *scope.tx)
        .await?;
        id
    } else {
        sqlx::query_scalar(
            "INSERT INTO stream_items (data, created_at, updated_at, context_type, context_id, asset_type, asset_id)
             VALUES ($1, $2, $2, $3, $4, 'AssessmentRequest', $5) RETURNING id",
        )
        .bind(data_yaml)
        .bind(now)
        .bind(ctx_type)
        .bind(scope.stored_opt(course_id)?)
        .bind(scope.stored(request_id)?)
        .fetch_one(&mut *scope.tx)
        .await?
    };
    let item_id = scope.returned(item_id)?;
    scope.tx.commit().await?;
    // StreamItem.generate replaces the recipient's instance on every send,
    // on the recipient's shard, then touches the recipient.
    let mut user_scope = crate::shards::WriteScope::for_parent(pool, assessor_id).await?;
    let local_item = user_scope.stored(item_id)?;
    let local_user = user_scope.stored(assessor_id)?;
    sqlx::query("DELETE FROM stream_item_instances WHERE stream_item_id = $1 AND user_id = $2")
        .bind(local_item)
        .bind(local_user)
        .execute(&mut *user_scope.tx)
        .await?;
    sqlx::query(
        "INSERT INTO stream_item_instances (stream_item_id, user_id, hidden, workflow_state, context_type, context_id)
         VALUES ($1, $2, FALSE, NULL, $3, $4)",
    )
    .bind(local_item)
    .bind(local_user)
    .bind(ctx_type)
    .bind(user_scope.stored_opt(course_id)?)
    .execute(&mut *user_scope.tx)
    .await?;
    sqlx::query("UPDATE users SET updated_at = $2 WHERE id = $1")
        .bind(local_user)
        .bind(now)
        .execute(&mut *user_scope.tx)
        .await?;
    user_scope.tx.commit().await
}

#[derive(Clone, Debug, FromRow)]
pub struct RemindSubmissionInfo {
    pub submission_id: i64,
    pub user_id: i64,
    pub anonymous_id: Option<String>,
    pub assignment_id: i64,
    pub assignment_title: Option<String>,
    pub assignment_workflow_state: String,
    pub anonymous_peer_reviews: Option<bool>,
    pub course_id: i64,
    pub course_name: Option<String>,
    pub course_short_name: Option<String>,
    pub course_workflow_state: String,
    pub course_root_account_id: i64,
}

/// What `Submission#assign_assessor` read or assigned on a request it found
/// before `send_reminder!` saves it.
pub const ASSIGN_EXISTING_LEAD: [&str; 4] = ["asset_id", "user_id", "updated_at", "workflow_state"];

/// `AssessmentRequest`'s `on_create_send_to_streams` / `on_update_send_to_streams
/// { assessor }`, inline outside production. `Submission#assign_assessor`
/// creates the request and saves it again on the reviewer's association, so
/// a new request sends to the stream twice.
pub async fn send_assessment_request_to_stream(
    pool: &PgPool,
    ar: &crate::submissions_rows::AssessmentRequestRow,
    info: &RemindSubmissionInfo,
    created: bool,
    leading: &[&str],
    zone: &str,
    to_local: impl Fn(NaiveDateTime) -> NaiveDateTime,
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    use crate::assignment_versions as av;
    use canvas_core::yaml::Value as Y;
    let ystr = |s: Option<&str>| s.map_or(Y::Nil, |s| Y::Str(s.to_string()));
    let users = crate::speedgrader_rows::users_by_ids(pool, &[ar.user_id]).await?;
    let user = users.first();
    let mut attrs: Vec<(String, Y)> = vec![
        ("id".into(), Y::Int(ar.id)),
        ("rubric_assessment_id".into(), ar.rubric_assessment_id.map_or(Y::Nil, Y::Int)),
        ("user_id".into(), Y::Int(ar.user_id)),
        ("asset_id".into(), Y::Int(ar.asset_id)),
        ("asset_type".into(), Y::Str(ar.asset_type.clone())),
        ("assessor_asset_id".into(), Y::Int(ar.assessor_asset_id)),
        ("assessor_asset_type".into(), Y::Str(ar.assessor_asset_type.clone())),
        ("workflow_state".into(), Y::Str(ar.workflow_state.clone())),
        ("created_at".into(), ar.created_at.map_or(Y::Nil, av::yaml_time)),
        ("updated_at".into(), ar.updated_at.map_or(Y::Nil, av::yaml_time)),
        ("uuid".into(), ystr(ar.uuid.as_deref())),
        ("rubric_association_id".into(), ar.rubric_association_id.map_or(Y::Nil, Y::Int)),
        ("assessor_id".into(), Y::Int(ar.assessor_id)),
        ("peer_review_sub_assignment_id".into(), ar.peer_review_sub_assignment_id.map_or(Y::Nil, Y::Int)),
        ("context_short_name".into(), ystr(info.course_short_name.as_deref())),
        ("type".into(), Y::Str("AssessmentRequest".into())),
        ("user_short_name".into(), ystr(user.and_then(|u| u.short_name.as_deref().or(u.name.as_deref())))),
    ];
    // ActiveRecord dumps the attributes a caller already read or assigned first
    for (i, name) in leading.iter().enumerate() {
        if let Some(j) = attrs.iter().position(|(k, _)| k == name) {
            let entry = attrs.remove(j);
            attrs.insert(i, entry);
        }
    }
    // the item's data holds ids as stored on the course's shard
    let target = canvas_core::id::GlobalId(info.course_id).shard();
    if target != 0 {
        let login = crate::shards::default_shard_id(pool).await?;
        for (k, v) in attrs.iter_mut() {
            if let Y::Int(n) = v
                && (k == "id" || k.ends_with("_id"))
            {
                *n = crate::shards::relative_to(*n, login, target)?;
            }
        }
    }
    let data = av::stream_item_yaml(attrs, zone, to_local);
    // a new request generates twice: the create, then the reviewer's save
    if created {
        upsert_assessment_request_stream_item(pool, ar.id, Some(info.course_id), ar.assessor_id, &data, now).await?;
    }
    upsert_assessment_request_stream_item(pool, ar.id, Some(info.course_id), ar.assessor_id, &data, now).await
}

pub async fn remind_submission_info(
    pool: &PgPool,
    submission_id: i64,
) -> Result<Option<RemindSubmissionInfo>, sqlx::Error> {
    sqlx::query_as::<_, RemindSubmissionInfo>(
        "SELECT s.id AS submission_id, s.user_id, s.anonymous_id,
                a.id AS assignment_id, a.title AS assignment_title,
                a.workflow_state AS assignment_workflow_state,
                a.anonymous_peer_reviews,
                c.id AS course_id, c.name AS course_name,
                c.course_code AS course_short_name,
                c.workflow_state AS course_workflow_state,
                c.root_account_id AS course_root_account_id
         FROM submissions s
         JOIN assignments a ON a.id = s.assignment_id
         JOIN courses c ON c.id = a.context_id AND a.context_type = 'Course'
         WHERE s.id = $1",
    )
    .bind(submission_id)
    .fetch_optional(pool)
    .await
}

/// `Assignment#rubric_association` (`has_one -> where(purpose: "grading").order(:created_at)`).
pub async fn assignment_grading_rubric_association(
    pool: &PgPool,
    assignment_id: i64,
) -> Result<Option<SgRubricAssociation>, sqlx::Error> {
    sqlx::query_as::<_, SgRubricAssociation>(
        "SELECT id, rubric_id, association_id, association_type, use_for_grading, created_at,
                updated_at, title, summary_data, purpose, url, context_id, context_type,
                hide_score_total, bookmarked, context_code, hide_points, hide_outcome_results,
                root_account_id, workflow_state
         FROM rubric_associations
         WHERE association_id = $1 AND association_type = 'Assignment'
           AND purpose = 'grading'
         ORDER BY created_at ASC
         LIMIT 1",
    )
    .bind(assignment_id)
    .fetch_optional(pool)
    .await
}

/// `RubricAssessmentExport#students`: issue the exact SQL Rails issues (no ORDER BY).
pub async fn export_students(
    pool: &PgPool,
    assignment_id: i64,
    course_id: i64,
) -> Result<Vec<ExportUserRow>, sqlx::Error> {
    let user_ids: Vec<i64> = sqlx::query_scalar(
        "SELECT enrollments.user_id
         FROM enrollments
         WHERE enrollments.user_id IN (
             SELECT submissions.user_id FROM submissions WHERE submissions.assignment_id = $1
         )
           AND enrollments.course_id = $2
           AND enrollments.type IN ('StudentEnrollment', 'StudentViewEnrollment')
           AND enrollments.workflow_state IN ('active', 'completed')",
    )
    .bind(assignment_id)
    .bind(course_id)
    .fetch_all(pool)
    .await?;
    if user_ids.is_empty() {
        return Ok(vec![]);
    }
    let list = user_ids.iter().map(i64::to_string).collect::<Vec<_>>().join(", ");
    sqlx::query_as::<_, ExportUserRow>(&format!(
        "SELECT id, sortable_name FROM users WHERE id IN ({list})"
    ))
    .fetch_all(pool)
    .await
}

/// `RubricAssessmentExport#assessments`: issue the exact SQL Rails issues (no ORDER BY).
pub async fn export_assessments(
    pool: &PgPool,
    rubric_association_id: i64,
    user_ids: &[i64],
) -> Result<Vec<ExportAssessmentRow>, sqlx::Error> {
    if user_ids.is_empty() {
        return Ok(vec![]);
    }
    let list = user_ids.iter().map(i64::to_string).collect::<Vec<_>>().join(", ");
    sqlx::query_as::<_, ExportAssessmentRow>(&format!(
        "SELECT user_id, data FROM rubric_assessments WHERE rubric_association_id = $1 AND user_id IN ({list})"
    ))
    .bind(rubric_association_id)
    .fetch_all(pool)
    .await
}

#[derive(Clone, Debug, FromRow)]
pub struct ExportAssignmentRow {
    pub id: i64,
    pub context_id: i64,
    pub context_type: String,
    pub anonymous_grading: bool,
    pub moderated_grading: bool,
    pub grades_published_at: Option<NaiveDateTime>,
}

pub async fn rubric_criteria_count(pool: &PgPool, rubric_id: i64) -> Result<i64, sqlx::Error> {
    sqlx::query_scalar::<_, i64>(
        "SELECT COUNT(*) FROM rubric_criteria WHERE rubric_id = $1",
    )
    .bind(rubric_id)
    .fetch_one(pool)
    .await
}

pub async fn export_assignment_by_id(
    pool: &PgPool,
    assignment_id: i64,
) -> Result<Option<ExportAssignmentRow>, sqlx::Error> {
    sqlx::query_as::<_, ExportAssignmentRow>(
        "SELECT id, context_id, context_type, anonymous_grading, moderated_grading, grades_published_at
         FROM assignments
         WHERE id = $1",
    )
    .bind(assignment_id)
    .fetch_optional(pool)
    .await
}
