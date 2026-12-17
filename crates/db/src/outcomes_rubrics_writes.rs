//! Write queries for outcomes and rubrics tables:
//! `learning_outcomes`, `learning_outcome_groups`, `content_tags` (outcome links),
//! `outcome_proficiencies`, `outcome_proficiency_ratings`,
//! `user_lmgb_outcome_orderings`, `users.preferences` (LMGB settings),
//! `live_assessments_assessments`, `live_assessments_results`.

use chrono::NaiveDateTime;
use sqlx::{Error, FromRow, PgPool, Postgres, Transaction};

use crate::outcomes_rubrics_rows::{
    ContentTagRow, GROUP_COLS, LearningOutcomeGroupRow, LearningOutcomeResultRow,
    LearningOutcomeRow, LiveAssessmentResultRow, LiveAssessmentRow, OUTCOME_COLS,
    OutcomeCalculationMethodRow, OutcomeImportRow, OutcomeProficiencyRatingRow,
    OutcomeProficiencyRow, TAG_COLS,
};

// ---- Outcome Proficiency ----

#[derive(Clone, Debug)]
pub struct RatingInput {
    pub description: String,
    pub points: f64,
    pub mastery: bool,
    pub color: String,
}

/// Create or update `OutcomeProficiency` and replace its `OutcomeProficiencyRating` rows
/// inside one transaction, matching `OutcomeProficiency#replace_ratings` + `save!`.
pub async fn upsert_outcome_proficiency(
    pool: &PgPool,
    context_type: &str,
    context_id: i64,
    root_account_id: i64,
    ratings: &[RatingInput],
    now: NaiveDateTime,
) -> Result<(OutcomeProficiencyRow, Vec<OutcomeProficiencyRatingRow>), Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, context_id).await?;
    let local_ctx = scope.stored(context_id)?;
    let local_root = scope.stored(root_account_id)?;
    let existing: Option<OutcomeProficiencyRow> = sqlx::query_as(
        "SELECT id, context_type, context_id, root_account_id, workflow_state \
         FROM outcome_proficiencies \
         WHERE context_type = $1 AND context_id = $2 LIMIT 1",
    )
    .bind(context_type)
    .bind(local_ctx)
    .fetch_optional(&mut *scope.tx)
    .await?;

    let mut prof: OutcomeProficiencyRow = match existing {
        Some(p) if p.workflow_state == "active" => p,
        Some(p) => {
            sqlx::query_as(
                "UPDATE outcome_proficiencies SET workflow_state = 'active', updated_at = $2 \
                 WHERE id = $1 \
                 RETURNING id, context_type, context_id, root_account_id, workflow_state",
            )
            .bind(p.id)
            .bind(now)
            .fetch_one(&mut *scope.tx)
            .await?
        }
        None => {
            sqlx::query_as(
                "INSERT INTO outcome_proficiencies \
                 (context_type, context_id, root_account_id, workflow_state, created_at, updated_at) \
                 VALUES ($1, $2, $3, 'active', $4, $4) \
                 RETURNING id, context_type, context_id, root_account_id, workflow_state",
            )
            .bind(context_type)
            .bind(local_ctx)
            .bind(local_root)
            .bind(now)
            .fetch_one(&mut *scope.tx)
            .await?
        }
    };

    // Match replace_ratings: update existing rows in-place by index, insert extras, delete unused
    let existing_ratings: Vec<OutcomeProficiencyRatingRow> = sqlx::query_as(
        "SELECT id, outcome_proficiency_id, description, points, mastery, color, workflow_state \
         FROM outcome_proficiency_ratings \
         WHERE outcome_proficiency_id = $1 AND workflow_state <> 'deleted' \
         ORDER BY points DESC, id ASC",
    )
    .bind(prof.id)
    .fetch_all(&mut *scope.tx)
    .await?;

    for (idx, r) in ratings.iter().enumerate() {
        if let Some(ex) = existing_ratings.get(idx) {
            if ex.description == r.description && ex.points == r.points && ex.mastery == r.mastery
                && ex.color == r.color && ex.workflow_state == "active"
            {
                continue;
            }
            sqlx::query(
                "UPDATE outcome_proficiency_ratings \
                 SET description = $2, points = $3, mastery = $4, color = $5, \
                     workflow_state = 'active', updated_at = $6 \
                 WHERE id = $1",
            )
            .bind(ex.id)
            .bind(&r.description)
            .bind(r.points)
            .bind(r.mastery)
            .bind(&r.color)
            .bind(now)
            .execute(&mut *scope.tx)
            .await?;
        } else {
            sqlx::query(
                "INSERT INTO outcome_proficiency_ratings \
                 (outcome_proficiency_id, description, points, mastery, color, root_account_id, \
                  workflow_state, created_at, updated_at) \
                 VALUES ($1, $2, $3, $4, $5, $6, 'active', $7, $7)",
            )
            .bind(prof.id)
            .bind(&r.description)
            .bind(r.points)
            .bind(r.mastery)
            .bind(&r.color)
            .bind(local_root)
            .bind(now)
            .execute(&mut *scope.tx)
            .await?;
        }
    }
    if existing_ratings.len() > ratings.len() {
        let drop_ids: Vec<i64> = existing_ratings[ratings.len()..].iter().map(|r| r.id).collect();
        sqlx::query("DELETE FROM outcome_proficiency_ratings WHERE id = ANY($1)")
            .bind(&drop_ids)
            .execute(&mut *scope.tx)
            .await?;
    }

    let mut final_ratings: Vec<OutcomeProficiencyRatingRow> = sqlx::query_as(
        "SELECT id, outcome_proficiency_id, description, points, mastery, color, workflow_state \
         FROM outcome_proficiency_ratings \
         WHERE outcome_proficiency_id = $1 AND workflow_state <> 'deleted' \
         ORDER BY points DESC, id ASC",
    )
    .bind(prof.id)
    .fetch_all(&mut *scope.tx)
    .await?;

    prof.id = scope.returned(prof.id)?;
    prof.context_id = scope.returned(prof.context_id)?;
    prof.root_account_id = scope.returned(prof.root_account_id)?;
    for r in &mut final_ratings {
        r.id = scope.returned(r.id)?;
        r.outcome_proficiency_id = scope.returned(r.outcome_proficiency_id)?;
    }
    scope.tx.commit().await?;
    Ok((prof, final_ratings))
}

// ---- LearningOutcome ----

pub struct NewOutcome<'a> {
    pub context_type: Option<&'a str>,
    pub context_id: Option<i64>,
    pub context_code: Option<&'a str>,
    pub short_description: &'a str,
    pub display_name: Option<&'a str>,
    pub description: Option<&'a str>,
    pub vendor_guid: Option<&'a str>,
    pub data: Option<&'a str>,
    pub calculation_method: &'a str,
    pub calculation_int: Option<i16>,
    pub root_account_ids: &'a [i64],
    pub now: NaiveDateTime,
}

pub async fn create_outcome(
    pool: impl sqlx::PgExecutor<'_>,
    n: &NewOutcome<'_>,
) -> Result<LearningOutcomeRow, Error> {
    let sql = format!(
        "INSERT INTO learning_outcomes \
         (context_type, context_id, context_code, short_description, display_name, description, \
          vendor_guid, data, calculation_method, calculation_int, root_account_ids, \
          workflow_state, created_at, updated_at) \
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, 'active', $12, $12) \
         RETURNING {OUTCOME_COLS}"
    );
    sqlx::query_as(&sql)
        .bind(n.context_type)
        .bind(n.context_id)
        .bind(n.context_code)
        .bind(n.short_description)
        .bind(n.display_name)
        .bind(n.description)
        .bind(n.vendor_guid)
        .bind(n.data)
        .bind(n.calculation_method)
        .bind(n.calculation_int)
        .bind(n.root_account_ids)
        .bind(n.now)
        .fetch_one(pool)
        .await
}

pub struct UpdateOutcome<'a> {
    pub id: i64,
    pub short_description: &'a str,
    pub display_name: Option<&'a str>,
    pub description: Option<&'a str>,
    pub vendor_guid: Option<&'a str>,
    pub data: Option<&'a str>,
    pub calculation_method: &'a str,
    pub calculation_int: Option<i16>,
    pub now: NaiveDateTime,
}

pub async fn update_outcome(
    pool: impl sqlx::PgExecutor<'_>,
    u: &UpdateOutcome<'_>,
) -> Result<LearningOutcomeRow, Error> {
    let sql = format!(
        "UPDATE learning_outcomes \
         SET short_description = $2, display_name = $3, description = $4, vendor_guid = $5, \
             data = $6, calculation_method = $7, calculation_int = $8, updated_at = $9 \
         WHERE id = $1 RETURNING {OUTCOME_COLS}"
    );
    sqlx::query_as(&sql)
        .bind(u.id)
        .bind(u.short_description)
        .bind(u.display_name)
        .bind(u.description)
        .bind(u.vendor_guid)
        .bind(u.data)
        .bind(u.calculation_method)
        .bind(u.calculation_int)
        .bind(u.now)
        .fetch_one(pool)
        .await
}

// ---- LearningOutcomeGroup ----

pub async fn create_outcome_group(
    pool: impl sqlx::PgExecutor<'_>,
    context: Option<(&str, i64)>,
    parent_id: Option<i64>,
    title: &str,
    description: Option<&str>,
    vendor_guid: Option<&str>,
    root_account_id: i64,
    now: NaiveDateTime,
) -> Result<LearningOutcomeGroupRow, Error> {
    let (ct, cid) = match context {
        Some((t, id)) => (Some(t), Some(id)),
        None => (None, None),
    };
    let sql = format!(
        "INSERT INTO learning_outcome_groups \
         (context_type, context_id, learning_outcome_group_id, \
          title, description, vendor_guid, root_account_id, workflow_state, created_at, updated_at) \
         VALUES ($1, $2, $3, $4, $5, $6, $7, 'active', $8, $8) \
         RETURNING {GROUP_COLS}"
    );
    sqlx::query_as(&sql)
        .bind(ct)
        .bind(cid)
        .bind(parent_id)
        .bind(title)
        .bind(description)
        .bind(vendor_guid)
        .bind(root_account_id)
        .bind(now)
        .fetch_one(pool)
        .await
}

pub async fn update_outcome_group(
    pool: &PgPool,
    id: i64,
    title: &str,
    description: Option<&str>,
    vendor_guid: Option<&str>,
    parent_id: Option<i64>,
    now: NaiveDateTime,
) -> Result<LearningOutcomeGroupRow, Error> {
    let sql = format!(
        "UPDATE learning_outcome_groups \
         SET title = $2, description = $3, vendor_guid = $4, learning_outcome_group_id = $5, \
             updated_at = $6 \
         WHERE id = $1 RETURNING {GROUP_COLS}"
    );
    sqlx::query_as(&sql)
        .bind(id)
        .bind(title)
        .bind(description)
        .bind(vendor_guid)
        .bind(parent_id)
        .bind(now)
        .fetch_one(pool)
        .await
}

pub async fn touch_outcome_group_chain(
    pool: &PgPool,
    group_id: i64,
    now: NaiveDateTime,
) -> Result<(), Error> {
    let mut conn = pool.acquire().await?;
    touch_outcome_group_chain_on(&mut conn, group_id, now).await
}

pub async fn touch_outcome_group_chain_on(
    conn: &mut sqlx::PgConnection,
    group_id: i64,
    now: NaiveDateTime,
) -> Result<(), Error> {
    let mut cur = Some(group_id);
    let mut seen = Vec::new();
    while let Some(id) = cur {
        if seen.contains(&id) {
            break;
        }
        seen.push(id);
        let parent: Option<(Option<i64>,)> = sqlx::query_as(
            "UPDATE learning_outcome_groups SET updated_at = $2 WHERE id = $1 \
             RETURNING learning_outcome_group_id",
        )
        .bind(id)
        .bind(now)
        .fetch_optional(&mut *conn)
        .await?;
        cur = parent.and_then(|(p,)| p);
    }
    Ok(())
}

pub async fn create_outcome_link(
    pool: impl sqlx::PgExecutor<'_>,
    group_id: i64,
    outcome_id: i64,
    outcome_title: &str,
    context_type: &str,
    context_id: i64,
    context_code: &str,
    root_account_id: i64,
    now: NaiveDateTime,
) -> Result<ContentTagRow, Error> {
    let sql = format!(
        "INSERT INTO content_tags \
         (tag_type, content_id, content_type, associated_asset_id, associated_asset_type, \
          context_id, context_type, context_code, title, comments, root_account_id, \
          workflow_state, created_at, updated_at) \
         VALUES ('learning_outcome_association', $1, 'LearningOutcome', $2, 'LearningOutcomeGroup', \
                 $3, $4, $5, $6, '', $7, 'active', $8, $8) \
         RETURNING {TAG_COLS}"
    );
    sqlx::query_as(&sql)
        .bind(outcome_id)
        .bind(group_id)
        .bind(context_id)
        .bind(context_type)
        .bind(context_code)
        .bind(outcome_title)
        .bind(root_account_id)
        .bind(now)
        .fetch_one(pool)
        .await
}

pub async fn adopt_outcome_link(
    pool: &PgPool,
    tag_id: i64,
    new_group_id: i64,
    is_global: bool,
    now: NaiveDateTime,
) -> Result<ContentTagRow, Error> {
    let sql = if is_global {
        format!(
            "UPDATE content_tags \
             SET associated_asset_id = $2, context_id = $2, updated_at = $3 \
             WHERE id = $1 RETURNING {TAG_COLS}"
        )
    } else {
        format!(
            "UPDATE content_tags \
             SET associated_asset_id = $2, updated_at = $3 \
             WHERE id = $1 RETURNING {TAG_COLS}"
        )
    };
    sqlx::query_as(&sql)
        .bind(tag_id)
        .bind(new_group_id)
        .bind(now)
        .fetch_one(pool)
        .await
}

pub async fn soft_delete_outcome_link(
    pool: &PgPool,
    tag_id: i64,
    destroy_outcome_id: Option<i64>,
    now: NaiveDateTime,
) -> Result<(), Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, tag_id).await?;
    sqlx::query("UPDATE content_tags SET workflow_state = 'deleted', updated_at = $2 WHERE id = $1")
        .bind(scope.stored(tag_id)?)
        .bind(now)
        .execute(&mut *scope.tx)
        .await?;
    if let Some(oid) = destroy_outcome_id {
        let local_oid = scope.stored(oid)?;
        sqlx::query(
            "UPDATE content_tags SET workflow_state = 'deleted', updated_at = $2 \
             WHERE tag_type = 'learning_outcome_association' AND content_id = $1 AND workflow_state <> 'deleted'",
        )
        .bind(local_oid)
        .bind(now)
        .execute(&mut *scope.tx)
        .await?;
        sqlx::query(
            "UPDATE content_tags SET workflow_state = 'deleted', updated_at = $2 \
             WHERE tag_type = 'learning_outcome' AND learning_outcome_id = $1 AND workflow_state <> 'deleted'",
        )
        .bind(local_oid)
        .bind(now)
        .execute(&mut *scope.tx)
        .await?;
        sqlx::query(
            "UPDATE learning_outcomes SET workflow_state = 'deleted', updated_at = $2 WHERE id = $1",
        )
        .bind(local_oid)
        .bind(now)
        .execute(&mut *scope.tx)
        .await?;
    }
    scope.tx.commit().await?;
    Ok(())
}

pub async fn soft_delete_outcome_group(
    pool: &PgPool,
    group_id: i64,
    now: NaiveDateTime,
) -> Result<(), Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, group_id).await?;
    sqlx::query(
        "UPDATE learning_outcome_groups SET workflow_state = 'deleted', updated_at = $2 WHERE id = $1",
    )
    .bind(scope.stored(group_id)?)
    .bind(now)
    .execute(&mut *scope.tx)
    .await?;
    scope.tx.commit().await?;
    Ok(())
}

// ---- User LMGB Outcome Ordering & Preferences ----

pub async fn set_lmgb_outcome_ordering(
    pool: &PgPool,
    root_account_id: i64,
    user_id: i64,
    course_id: i64,
    entries: &[(i64, i32)],
) -> Result<(), Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, course_id).await?;
    let local_user = scope.stored(user_id)?;
    let local_course = scope.stored(course_id)?;
    let local_root = scope.stored(root_account_id)?;
    sqlx::query("DELETE FROM user_lmgb_outcome_orderings WHERE user_id = $1 AND course_id = $2")
        .bind(local_user)
        .bind(local_course)
        .execute(&mut *scope.tx)
        .await?;
    for &(outcome_id, position) in entries {
        sqlx::query(
            "INSERT INTO user_lmgb_outcome_orderings \
             (root_account_id, user_id, course_id, learning_outcome_id, position, created_at, updated_at) \
             VALUES ($1, $2, $3, $4, $5, now() AT TIME ZONE 'UTC', now() AT TIME ZONE 'UTC') \
             ON CONFLICT (user_id, course_id, learning_outcome_id) DO NOTHING",
        )
        .bind(local_root)
        .bind(local_user)
        .bind(local_course)
        .bind(scope.stored(outcome_id)?)
        .bind(position)
        .execute(&mut *scope.tx)
        .await?;
    }
    scope.tx.commit().await?;
    Ok(())
}

pub async fn update_user_preferences(
    pool: &PgPool,
    user_id: i64,
    preferences_yaml: &str,
    now: NaiveDateTime,
) -> Result<(), Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, user_id).await?;
    sqlx::query("UPDATE users SET preferences = $2, updated_at = $3 WHERE id = $1")
        .bind(scope.stored(user_id)?)
        .bind(preferences_yaml)
        .bind(now)
        .execute(&mut *scope.tx)
        .await?;
    scope.tx.commit().await?;
    Ok(())
}

pub async fn upsert_user_preference_value(
    pool: &PgPool,
    user_id: i64,
    key: &str,
    sub_key: &str,
    value_yaml: &str,
) -> Result<(), Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, user_id).await?;
    sqlx::query(
        "INSERT INTO user_preference_values (user_id, key, sub_key, value) \
         VALUES ($1, $2, $3, $4) \
         ON CONFLICT (user_id, key, sub_key) DO UPDATE SET value = EXCLUDED.value",
    )
    .bind(scope.stored(user_id)?)
    .bind(key)
    .bind(sub_key)
    .bind(value_yaml)
    .execute(&mut *scope.tx)
    .await?;
    scope.tx.commit().await?;
    Ok(())
}

// ---- Live Assessments ----

pub async fn upsert_live_assessment(
    pool: &PgPool,
    context_type: &str,
    context_id: i64,
    key: &str,
    title: &str,
    now: NaiveDateTime,
) -> Result<LiveAssessmentRow, Error> {
    let existing: Option<LiveAssessmentRow> = sqlx::query_as(
        "SELECT id, key, title, context_id, context_type, created_at, updated_at \
         FROM live_assessments_assessments \
         WHERE context_type = $1 AND context_id = $2 AND key = $3 LIMIT 1",
    )
    .bind(context_type)
    .bind(context_id)
    .bind(key)
    .fetch_optional(pool)
    .await?;

    match existing {
        Some(a) => {
            let mut scope = crate::shards::WriteScope::for_parent(pool, context_id).await?;
            let mut row: LiveAssessmentRow = sqlx::query_as(
                "UPDATE live_assessments_assessments SET title = $2, updated_at = $3 \
                 WHERE id = $1 \
                 RETURNING id, key, title, context_id, context_type, created_at, updated_at",
            )
            .bind(scope.stored(a.id)?)
            .bind(title)
            .bind(now)
            .fetch_one(&mut *scope.tx)
            .await?;
            row.id = scope.returned(row.id)?;
            row.context_id = scope.returned(row.context_id)?;
            scope.tx.commit().await?;
            Ok(row)
        }
        None => {
            let mut scope = crate::shards::WriteScope::for_parent(pool, context_id).await?;
            let mut row: LiveAssessmentRow = sqlx::query_as(
                "INSERT INTO live_assessments_assessments \
                 (context_type, context_id, key, title, created_at, updated_at) \
                 VALUES ($1, $2, $3, $4, $5, $5) \
                 RETURNING id, key, title, context_id, context_type, created_at, updated_at",
            )
            .bind(context_type)
            .bind(scope.stored(context_id)?)
            .bind(key)
            .bind(title)
            .bind(now)
            .fetch_one(&mut *scope.tx)
            .await?;
            row.id = scope.returned(row.id)?;
            row.context_id = scope.returned(row.context_id)?;
            scope.tx.commit().await?;
            Ok(row)
        }
    }
}

// ---- Outcome Imports ----

pub async fn create_outcome_import(
    pool: &PgPool,
    context_type: &str,
    context_id: i64,
    learning_outcome_group_id: Option<i64>,
    import_type: &str,
    user_id: Option<i64>,
    now: NaiveDateTime,
) -> Result<OutcomeImportRow, Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, context_id).await?;
    let mut __res: OutcomeImportRow = {
    let data_json = format!(r#"{{"import_type":"{import_type}"}}"#);
    sqlx::query_as(
        "INSERT INTO outcome_imports \
         (context_type, context_id, learning_outcome_group_id, progress, workflow_state, \
          data, user_id, created_at, updated_at) \
         VALUES ($1, $2, $3, 0, 'initializing', $4::json, $5, $6, $6) \
         RETURNING id, context_type, context_id, learning_outcome_group_id, user_id, \
                   attachment_id, workflow_state, progress, data::text AS data_text, \
                   created_at, updated_at, ended_at",
    )
    .bind(context_type)
    .bind(scope.stored(context_id)?)
    .bind(scope.stored_opt(learning_outcome_group_id)?)
    .bind(data_json)
    .bind(scope.stored_opt(user_id)?)
    .bind(now)
    .fetch_one(&mut *scope.tx)
    .await

    }?;
    __res.id = scope.returned(__res.id)?;
    __res.context_id = scope.returned_opt(__res.context_id)?;
    __res.user_id = scope.returned_opt(__res.user_id)?;
    __res.attachment_id = scope.returned_opt(__res.attachment_id)?;
    __res.learning_outcome_group_id = scope.returned_opt(__res.learning_outcome_group_id)?;
    scope.tx.commit().await?;
    Ok(__res)
}

pub async fn finalize_outcome_import(
    pool: &PgPool,
    import_id: i64,
    attachment_id: i64,
    now: NaiveDateTime,
) -> Result<OutcomeImportRow, Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, attachment_id).await?;
    let mut __res: OutcomeImportRow = {
    sqlx::query_as(
        "UPDATE outcome_imports \
         SET attachment_id = $2, workflow_state = 'created', updated_at = $3 \
         WHERE id = $1 \
         RETURNING id, context_type, context_id, learning_outcome_group_id, user_id, \
                   attachment_id, workflow_state, progress, data::text AS data_text, \
                   created_at, updated_at, ended_at",
    )
    .bind(scope.stored(import_id)?)
    .bind(scope.stored(attachment_id)?)
    .bind(now)
    .fetch_one(&mut *scope.tx)
    .await

    }?;
    __res.id = scope.returned(__res.id)?;
    __res.context_id = scope.returned_opt(__res.context_id)?;
    __res.user_id = scope.returned_opt(__res.user_id)?;
    __res.attachment_id = scope.returned_opt(__res.attachment_id)?;
    __res.learning_outcome_group_id = scope.returned_opt(__res.learning_outcome_group_id)?;
    scope.tx.commit().await?;
    Ok(__res)
}

/// `OutcomeProficiency.find_or_create_default!(context)` (`app/models/outcome_proficiency.rb:108`).
// write-safety: a lazy find-or-create; Rails' rerun finds the row
pub async fn find_or_create_default_outcome_proficiency(
    pool: &PgPool,
    context_type: &str,
    context_id: i64,
    root_account_id: i64,
    now: NaiveDateTime,
) -> Result<(OutcomeProficiencyRow, Vec<OutcomeProficiencyRatingRow>), Error> {
    let defaults = default_proficiency_ratings();
    upsert_outcome_proficiency(pool, context_type, context_id, root_account_id, &defaults, now).await
}

pub fn default_proficiency_ratings() -> [RatingInput; 5] {
    [
        RatingInput {
            description: "Exceeds Mastery".into(),
            points: 4.0,
            mastery: false,
            color: "2B7ABC".into(),
        },
        RatingInput {
            description: "Mastery".into(),
            points: 3.0,
            mastery: true,
            color: "03893D".into(),
        },
        RatingInput {
            description: "Near Mastery".into(),
            points: 2.0,
            mastery: false,
            color: "FAB901".into(),
        },
        RatingInput {
            description: "Below Mastery".into(),
            points: 1.0,
            mastery: false,
            color: "D97900".into(),
        },
        RatingInput {
            description: "No Evidence".into(),
            points: 0.0,
            mastery: false,
            color: "E62429".into(),
        },
    ]
}

// ---- LiveAssessments::Result & Submission ----

pub async fn insert_live_assessment_result(
    pool: &PgPool,
    assessment_id: i64,
    user_id: i64,
    assessor_id: i64,
    passed: bool,
    assessed_at: crate::civil_date::WideTime,
) -> Result<LiveAssessmentResultRow, Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, user_id).await?;
    let mut __res: LiveAssessmentResultRow = {
    sqlx::query_as(
        "INSERT INTO live_assessments_results \
         (assessment_id, user_id, assessor_id, passed, assessed_at) \
         VALUES ($1, $2, $3, $4, $5) \
         RETURNING id, user_id, assessor_id, assessment_id, passed, assessed_at",
    )
    .bind(scope.stored(assessment_id)?)
    .bind(scope.stored(user_id)?)
    .bind(scope.stored(assessor_id)?)
    .bind(passed)
    .bind(assessed_at)
    .fetch_one(&mut *scope.tx)
    .await

    }?;
    __res.id = scope.returned(__res.id)?;
    __res.user_id = scope.returned(__res.user_id)?;
    __res.assessor_id = scope.returned(__res.assessor_id)?;
    __res.assessment_id = scope.returned(__res.assessment_id)?;
    scope.tx.commit().await?;
    Ok(__res)
}

/// Active `learning_outcome` alignments for a `LiveAssessments::Assessment`.
pub async fn live_assessment_alignments(
    pool: &PgPool,
    assessment_id: i64,
) -> Result<Vec<(i64, i64, Option<f64>, Option<String>)>, Error> {
    sqlx::query_as(
        "SELECT ct.id, ct.learning_outcome_id, ct.mastery_score, lo.data \
         FROM content_tags ct \
         JOIN learning_outcomes lo ON lo.id = ct.learning_outcome_id \
         WHERE ct.content_type = 'LiveAssessments::Assessment' AND ct.content_id = $1 \
           AND ct.tag_type = 'learning_outcome' AND ct.workflow_state <> 'deleted'",
    )
    .bind(assessment_id)
    .fetch_all(pool)
    .await
}

/// Upsert `live_assessments_submissions` for `(assessment_id, user_id)` and return its id.
pub async fn upsert_live_assessment_submission(
    pool: &PgPool,
    assessment_id: i64,
    user_id: i64,
    possible: f64,
    score: f64,
    assessed_at: crate::civil_date::WideTime,
    now: NaiveDateTime,
) -> Result<i64, Error> {
    let existing: Option<i64> = sqlx::query_scalar(
        "SELECT id FROM live_assessments_submissions \
         WHERE assessment_id = $1 AND user_id = $2 LIMIT 1",
    )
    .bind(assessment_id)
    .bind(user_id)
    .fetch_optional(pool)
    .await?;

    match existing {
        Some(id) => {
            { let mut scope = crate::shards::WriteScope::for_parent(pool, assessment_id).await?; let __r = sqlx::query(
                "UPDATE live_assessments_submissions \
                 SET possible = $2, score = $3, assessed_at = $4, updated_at = $5 \
                 WHERE id = $1",
            )
            .bind(scope.stored(id)?)
            .bind(possible)
            .bind(score)
            .bind(assessed_at)
            .bind(now)
            .execute(&mut *scope.tx)
            .await?; scope.tx.commit().await?; __r };
            Ok(id)
        }
        None => {
            { let mut scope = crate::shards::WriteScope::for_parent(pool, assessment_id).await?; let __raw = sqlx::query_scalar(
                "INSERT INTO live_assessments_submissions \
                 (assessment_id, user_id, possible, score, assessed_at, created_at, updated_at) \
                 VALUES ($1, $2, $3, $4, $5, $6, $6) \
                 RETURNING id",
            )
            .bind(scope.stored(assessment_id)?)
            .bind(scope.stored(user_id)?)
            .bind(possible)
            .bind(score)
            .bind(assessed_at)
            .bind(now)
            .fetch_one(&mut *scope.tx)
            .await?; let __r = scope.returned(__raw)?; scope.tx.commit().await?; Ok(__r) }
        }
    }
}

pub struct LiveAssessmentOutcomeResult<'a> {
    pub content_tag_id: i64,
    pub learning_outcome_id: i64,
    pub user_id: i64,
    pub user_uuid: Option<&'a str>,
    pub title: &'a str,
    pub course_id: i64,
    pub root_account_id: i64,
    pub assessment_id: i64,
    pub submission_id: i64,
    pub assessed_at: crate::civil_date::WideTime,
    pub score: f64,
    pub possible: f64,
    pub percent: f64,
    pub mastery: Option<bool>,
    pub now: NaiveDateTime,
}

/// Upsert `learning_outcome_results` for `LiveAssessments::Submission#create_outcome_result`.
pub async fn upsert_live_assessment_outcome_result(
    pool: &PgPool,
    r: &LiveAssessmentOutcomeResult<'_>,
) -> Result<(), Error> {
    let context_code = format!("course_{}", r.course_id);
    let mut scope = crate::shards::WriteScope::for_parent(pool, r.course_id).await?;
    let existing: Option<i64> = sqlx::query_scalar(
        "SELECT id FROM learning_outcome_results \
         WHERE content_tag_id = $1 AND user_id = $2 LIMIT 1",
    )
    .bind(scope.stored(r.content_tag_id)?)
    .bind(scope.stored(r.user_id)?)
    .fetch_optional(&mut *scope.tx)
    .await?;

    // `simply_versioned`: the save versions the row if it changed it
    use crate::assignment_versions::{self as av, VersionError};
    let (id, before) = match existing {
        Some(id) => {
            let before = av::load_row_attrs(&mut scope.tx, "learning_outcome_results", id)
                .await
                .map_err(|e| match e {
                    VersionError::Db(e) => e,
                    VersionError::Unsupported(r) => Error::Protocol(r.into()),
                })?;
            sqlx::query(
                "UPDATE learning_outcome_results \
                 SET workflow_state = 'active', title = $2, context_type = 'Course', \
                     context_id = $3, context_code = $4, associated_asset_type = 'LiveAssessments::Assessment', \
                     associated_asset_id = $5, artifact_type = 'LiveAssessments::Submission', \
                     artifact_id = $6, assessed_at = $7, submitted_at = $7, user_uuid = $8, \
                     score = $9, possible = $10, percent = $11, mastery = $12, \
                     root_account_id = $13, updated_at = $14 \
                 WHERE id = $1",
            )
            .bind(id)
            .bind(r.title)
            .bind(scope.stored(r.course_id)?)
            .bind(&context_code)
            .bind(scope.stored(r.assessment_id)?)
            .bind(scope.stored(r.submission_id)?)
            .bind(r.assessed_at)
            .bind(r.user_uuid)
            .bind(r.score)
            .bind(r.possible)
            .bind(r.percent)
            .bind(r.mastery)
            .bind(scope.stored(r.root_account_id)?)
            .bind(r.now)
            .execute(&mut *scope.tx)
            .await?;
            (id, Some(before))
        }
        None => {
            let id: i64 = sqlx::query_scalar(
                "INSERT INTO learning_outcome_results \
                 (content_tag_id, learning_outcome_id, user_id, user_uuid, title, \
                  context_type, context_id, context_code, associated_asset_type, associated_asset_id, \
                  artifact_type, artifact_id, assessed_at, submitted_at, score, possible, percent, \
                  mastery, original_score, original_possible, original_mastery, attempt, \
                  hide_points, hidden, root_account_id, workflow_state, created_at, updated_at) \
                 VALUES ($1, $2, $3, $4, $5, 'Course', $6, $7, 'LiveAssessments::Assessment', $8, \
                         'LiveAssessments::Submission', $9, $10, $10, $11, $12, $13, $14, \
                         $11, $12, $14, NULL, false, false, $15, 'active', $16, $16) RETURNING id",
            )
            .bind(scope.stored(r.content_tag_id)?)
            .bind(scope.stored(r.learning_outcome_id)?)
            .bind(scope.stored(r.user_id)?)
            .bind(r.user_uuid)
            .bind(r.title)
            .bind(scope.stored(r.course_id)?)
            .bind(&context_code)
            .bind(scope.stored(r.assessment_id)?)
            .bind(scope.stored(r.submission_id)?)
            .bind(r.assessed_at)
            .bind(r.score)
            .bind(r.possible)
            .bind(r.percent)
            .bind(r.mastery)
            .bind(scope.stored(r.root_account_id)?)
            .bind(r.now)
            .fetch_one(&mut *scope.tx)
            .await?;
            (id, None)
        }
    };
    let mut after = av::load_row_attrs(&mut scope.tx, "learning_outcome_results", id)
        .await
        .map_err(|e| match e {
            VersionError::Db(e) => e,
            VersionError::Unsupported(r) => Error::Protocol(r.into()),
        })?;
    // `outcome_result.submitted_at = assessed_at`: one object
    after.alias_time("assessed_at", "submitted_at");
    let yaml = match &before {
        Some(b) if b.same_except_updated_at(&after) => {
            scope.tx.commit().await?;
            return Ok(());
        }
        Some(_) => after.version_yaml(&[]),
        None => after.new_record_version_yaml(),
    };
    av::insert_typed_version(&mut scope.tx, "LearningOutcomeResult", id, &yaml, i32::MAX, r.now).await?;
    scope.tx.commit().await?;
    Ok(())
}

pub async fn user_name_and_uuid(
    pool: &PgPool,
    user_id: i64,
) -> Result<Option<(Option<String>, Option<String>)>, Error> {
    sqlx::query_as("SELECT name, uuid FROM users WHERE id = $1 LIMIT 1")
        .bind(user_id)
        .fetch_optional(pool)
        .await
}

// ---- OutcomeCalculationMethod default & HTML Outcomes views ----

// write-safety: a lazy find-or-create; Rails' rerun finds the row
pub async fn find_or_create_default_outcome_calculation_method(
    pool: &PgPool,
    context_type: &str,
    context_id: i64,
    root_account_id: i64,
    now: NaiveDateTime,
) -> Result<OutcomeCalculationMethodRow, Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, context_id).await?;
    let mut __res = {
    let existing: Option<OutcomeCalculationMethodRow> = sqlx::query_as(
        "SELECT id, context_type, context_id, calculation_method, calculation_int, workflow_state \
         FROM outcome_calculation_methods \
         WHERE context_type = $1 AND context_id = $2 LIMIT 1",
    )
    .bind(context_type)
    .bind(scope.stored(context_id)?)
    .fetch_optional(&mut *scope.tx)
    .await?;

    match existing {
        Some(cm) if cm.workflow_state == "active" => Ok(cm),
        Some(cm) => {
            sqlx::query_as(
                "UPDATE outcome_calculation_methods \
                 SET workflow_state = 'active', calculation_method = 'highest', \
                     calculation_int = NULL, updated_at = $2 \
                 WHERE id = $1 \
                 RETURNING id, context_type, context_id, calculation_method, calculation_int, workflow_state",
            )
            .bind(cm.id)
            .bind(now)
            .fetch_one(&mut *scope.tx)
            .await
        }
        None => {
            sqlx::query_as(
                "INSERT INTO outcome_calculation_methods \
                 (context_type, context_id, root_account_id, calculation_method, calculation_int, \
                  workflow_state, created_at, updated_at) \
                 VALUES ($1, $2, $3, 'highest', NULL, 'active', $4, $4) \
                 RETURNING id, context_type, context_id, calculation_method, calculation_int, workflow_state",
            )
            .bind(context_type)
            .bind(scope.stored(context_id)?)
            .bind(scope.stored(root_account_id)?)
            .bind(now)
            .fetch_one(&mut *scope.tx)
            .await
        }
    }

    }?;
    __res.id = scope.returned(__res.id)?;
    __res.context_id = scope.returned(__res.context_id)?;
    scope.tx.commit().await?;
    Ok(__res)
}

#[derive(Clone, Debug, FromRow)]
pub struct OutcomeAlignmentDetailRow {
    pub id: i64,
    pub content_type: Option<String>,
    pub content_id: Option<i64>,
    pub title: Option<String>,
    pub context_code: Option<String>,
    pub rubric_association_id: Option<i64>,
    pub assignment_submission_types: Option<String>,
}

pub async fn find_course_linked_outcome(
    pool: &PgPool,
    course_id: i64,
    outcome_id: i64,
) -> Result<Option<LearningOutcomeRow>, Error> {
    let sql = format!(
        "SELECT DISTINCT lo.{cols} FROM learning_outcomes lo \
         JOIN content_tags ct ON ct.content_id = lo.id \
         WHERE ct.context_type = 'Course' AND ct.context_id = $1 \
           AND ct.tag_type = 'learning_outcome_association' \
           AND ct.content_type = 'LearningOutcome' \
           AND ct.workflow_state <> 'deleted' \
           AND lo.id = $2 AND lo.workflow_state NOT IN ('deleted', 'archived') \
         LIMIT 1",
        cols = OUTCOME_COLS.replace(", ", ", lo."),
    );
    sqlx::query_as(&sql)
        .bind(course_id)
        .bind(outcome_id)
        .fetch_optional(pool)
        .await
}

pub async fn outcome_active_alignments_for_context(
    pool: &PgPool,
    outcome_id: i64,
    kind: &str,
    context_id: i64,
) -> Result<Vec<OutcomeAlignmentDetailRow>, Error> {
    sqlx::query_as(
        "SELECT ct.id, ct.content_type, ct.content_id, ct.title, ct.context_code, \
                ct.rubric_association_id, a.submission_types AS assignment_submission_types \
         FROM content_tags ct \
         LEFT JOIN assignments a ON ct.content_type = 'Assignment' AND a.id = ct.content_id \
         WHERE ct.learning_outcome_id = $1 AND ct.tag_type = 'learning_outcome' \
           AND ct.workflow_state <> 'deleted' \
           AND ct.context_type = $3 AND ct.context_id = $2 \
         ORDER BY ct.id ASC",
    )
    .bind(outcome_id)
    .bind(context_id)
    .bind(kind)
    .fetch_all(pool)
    .await
}

#[derive(FromRow)]
pub struct OutcomeArtifact {
    #[sqlx(flatten)]
    pub result: LearningOutcomeResultRow,
    pub attempt: Option<i64>,
}

/// LearningOutcomeResult.active.for_context_codes(...).custom_ordering
pub async fn outcome_artifacts(
    pool: &PgPool,
    outcome_id: i64,
    codes: Option<&[String]>,
    sort: Option<&str>,
    page: i64,
) -> Result<(Vec<OutcomeArtifact>, i64), Error> {
    let order = match sort {
        Some("highest") => "score DESC",
        Some("oldest") => "score ASC",
        _ => "assessed_at DESC",
    };
    let scope = "FROM learning_outcome_results WHERE learning_outcome_id = $1
                 AND ($2::text[] IS NULL OR context_code = ANY($2))
                 AND workflow_state = 'active'";
    let sql = format!(
        "SELECT id, context_id, context_type, context_code, association_id, association_type,
                content_tag_id, learning_outcome_id, mastery, user_id, score, possible, percent,
                title, submitted_at, assessed_at, hide_points, hidden, workflow_state,
                artifact_id, artifact_type, associated_asset_id, associated_asset_type, attempt::bigint
         {scope} ORDER BY {order} LIMIT 10 OFFSET $3"
    );
    let offset = (page - 1).saturating_mul(10);
    let rows = sqlx::query_as(&sql)
        .bind(outcome_id)
        .bind(codes)
        .bind(offset)
        .fetch_all(pool)
        .await?;
    let count = if rows.len() < 10 && (offset == 0 || !rows.is_empty()) {
        offset + rows.len() as i64
    } else {
        sqlx::query_scalar(&format!("SELECT COUNT(*) {scope}"))
            .bind(outcome_id)
            .bind(codes)
            .fetch_one(pool)
            .await?
    };
    Ok((rows, (count + 9) / 10))
}

pub async fn course_user_for_outcome_results(
    pool: &PgPool,
    course_id: i64,
    user_id: i64,
) -> Result<Option<(i64, Option<String>, Option<String>)>, Error> {
    sqlx::query_as(
        "SELECT u.id, u.name, u.short_name \
         FROM users u \
         JOIN enrollments e ON e.user_id = u.id \
         WHERE e.course_id = $1 AND u.id = $2 \
           AND e.workflow_state <> 'deleted' \
         LIMIT 1",
    )
    .bind(course_id)
    .bind(user_id)
    .fetch_optional(pool)
    .await
}

pub async fn course_associated_outcomes(
    pool: &PgPool,
    course_id: i64,
) -> Result<Vec<LearningOutcomeRow>, Error> {
    let linked_sql = format!(
        "SELECT lo.{cols} FROM learning_outcomes lo \
         JOIN content_tags ct ON ct.content_id = lo.id \
         WHERE ct.context_type = 'Course' AND ct.context_id = $1 \
           AND ct.tag_type = 'learning_outcome_association' \
           AND ct.content_type = 'LearningOutcome' \
           AND ct.workflow_state <> 'deleted' \
           AND lo.workflow_state NOT IN ('deleted', 'archived') \
         ORDER BY ct.id ASC",
        cols = OUTCOME_COLS.replace(", ", ", lo."),
    );
    let mut out: Vec<LearningOutcomeRow> = sqlx::query_as(&linked_sql)
        .bind(course_id)
        .fetch_all(pool)
        .await?;
    let created_sql = format!(
        "SELECT {OUTCOME_COLS} FROM learning_outcomes \
         WHERE context_type = 'Course' AND context_id = $1 \
           AND workflow_state NOT IN ('deleted', 'archived') \
         ORDER BY id ASC"
    );
    let created: Vec<LearningOutcomeRow> = sqlx::query_as(&created_sql)
        .bind(course_id)
        .fetch_all(pool)
        .await?;
    let mut seen: std::collections::HashSet<i64> = out.iter().map(|o| o.id).collect();
    for o in created {
        if seen.insert(o.id) {
            out.push(o);
        }
    }
    Ok(out)
}

pub async fn user_outcome_results_for_outcomes(
    pool: &PgPool,
    user_id: i64,
    outcome_ids: &[i64],
) -> Result<Vec<LearningOutcomeResultRow>, Error> {
    if outcome_ids.is_empty() {
        return Ok(vec![]);
    }
    sqlx::query_as(
        "SELECT id, context_id, context_type, context_code, association_id, association_type, \
                content_tag_id, learning_outcome_id, mastery, user_id, score, possible, percent, \
                title, submitted_at, assessed_at, hide_points, hidden, workflow_state, \
                artifact_id, artifact_type, associated_asset_id, associated_asset_type \
         FROM learning_outcome_results \
         WHERE user_id = $1 AND learning_outcome_id = ANY($2) \
           AND workflow_state <> 'deleted' \
         ORDER BY assessed_at ASC NULLS LAST, id ASC",
    )
    .bind(user_id)
    .bind(outcome_ids)
    .fetch_all(pool)
    .await
}

// ---- Rubrics & RubricAssociations writes ----

#[derive(Clone, Debug, FromRow)]
pub struct RubricFullRow {
    pub id: i64,
    pub user_id: Option<i64>,
    pub rubric_id: Option<i64>,
    pub context_id: i64,
    pub context_type: String,
    pub data: Option<String>,
    pub points_possible: Option<f64>,
    pub title: Option<String>,
    pub description: Option<String>,
    pub created_at: NaiveDateTime,
    pub updated_at: NaiveDateTime,
    pub reusable: Option<bool>,
    pub public: Option<bool>,
    pub read_only: Option<bool>,
    pub association_count: Option<i32>,
    pub free_form_criterion_comments: Option<bool>,
    pub context_code: Option<String>,
    pub migration_id: Option<String>,
    pub hide_score_total: Option<bool>,
    pub workflow_state: String,
    pub root_account_id: Option<i64>,
    pub hide_points: bool,
    pub rating_order: String,
    pub button_display: String,
    pub rubric_imports_id: Option<i64>,
}

const RUBRIC_FULL_COLS: &str = "id, user_id, rubric_id, context_id, context_type, data, \
    points_possible, title, description, created_at, updated_at, reusable, public, read_only, \
    association_count, free_form_criterion_comments, context_code, migration_id, \
    hide_score_total, workflow_state, root_account_id, hide_points, rating_order, \
    button_display, rubric_imports_id";

#[derive(Clone, Debug, FromRow)]
pub struct RubricAssociationFullRow {
    pub id: i64,
    pub rubric_id: i64,
    pub association_id: i64,
    pub association_type: String,
    pub use_for_grading: Option<bool>,
    pub created_at: NaiveDateTime,
    pub updated_at: NaiveDateTime,
    pub title: Option<String>,
    pub summary_data: Option<String>,
    pub purpose: String,
    pub url: Option<String>,
    pub context_id: i64,
    pub context_type: String,
    pub hide_score_total: Option<bool>,
    pub bookmarked: Option<bool>,
    pub context_code: Option<String>,
    pub hide_points: Option<bool>,
    pub hide_outcome_results: Option<bool>,
    pub root_account_id: Option<i64>,
    pub workflow_state: String,
}

const RA_FULL_COLS: &str = "id, rubric_id, association_id, association_type, use_for_grading, \
    created_at, updated_at, title, summary_data, purpose, url, context_id, context_type, \
    hide_score_total, bookmarked, context_code, hide_points, hide_outcome_results, \
    root_account_id, workflow_state";

#[derive(Clone, Debug, FromRow)]
pub struct AssignmentForRubricRow {
    pub id: i64,
    pub context_id: i64,
    pub context_type: String,
    pub title: Option<String>,
    pub points_possible: Option<f64>,
    pub anonymous_grading: bool,
    pub moderated_grading: bool,
    pub workflow_state: String,
}

pub async fn find_rubric_full(pool: &PgPool, id: i64) -> Result<Option<RubricFullRow>, Error> {
    let sql = format!("SELECT {RUBRIC_FULL_COLS} FROM rubrics WHERE id = $1 LIMIT 1");
    sqlx::query_as(&sql).bind(id).fetch_optional(pool).await
}

pub async fn find_rubric_in_context(
    pool: &PgPool,
    context_type: &str,
    context_id: i64,
    id: i64,
) -> Result<Option<RubricFullRow>, Error> {
    let sql = format!(
        "SELECT {RUBRIC_FULL_COLS} FROM rubrics \
         WHERE id = $1 AND context_type = $2 AND context_id = $3 LIMIT 1"
    );
    sqlx::query_as(&sql)
        .bind(id)
        .bind(context_type)
        .bind(context_id)
        .fetch_optional(pool)
        .await
}

pub async fn find_rubric_association_in_context(
    pool: &PgPool,
    context_type: &str,
    context_id: i64,
    id: i64,
) -> Result<Option<RubricAssociationFullRow>, Error> {
    let sql = format!(
        "SELECT {RA_FULL_COLS} FROM rubric_associations \
         WHERE id = $1 AND context_type = $2 AND context_id = $3 LIMIT 1"
    );
    sqlx::query_as(&sql)
        .bind(id)
        .bind(context_type)
        .bind(context_id)
        .fetch_optional(pool)
        .await
}

pub async fn find_active_rubric_association_for_rubric_in_context(
    pool: &PgPool,
    rubric_id: i64,
    context_type: &str,
    context_id: i64,
) -> Result<Option<RubricAssociationFullRow>, Error> {
    let sql = format!(
        "SELECT {RA_FULL_COLS} FROM rubric_associations \
         WHERE rubric_id = $1 AND context_type = $2 AND context_id = $3 \
           AND workflow_state <> 'deleted' \
         ORDER BY id ASC LIMIT 1"
    );
    sqlx::query_as(&sql)
        .bind(rubric_id)
        .bind(context_type)
        .bind(context_id)
        .fetch_optional(pool)
        .await
}

pub async fn find_assignment_for_rubric(
    pool: &PgPool,
    id: i64,
) -> Result<Option<AssignmentForRubricRow>, Error> {
    sqlx::query_as(
        "SELECT id, context_id, context_type, title, points_possible, \
                COALESCE(anonymous_grading, false) AS anonymous_grading, \
                COALESCE(moderated_grading, false) AS moderated_grading, \
                workflow_state \
         FROM assignments WHERE id = $1 LIMIT 1",
    )
    .bind(id)
    .fetch_optional(pool)
    .await
}

pub async fn rubric_title_exists(
    pool: &PgPool,
    context_type: &str,
    context_id: i64,
    title: &str,
    exclude_id: Option<i64>,
) -> Result<bool, Error> {
    match exclude_id {
        Some(eid) => {
            sqlx::query_scalar(
                "SELECT EXISTS(SELECT 1 FROM rubrics \
                 WHERE context_type = $1 AND context_id = $2 AND title = $3 \
                   AND workflow_state <> 'deleted' AND id <> $4)",
            )
            .bind(context_type)
            .bind(context_id)
            .bind(title)
            .bind(eid)
            .fetch_one(pool)
            .await
        }
        None => {
            sqlx::query_scalar(
                "SELECT EXISTS(SELECT 1 FROM rubrics \
                 WHERE context_type = $1 AND context_id = $2 AND title = $3 \
                   AND workflow_state <> 'deleted')",
            )
            .bind(context_type)
            .bind(context_id)
            .bind(title)
            .fetch_one(pool)
            .await
        }
    }
}

pub async fn rubric_assessed_outcome_ids(pool: &PgPool, rubric_id: i64) -> Result<Vec<i64>, Error> {
    let has_align: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM content_tags \
         WHERE content_type = 'Rubric' AND content_id = $1 \
           AND tag_type = 'learning_outcome' AND workflow_state <> 'deleted')",
    )
    .bind(rubric_id)
    .fetch_one(pool)
    .await?;
    if !has_align {
        return Ok(vec![]);
    }
    sqlx::query_scalar(
        "SELECT DISTINCT lor.learning_outcome_id \
         FROM learning_outcome_results lor \
         JOIN rubric_assessments rass ON lor.artifact_type = 'RubricAssessment' AND lor.artifact_id = rass.id \
         JOIN rubric_associations ra ON rass.rubric_association_id = ra.id \
         WHERE ra.rubric_id = $1 AND ra.workflow_state = 'active' \
           AND lor.workflow_state <> 'deleted' AND lor.learning_outcome_id IS NOT NULL",
    )
    .bind(rubric_id)
    .fetch_all(pool)
    .await
}

pub async fn rubric_aligned_outcome_ids(pool: &PgPool, rubric_id: i64) -> Result<Vec<i64>, Error> {
    sqlx::query_scalar(
        "SELECT DISTINCT learning_outcome_id FROM content_tags \
         WHERE content_type = 'Rubric' AND content_id = $1 \
           AND tag_type = 'learning_outcome' AND workflow_state <> 'deleted' \
           AND learning_outcome_id IS NOT NULL",
    )
    .bind(rubric_id)
    .fetch_all(pool)
    .await
}

pub async fn rubric_active_association_count(pool: &PgPool, rubric_id: i64) -> Result<i64, Error> {
    sqlx::query_scalar(
        "SELECT COUNT(*) FROM rubric_associations \
         WHERE rubric_id = $1 AND workflow_state = 'active'",
    )
    .bind(rubric_id)
    .fetch_one(pool)
    .await
}

pub struct NewRubric<'a> {
    pub user_id: Option<i64>,
    pub rubric_id: Option<i64>,
    pub context_id: i64,
    pub context_type: &'a str,
    pub context_code: &'a str,
    pub root_account_id: i64,
    pub title: &'a str,
    pub data: Option<&'a str>,
    pub points_possible: Option<f64>,
    pub free_form_criterion_comments: Option<bool>,
    pub hide_score_total: Option<bool>,
    pub hide_points: bool,
    pub rating_order: &'a str,
    pub button_display: &'a str,
    pub workflow_state: &'a str,
    pub now: NaiveDateTime,
}

pub async fn insert_rubric(pool: &PgPool, n: &NewRubric<'_>) -> Result<RubricFullRow, Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, n.context_id).await?;
    let mut __res: RubricFullRow = {
    let sql = format!(
        "INSERT INTO rubrics \
         (user_id, rubric_id, context_id, context_type, context_code, root_account_id, \
          title, data, points_possible, free_form_criterion_comments, hide_score_total, \
          hide_points, rating_order, button_display, workflow_state, reusable, public, \
          read_only, association_count, created_at, updated_at) \
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14, $15, \
                 false, false, false, 0, $16, $16) \
         RETURNING {RUBRIC_FULL_COLS}"
    );
    sqlx::query_as(&sql)
        .bind(scope.stored_opt(n.user_id)?)
        .bind(scope.stored_opt(n.rubric_id)?)
        .bind(scope.stored(n.context_id)?)
        .bind(n.context_type)
        .bind(n.context_code)
        .bind(scope.stored(n.root_account_id)?)
        .bind(n.title)
        .bind(n.data)
        .bind(n.points_possible)
        .bind(n.free_form_criterion_comments)
        .bind(n.hide_score_total)
        .bind(n.hide_points)
        .bind(n.rating_order)
        .bind(n.button_display)
        .bind(n.workflow_state)
        .bind(n.now)
        .fetch_one(&mut *scope.tx)
        .await

    }?;
    __res.id = scope.returned(__res.id)?;
    __res.user_id = scope.returned_opt(__res.user_id)?;
    __res.rubric_id = scope.returned_opt(__res.rubric_id)?;
    __res.context_id = scope.returned(__res.context_id)?;
    __res.root_account_id = scope.returned_opt(__res.root_account_id)?;
    __res.rubric_imports_id = scope.returned_opt(__res.rubric_imports_id)?;
    scope.tx.commit().await?;
    Ok(__res)
}

/// RubricAssociationsController copies a course rubric into a different
/// context. Unlike a new, blank rubric, dup keeps the source's settings.
pub async fn copy_rubric(
    pool: &PgPool,
    source: i64,
    n: &NewRubric<'_>,
    version: bool,
) -> Result<RubricFullRow, crate::assignment_versions::VersionError> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, source).await?;
    let sql = format!(
        "INSERT INTO rubrics
          (user_id, rubric_id, context_id, context_type, context_code, root_account_id,
           title, data, points_possible, description, reusable, public, read_only, association_count,
           free_form_criterion_comments, migration_id, hide_score_total, workflow_state,
           hide_points, rating_order, button_display, rubric_imports_id, created_at, updated_at)
         SELECT $2, $3, $4, $5, $6, COALESCE(root_account_id, $7), $8, $9, $10,
                description, reusable, public, read_only, association_count,
                free_form_criterion_comments, migration_id, hide_score_total, workflow_state,
                hide_points, rating_order, button_display, rubric_imports_id, $11, $11
           FROM rubrics WHERE id = $1 RETURNING {RUBRIC_FULL_COLS}"
    );
    let row: RubricFullRow = sqlx::query_as(&sql)
        .bind(scope.stored(source)?)
        .bind(scope.stored_opt(n.user_id)?)
        .bind(scope.stored_opt(n.rubric_id)?)
        .bind(scope.stored(n.context_id)?)
        .bind(n.context_type)
        .bind(n.context_code)
        .bind(scope.stored(n.root_account_id)?)
        .bind(n.title)
        .bind(n.data)
        .bind(n.points_possible)
        .bind(n.now)
        .fetch_one(&mut *scope.tx)
        .await?;
    if version {
        use crate::assignment_versions as av;
        let attrs = av::load_row_attrs(&mut scope.tx, "rubrics", row.id).await?;
        av::insert_typed_version(
            &mut scope.tx,
            "Rubric",
            row.id,
            &attrs.new_record_version_yaml(),
            i32::MAX,
            n.now,
        )
        .await?;
    }
    let mut __res = row;
    __res.id = scope.returned(__res.id)?;
    __res.user_id = scope.returned_opt(__res.user_id)?;
    __res.rubric_id = scope.returned_opt(__res.rubric_id)?;
    __res.context_id = scope.returned(__res.context_id)?;
    __res.root_account_id = scope.returned_opt(__res.root_account_id)?;
    __res.rubric_imports_id = scope.returned_opt(__res.rubric_imports_id)?;
    scope.tx.commit().await?;
    Ok(__res)
}

pub struct UpdateRubric<'a> {
    pub user_id: Option<i64>,
    pub creating: bool,
    pub id: i64,
    pub title: &'a str,
    pub data: &'a str,
    pub points_possible: Option<f64>,
    pub free_form_criterion_comments: Option<bool>,
    pub hide_score_total: Option<bool>,
    pub hide_points: bool,
    pub rating_order: &'a str,
    pub button_display: &'a str,
    pub workflow_state: &'a str,
    pub now: NaiveDateTime,
}

pub async fn update_rubric(
    pool: &PgPool,
    u: &UpdateRubric<'_>,
) -> Result<RubricFullRow, crate::assignment_versions::VersionError> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, u.id).await?;
    let sql = format!(
        "UPDATE rubrics \
         SET title = $2, data = $3, points_possible = $4, free_form_criterion_comments = $5, \
             hide_score_total = $6, hide_points = $7, rating_order = $8, button_display = $9, \
             workflow_state = $10, updated_at = $11, user_id = $12 \
         WHERE id = $1 RETURNING {RUBRIC_FULL_COLS}"
    );
    let row: RubricFullRow = sqlx::query_as(&sql)
        .bind(scope.stored(u.id)?)
        .bind(u.title)
        .bind(u.data)
        .bind(u.points_possible)
        .bind(u.free_form_criterion_comments)
        .bind(u.hide_score_total)
        .bind(u.hide_points)
        .bind(u.rating_order)
        .bind(u.button_display)
        .bind(u.workflow_state)
        .bind(u.now)
        .bind(scope.stored_opt(u.user_id)?)
        .fetch_one(&mut *scope.tx)
        .await?;
    let leading: &[&str] = if u.creating {
        &[]
    } else {
        &[
            "context_id",
            "user_id",
            "hide_score_total",
            "data",
            "title",
            "points_possible",
            "hide_points",
            "workflow_state",
            "context_code",
        ]
    };
    version_rubric(&mut scope.tx, u.id, leading, u.now).await?;
    let mut __res = row;
    __res.id = scope.returned(__res.id)?;
    __res.user_id = scope.returned_opt(__res.user_id)?;
    __res.rubric_id = scope.returned_opt(__res.rubric_id)?;
    __res.context_id = scope.returned(__res.context_id)?;
    __res.root_account_id = scope.returned_opt(__res.root_account_id)?;
    __res.rubric_imports_id = scope.returned_opt(__res.rubric_imports_id)?;
    scope.tx.commit().await?;
    Ok(__res)
}

pub async fn sync_content_outcome_alignments(
    pool: &PgPool,
    content_type: &str,
    content_id: i64,
    context_type: &str,
    context_id: i64,
    root_account_id: i64,
    new_outcome_ids: &[i64],
    now: NaiveDateTime,
) -> Result<(), Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, context_id).await?;
    let old_ids: Vec<i64> = sqlx::query_scalar(
        "SELECT DISTINCT learning_outcome_id FROM content_tags \
         WHERE content_type = $1 AND content_id = $2 \
           AND tag_type = 'learning_outcome' AND workflow_state <> 'deleted' \
           AND learning_outcome_id IS NOT NULL",
    )
    .bind(content_type)
    .bind(scope.stored(content_id)?)
    .fetch_all(&mut *scope.tx)
    .await?;

    let defunct: Vec<i64> = old_ids
        .iter()
        .copied()
        .filter(|id| !new_outcome_ids.contains(id))
        .collect();
    if !defunct.is_empty() {
        sqlx::query(
            "UPDATE content_tags SET workflow_state = 'deleted', updated_at = $4 \
             WHERE content_type = $1 AND content_id = $2 \
               AND tag_type = 'learning_outcome' AND workflow_state <> 'deleted' \
               AND learning_outcome_id = ANY($3)",
        )
        .bind(content_type)
        .bind(scope.stored(content_id)?)
        .bind(&defunct)
        .bind(now)
        .execute(&mut *scope.tx)
        .await?;
    }

    let missing: Vec<i64> = new_outcome_ids
        .iter()
        .copied()
        .filter(|id| !old_ids.contains(id))
        .collect();
    if !missing.is_empty() {
        let context_code = format!("{}_{}", context_type.to_ascii_lowercase(), context_id);
        let asset_title: Option<String> = match content_type {
            "Rubric" => {
                sqlx::query_scalar("SELECT title FROM rubrics WHERE id = $1 LIMIT 1")
                    .bind(scope.stored(content_id)?)
                    .fetch_optional(&mut *scope.tx)
                    .await?
                    .flatten()
            }
            "Assignment" => {
                sqlx::query_scalar("SELECT title FROM assignments WHERE id = $1 LIMIT 1")
                    .bind(scope.stored(content_id)?)
                    .fetch_optional(&mut *scope.tx)
                    .await?
                    .flatten()
            }
            _ => None,
        };
        for oid in missing {
            sqlx::query(
                "INSERT INTO content_tags \
                 (content_id, content_type, context_id, context_type, context_code, title, tag, comments, \
                  tag_type, learning_outcome_id, root_account_id, workflow_state, \
                  created_at, updated_at) \
                 VALUES ($1, $2, $3, $4, $5, COALESCE($6, 'No title'), 'explicit_mastery', '', 'learning_outcome', $7, $8, 'active', $9, $9)",
            )
            .bind(scope.stored(content_id)?)
            .bind(content_type)
            .bind(scope.stored(context_id)?)
            .bind(context_type)
            .bind(&context_code)
            .bind(&asset_title)
            .bind(oid)
            .bind(scope.stored(root_account_id)?)
            .bind(now)
            .execute(&mut *scope.tx)
            .await?;
        }
    }
    scope.tx.commit().await?;
    Ok(())
}

pub async fn find_existing_rubric_association(
    pool: &PgPool,
    rubric_id: i64,
    assoc_type: &str,
    assoc_id: i64,
    purpose_grading_only: bool,
) -> Result<Option<RubricAssociationFullRow>, Error> {
    let sql = if purpose_grading_only {
        format!(
            "SELECT {RA_FULL_COLS} FROM rubric_associations \
             WHERE rubric_id = $1 AND association_type = $2 AND association_id = $3 \
               AND purpose = 'grading' AND workflow_state = 'active' \
             ORDER BY id ASC LIMIT 1"
        )
    } else {
        format!(
            "SELECT {RA_FULL_COLS} FROM rubric_associations \
             WHERE rubric_id = $1 AND association_type = $2 AND association_id = $3 \
               AND workflow_state = 'active' \
             ORDER BY id ASC LIMIT 1"
        )
    };
    sqlx::query_as(&sql)
        .bind(rubric_id)
        .bind(assoc_type)
        .bind(assoc_id)
        .fetch_optional(pool)
        .await
}

pub async fn has_other_grading_rubric_association(
    pool: &PgPool,
    assoc_type: &str,
    assoc_id: i64,
    exclude_id: Option<i64>,
) -> Result<bool, Error> {
    match exclude_id {
        Some(eid) => {
            sqlx::query_scalar(
                "SELECT EXISTS(SELECT 1 FROM rubric_associations \
                 WHERE association_type = $1 AND association_id = $2 \
                   AND purpose = 'grading' AND id <> $3)",
            )
            .bind(assoc_type)
            .bind(assoc_id)
            .bind(eid)
            .fetch_one(pool)
            .await
        }
        None => {
            sqlx::query_scalar(
                "SELECT EXISTS(SELECT 1 FROM rubric_associations \
                 WHERE association_type = $1 AND association_id = $2 \
                   AND purpose = 'grading')",
            )
            .bind(assoc_type)
            .bind(assoc_id)
            .fetch_one(pool)
            .await
        }
    }
}

pub struct UpsertRubricAssociation<'a> {
    pub existing_id: Option<i64>,
    pub rubric_id: i64,
    pub association_type: &'a str,
    pub association_id: i64,
    pub context_type: &'a str,
    pub context_id: i64,
    pub context_code: &'a str,
    pub root_account_id: i64,
    pub purpose: &'a str,
    pub title: Option<&'a str>,
    pub url: Option<&'a str>,
    pub use_for_grading: Option<bool>,
    pub hide_score_total: Option<bool>,
    pub hide_points: Option<bool>,
    pub hide_outcome_results: Option<bool>,
    pub bookmarked: Option<bool>,
    pub now: NaiveDateTime,
}

pub async fn upsert_rubric_association(
    pool: &PgPool,
    u: &UpsertRubricAssociation<'_>,
) -> Result<RubricAssociationFullRow, Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, u.context_id).await?;
    let mut __res: RubricAssociationFullRow = {
    match u.existing_id {
        Some(id) => {
            let sql = format!(
                "UPDATE rubric_associations \
                 SET rubric_id = $2, context_type = $3, context_id = $4, context_code = $5, \
                     purpose = $6, title = $7, url = $8, use_for_grading = $9, \
                     hide_score_total = $10, hide_points = $11, hide_outcome_results = $12, \
                     bookmarked = $13, workflow_state = 'active', \
                     updated_at = CASE WHEN (rubric_id, context_type, context_id, context_code, purpose, title, url, \
                          use_for_grading, hide_score_total, hide_points, hide_outcome_results, bookmarked, workflow_state) \
                         IS DISTINCT FROM ($2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, 'active') \
                         THEN $14 ELSE updated_at END \
                 WHERE id = $1 RETURNING {RA_FULL_COLS}"
            );
            sqlx::query_as(&sql)
                .bind(id)
                .bind(scope.stored(u.rubric_id)?)
                .bind(u.context_type)
                .bind(scope.stored(u.context_id)?)
                .bind(u.context_code)
                .bind(u.purpose)
                .bind(u.title)
                .bind(u.url)
                .bind(u.use_for_grading)
                .bind(u.hide_score_total)
                .bind(u.hide_points)
                .bind(u.hide_outcome_results)
                .bind(u.bookmarked)
                .bind(u.now)
                .fetch_one(&mut *scope.tx)
                .await
        }
        None => {
            let sql = format!(
                "INSERT INTO rubric_associations \
                 (rubric_id, association_type, association_id, context_type, context_id, \
                  context_code, root_account_id, purpose, title, url, use_for_grading, \
                  hide_score_total, hide_points, hide_outcome_results, bookmarked, \
                  workflow_state, created_at, updated_at) \
                 VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14, $15, \
                         'active', $16, $16) \
                 RETURNING {RA_FULL_COLS}"
            );
            sqlx::query_as(&sql)
                .bind(scope.stored(u.rubric_id)?)
                .bind(u.association_type)
                .bind(scope.stored(u.association_id)?)
                .bind(u.context_type)
                .bind(scope.stored(u.context_id)?)
                .bind(u.context_code)
                .bind(scope.stored(u.root_account_id)?)
                .bind(u.purpose)
                .bind(u.title)
                .bind(u.url)
                .bind(u.use_for_grading)
                .bind(u.hide_score_total)
                .bind(u.hide_points)
                .bind(u.hide_outcome_results)
                .bind(u.bookmarked)
                .bind(u.now)
                .fetch_one(&mut *scope.tx)
                .await
        }
    }

    }?;
    __res.id = scope.returned(__res.id)?;
    __res.rubric_id = scope.returned(__res.rubric_id)?;
    __res.association_id = scope.returned(__res.association_id)?;
    __res.context_id = scope.returned(__res.context_id)?;
    __res.root_account_id = scope.returned_opt(__res.root_account_id)?;
    scope.tx.commit().await?;
    Ok(__res)
}

/// AbstractAssignment#duplicate clones its grading association, retaining
/// the rubric and skipping the points update. The new assignment has no
/// assessments to link and was already touched by its initial insert.
pub async fn duplicate_assignment_rubric(
    pool: &PgPool,
    source: i64,
    target: i64,
    now: NaiveDateTime,
) -> Result<(), Error> {
    let cloned: Option<(i64, String, i64, i64)> = { let mut scope = crate::shards::WriteScope::for_parent(pool, source).await?; let __r = sqlx::query_as(
        "INSERT INTO rubric_associations
         (rubric_id, association_id, association_type, use_for_grading, created_at,
          updated_at, title, summary_data, purpose, url, context_id, context_type,
          hide_score_total, bookmarked, context_code, hide_points, hide_outcome_results,
          root_account_id, workflow_state)
         SELECT rubric_id, $2, association_type, use_for_grading, $3, $3,
                title, summary_data, purpose, url, context_id, context_type,
                hide_score_total, COALESCE(bookmarked, TRUE), context_code, hide_points,
                hide_outcome_results, root_account_id, workflow_state
         FROM (SELECT * FROM rubric_associations
               WHERE association_type = 'Assignment' AND association_id = $1 AND purpose = 'grading'
               ORDER BY created_at, id LIMIT 1) original
         WHERE workflow_state = 'active'
         RETURNING rubric_id, context_type, context_id, root_account_id",
    )
    .bind(scope.stored(source)?)
    .bind(scope.stored(target)?)
    .bind(now)
    .fetch_optional(&mut *scope.tx)
    .await?; scope.tx.commit().await?; __r };
    if let Some((rid, kind, id, root)) = cloned {
        update_rubric_association_count(pool, rid, now).await?;
        let outcomes = rubric_aligned_outcome_ids(pool, rid).await?;
        sync_content_outcome_alignments(pool, "Assignment", target, &kind, id, root, &outcomes, now).await?;
    }
    Ok(())
}

/// `Rubric#update_association_count`'s `destroy if cnt == 0 &&
/// rubric_associations.none? && !public`: `Rubric#destroy` soft-deletes the
/// rubric, drops its criteria and its outcome alignment tags.
/// `courses.locale` and `account_id`, for the LLM shell rubric's title.
pub async fn course_locale_and_account(pool: &PgPool, course_id: i64) -> Result<(Option<String>, i64), Error> {
    sqlx::query_as("SELECT locale, account_id FROM courses WHERE id = $1")
        .bind(course_id)
        .fetch_one(pool)
        .await
}

/// The LLM shell rubric saves without a title outside test.
pub async fn clear_rubric_title(pool: &PgPool, rubric_id: i64) -> Result<(), Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, rubric_id).await?;
    let __res = {
    sqlx::query("UPDATE rubrics SET title = NULL WHERE id = $1")
        .bind(scope.stored(rubric_id)?)
        .execute(&mut *scope.tx)
        .await
        .map(|_| ())

    }?;
    scope.tx.commit().await?;
    Ok(__res)
}

pub async fn destroy_rubric_if_unused(pool: &PgPool, rubric_id: i64, now: NaiveDateTime) -> Result<bool, Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, rubric_id).await?;
    let unused: Option<bool> = sqlx::query_scalar(
        "SELECT NOT COALESCE(public, false) AND NOT EXISTS(SELECT 1 FROM rubric_associations \
           WHERE rubric_id = $1 AND workflow_state = 'active') \
         FROM rubrics WHERE id = $1 AND workflow_state <> 'deleted'",
    )
    .bind(scope.stored(rubric_id)?)
    .fetch_optional(&mut *scope.tx)
    .await?;
    if unused != Some(true) {
        return Ok(false);
    }
    sqlx::query("UPDATE rubrics SET workflow_state = 'deleted', updated_at = $2 WHERE id = $1")
        .bind(scope.stored(rubric_id)?)
        .bind(now)
        .execute(&mut *scope.tx)
        .await?;
    sqlx::query("DELETE FROM rubric_criteria WHERE rubric_id = $1")
        .bind(scope.stored(rubric_id)?)
        .execute(&mut *scope.tx)
        .await?;
    sqlx::query(
        "UPDATE content_tags SET workflow_state = 'deleted', updated_at = $2 \
         WHERE content_type = 'Rubric' AND content_id = $1 \
           AND tag_type = 'learning_outcome' AND workflow_state <> 'deleted'",

    )
    .bind(scope.stored(rubric_id)?)
    .bind(now)
    .execute(&mut *scope.tx)
    .await?;
    scope.tx.commit().await?;
    Ok(true)
}

pub async fn update_rubric_association_count(
    pool: &PgPool,
    rubric_id: i64,
    now: NaiveDateTime,
) -> Result<(i32, bool), Error> {
    let cnt: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM rubric_associations \
         WHERE rubric_id = $1 AND workflow_state = 'active' AND purpose = 'grading'",
    )
    .bind(rubric_id)
    .fetch_one(pool)
    .await?;
    let cnt_i32 = cnt as i32;
    let read_only = cnt > 1;
    { let mut scope = crate::shards::WriteScope::for_parent(pool, rubric_id).await?; let __r = sqlx::query(
        "UPDATE rubrics SET association_count = $2, read_only = $3, updated_at = $4 \
         WHERE id = $1",
    )
    .bind(scope.stored(rubric_id)?)
    .bind(cnt_i32)
    .bind(read_only)
    .bind(now)
    .execute(&mut *scope.tx)
    .await?; scope.tx.commit().await?; __r };
    Ok((cnt_i32, read_only))
}

pub async fn update_assignment_points_and_touch(
    pool: &PgPool,
    assignment_id: i64,
    new_points: Option<f64>,
    now: NaiveDateTime,
) -> Result<(), crate::assignment_versions::VersionError> {
    use crate::assignment_versions as av;
    let mut scope = crate::shards::WriteScope::for_parent(pool, assignment_id).await?;
    let Some(pts) = new_points else {
        sqlx::query("UPDATE assignments SET updated_at = $2 WHERE id = $1")
            .bind(scope.stored(assignment_id)?)
            .bind(now)
            .execute(&mut *scope.tx)
            .await?;
        scope.tx.commit().await?;
        return Ok(());
    };
    let course: i64 = sqlx::query_scalar(
        "UPDATE assignments SET points_possible = $2, updated_at = $3
         WHERE id = $1 RETURNING context_id",
    )
    .bind(scope.stored(assignment_id)?)
    .bind(pts)
    .bind(now)
    .fetch_one(&mut *scope.tx)
    .await?;
    let attrs = av::load_row_attrs(&mut scope.tx, "assignments", assignment_id).await?;
    let yaml = attrs.version_yaml(&[
        "id",
        "points_possible",
        "workflow_state",
        "final_grader_id",
        "grader_count",
        "grader_names_visible_to_final_grader",
        "grader_comments_visible_to_graders",
        "graders_anonymous_to_graders",
        "group_category_id",
        "turnitin_enabled",
        "vericite_enabled",
        "anonymous_grading",
        "moderated_grading",
        "lti_context_id",
        "title",
        "peer_review_count",
        "peer_reviews",
        "context_type",
    ]);
    av::insert_version(&mut scope.tx, assignment_id, &yaml, now).await?;
    let users: Vec<i64> = sqlx::query_scalar(
        "UPDATE submissions SET updated_at = $2
         WHERE assignment_id = $1 AND workflow_state <> 'deleted' RETURNING user_id",
    )
    .bind(scope.stored(assignment_id)?)
    .bind(now)
    .fetch_all(&mut *scope.tx)
    .await?;
    crate::courses_rows::touch_users(&mut scope.tx, &users, now).await?;
    scope.tx.commit().await?;
    crate::assignments_store::touch_assignment_group_of(pool, assignment_id, now).await?;
    crate::assignments_store::touch_course(pool, course, now).await?;
    Ok(())
}

/// `RubricAssociation#link_to_assessments`: an `update_all`, so no timestamps.
pub async fn link_unlinked_assessment_requests(
    pool: &PgPool,
    assignment_id: i64,
    rubric_association_id: i64,
    _now: NaiveDateTime,
) -> Result<(), Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, assignment_id).await?;
    let __res = {
    sqlx::query(
        "UPDATE assessment_requests \
         SET rubric_association_id = $2, workflow_state = 'assigned' \
         WHERE asset_type = 'Submission' AND rubric_association_id IS NULL \
           AND asset_id IN (SELECT id FROM submissions WHERE assignment_id = $1)",
    )
    .bind(scope.stored(assignment_id)?)
    .bind(scope.stored(rubric_association_id)?)
    .execute(&mut *scope.tx)
    .await
    .map(drop)

    }?;
    scope.tx.commit().await?;
    Ok(__res)
}

pub struct RubricCriterionInput {
    pub order: i32,
    pub description: String,
    pub long_description: String,
    pub points: f64,
    pub learning_outcome_id: Option<i64>,
    pub mastery_points: Option<f64>,
    pub ignore_for_scoring: bool,
    pub criterion_use_range: bool,
}

pub async fn reconcile_rubric_criteria(
    pool: &PgPool,
    rubric_id: i64,
    root_account_id: i64,
    user_id: i64,
    criteria: &[RubricCriterionInput],
    now: NaiveDateTime,
) -> Result<(), Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, root_account_id).await?;
    for c in criteria {
        let existing: Option<i64> = sqlx::query_scalar(
            "SELECT id FROM rubric_criteria WHERE rubric_id = $1 AND \"order\" = $2 LIMIT 1",
        )
        .bind(scope.stored(rubric_id)?)
        .bind(c.order)
        .fetch_optional(&mut *scope.tx)
        .await?;
        match existing {
            Some(id) => {
                sqlx::query(
                    "UPDATE rubric_criteria \
                     SET description = $2, long_description = $3, points = $4::numeric, \
                         learning_outcome_id = $5, mastery_points = $6::numeric, \
                         ignore_for_scoring = $7, criterion_use_range = $8, \
                         created_by_id = $9, updated_at = $10 \
                     WHERE id = $1",
                )
                .bind(id)
                .bind(&c.description)
                .bind(&c.long_description)
                .bind(c.points.to_string())
                .bind(c.learning_outcome_id)
                .bind(c.mastery_points.map(|m| m.to_string()))
                .bind(c.ignore_for_scoring)
                .bind(c.criterion_use_range)
                .bind(scope.stored(user_id)?)
                .bind(now)
                .execute(&mut *scope.tx)
                .await?;
            }
            None => {
                sqlx::query(
                    "INSERT INTO rubric_criteria \
                     (rubric_id, root_account_id, description, long_description, \"order\", \
                      points, criterion_use_range, learning_outcome_id, mastery_points, \
                      ignore_for_scoring, workflow_state, created_by_id, created_at, updated_at) \
                     VALUES ($1, $2, $3, $4, $5, $6::numeric, $7, $8, $9::numeric, $10, \
                             'active', $11, $12, $12)",
                )
                .bind(scope.stored(rubric_id)?)
                .bind(scope.stored(root_account_id)?)
                .bind(&c.description)
                .bind(&c.long_description)
                .bind(c.order)
                .bind(c.points.to_string())
                .bind(c.criterion_use_range)
                .bind(c.learning_outcome_id)
                .bind(c.mastery_points.map(|m| m.to_string()))
                .bind(c.ignore_for_scoring)
                .bind(scope.stored(user_id)?)
                .bind(now)
                .execute(&mut *scope.tx)
                .await?;
            }
        }
    }
    sqlx::query("DELETE FROM rubric_criteria WHERE rubric_id = $1 AND \"order\" > $2")
        .bind(scope.stored(rubric_id)?)
        .bind(criteria.len() as i32)
        .execute(&mut *scope.tx)
        .await?;
    scope.tx.commit().await?;
    Ok(())
}

/// The auditable (anonymous or moderated) assignment of each active
/// association of the rubric in the context, in association order.
pub async fn rubric_auditable_assignments_in_context(
    pool: &PgPool,
    rubric_id: i64,
    context_type: &str,
    context_id: i64,
) -> Result<Vec<i64>, Error> {
    sqlx::query_scalar(
        "SELECT a.id FROM rubric_associations ra \
         JOIN assignments a ON ra.association_type = 'Assignment' AND a.id = ra.association_id \
         WHERE ra.rubric_id = $1 AND ra.context_type = $2 AND ra.context_id = $3 \
           AND ra.workflow_state = 'active' \
           AND (COALESCE(a.anonymous_grading, false) OR COALESCE(a.moderated_grading, false)) \
         ORDER BY ra.id",
    )
    .bind(rubric_id)
    .bind(context_type)
    .bind(context_id)
    .fetch_all(pool)
    .await
}

pub async fn destroy_rubric_for_context(
    pool: &PgPool,
    rubric_id: i64,
    context_type: &str,
    context_id: i64,
    now: NaiveDateTime,
) -> Result<RubricFullRow, Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, context_id).await?;
    // Find associated assignments in this context so we clear their outcome alignments and touch them
    let assignment_ids: Vec<i64> = sqlx::query_scalar(
        "SELECT association_id FROM rubric_associations \
         WHERE rubric_id = $1 AND context_type = $2 AND context_id = $3 \
           AND workflow_state = 'active' AND association_type = 'Assignment'",
    )
    .bind(scope.stored(rubric_id)?)
    .bind(context_type)
    .bind(scope.stored(context_id)?)
    .fetch_all(&mut *scope.tx)
    .await?;

    sqlx::query(
        "UPDATE rubric_associations SET workflow_state = 'deleted', updated_at = $4 \
         WHERE rubric_id = $1 AND context_type = $2 AND context_id = $3 \
           AND workflow_state = 'active'",
    )
    .bind(scope.stored(rubric_id)?)
    .bind(context_type)
    .bind(scope.stored(context_id)?)
    .bind(now)
    .execute(&mut *scope.tx)
    .await?;

    if !assignment_ids.is_empty() {
        sqlx::query(
            "UPDATE content_tags SET workflow_state = 'deleted', updated_at = $2 \
             WHERE content_type = 'Assignment' AND content_id = ANY($1) \
               AND tag_type = 'learning_outcome' AND workflow_state <> 'deleted'",
        )
        .bind(&assignment_ids)
        .bind(now)
        .execute(&mut *scope.tx)
        .await?;
        sqlx::query("UPDATE assignments SET updated_at = $2 WHERE id = ANY($1)")
            .bind(&assignment_ids)
            .bind(now)
            .execute(&mut *scope.tx)
            .await?;
    }

    let remaining_bookmarked: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM rubric_associations \
         WHERE rubric_id = $1 AND workflow_state = 'active' AND bookmarked = true)",
    )
    .bind(scope.stored(rubric_id)?)
    .fetch_one(&mut *scope.tx)
    .await?;

    if !remaining_bookmarked {
        sqlx::query(
            "UPDATE rubrics SET workflow_state = 'deleted', updated_at = $2 WHERE id = $1",
        )
        .bind(scope.stored(rubric_id)?)
        .bind(now)
        .execute(&mut *scope.tx)
        .await?;
        sqlx::query(
            "UPDATE rubric_associations SET workflow_state = 'deleted', updated_at = $2 \
             WHERE rubric_id = $1 AND workflow_state = 'active'",
        )
        .bind(scope.stored(rubric_id)?)
        .bind(now)
        .execute(&mut *scope.tx)
        .await?;
        sqlx::query("DELETE FROM rubric_criteria WHERE rubric_id = $1")
            .bind(scope.stored(rubric_id)?)
            .execute(&mut *scope.tx)
            .await?;
        sqlx::query(
            "UPDATE content_tags SET workflow_state = 'deleted', updated_at = $2 \
             WHERE content_type = 'Rubric' AND content_id = $1 \
               AND tag_type = 'learning_outcome' AND workflow_state <> 'deleted'",
        )
        .bind(scope.stored(rubric_id)?)
        .bind(now)
        .execute(&mut *scope.tx)
        .await?;
    }

    let grading_cnt: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM rubric_associations \
         WHERE rubric_id = $1 AND workflow_state = 'active' AND purpose = 'grading'",
    )
    .bind(scope.stored(rubric_id)?)
    .fetch_one(&mut *scope.tx)
    .await?;
    let sql = format!(
        "UPDATE rubrics SET association_count = $2, read_only = $3, updated_at = $4 \
         WHERE id = $1 RETURNING {RUBRIC_FULL_COLS}"
    );
    let updated: RubricFullRow = sqlx::query_as(&sql)
        .bind(scope.stored(rubric_id)?)
        .bind(grading_cnt as i32)
        .bind(grading_cnt > 1)
        .bind(now)
        .fetch_one(&mut *scope.tx)
        .await?;

    let mut __res = updated;
    __res.id = scope.returned(__res.id)?;
    __res.user_id = scope.returned_opt(__res.user_id)?;
    __res.rubric_id = scope.returned_opt(__res.rubric_id)?;
    __res.context_id = scope.returned(__res.context_id)?;
    __res.root_account_id = scope.returned_opt(__res.root_account_id)?;
    __res.rubric_imports_id = scope.returned_opt(__res.rubric_imports_id)?;
    scope.tx.commit().await?;
    Ok(__res)
}

pub async fn user_ids_by_sis_user_ids(
    pool: &PgPool,
    root_account_id: i64,
    sis_ids: &[String],
) -> Result<Vec<(String, i64)>, Error> {
    if sis_ids.is_empty() {
        return Ok(vec![]);
    }
    sqlx::query_as(
        "SELECT sis_user_id, user_id
         FROM pseudonyms
         WHERE account_id = $1
           AND sis_user_id = ANY($2)
           AND workflow_state <> 'deleted'
         ORDER BY id ASC",
    )
    .bind(root_account_id)
    .bind(sis_ids)
    .fetch_all(pool)
    .await
}

pub async fn align_live_assessment_outcome(
    pool: &PgPool,
    course_id: i64,
    root_account_id: i64,
    assessment_id: i64,
    outcome_id: i64,
    title: &str,
    mastery_score: Option<f64>,
    now: NaiveDateTime,
) -> Result<i64, Error> {
    let existing: Option<i64> = sqlx::query_scalar(
        "SELECT id FROM content_tags
         WHERE content_type = 'LiveAssessments::Assessment'
           AND content_id = $1
           AND context_type = 'Course'
           AND context_id = $2
           AND learning_outcome_id = $3
           AND tag_type = 'learning_outcome'
           AND workflow_state <> 'deleted'
         ORDER BY id ASC LIMIT 1",
    )
    .bind(assessment_id)
    .bind(course_id)
    .bind(outcome_id)
    .fetch_optional(pool)
    .await?;

    if let Some(tag_id) = existing {
        { let mut scope = crate::shards::WriteScope::for_parent(pool, course_id).await?; let __r = sqlx::query(
            "UPDATE content_tags
             SET tag = 'none', mastery_score = COALESCE($2, mastery_score), updated_at = $3
             WHERE id = $1",
        )
        .bind(scope.stored(tag_id)?)
        .bind(mastery_score)
        .bind(now)
        .execute(&mut *scope.tx)
        .await?; scope.tx.commit().await?; __r };
        Ok(tag_id)
    } else {
        { let mut scope = crate::shards::WriteScope::for_parent(pool, course_id).await?; let local_course = scope.stored(course_id)?; let context_code = format!("course_{local_course}"); let __raw = sqlx::query_scalar(
            "INSERT INTO content_tags
               (content_id, content_type, context_id, context_type, title, tag,
                tag_type, learning_outcome_id, context_code, mastery_score,
                workflow_state, root_account_id, created_at, updated_at)
             VALUES ($1, 'LiveAssessments::Assessment', $2, 'Course', $3, 'none',
                     'learning_outcome', $4, $5, $6,
                     'active', $7, $8, $8)
             RETURNING id",
        )
        .bind(scope.stored(assessment_id)?)
        .bind(local_course)
        .bind(title)
        .bind(scope.stored(outcome_id)?)
        .bind(&context_code)
        .bind(mastery_score)
        .bind(scope.stored(root_account_id)?)
        .bind(now)
        .fetch_one(&mut *scope.tx)
        .await?; let __r = scope.returned(__raw)?; scope.tx.commit().await?; Ok(__r) }
    }
}

/// Other grading `rubric_associations` on the same object, `(id, rubric_id)`,
/// that `RubricAssociation#assert_uniqueness` destroys.
pub async fn other_grading_rubric_associations(
    pool: &PgPool,
    assoc_type: &str,
    assoc_id: i64,
    exclude_id: Option<i64>,
) -> Result<Vec<(i64, i64)>, Error> {
    sqlx::query_as(
        "SELECT id, rubric_id FROM rubric_associations \
         WHERE association_type = $1 AND association_id = $2 AND purpose = 'grading' \
           AND id IS DISTINCT FROM $3 ORDER BY id",
    )
    .bind(assoc_type)
    .bind(assoc_id)
    .bind(exclude_id)
    .fetch_all(pool)
    .await
}

/// Whether any `learning_outcome_results` point at these associations.
/// `assert_uniqueness`: unlink assessments, destroy the outcome
/// results and return the affected course/student pairs for after_commit.
pub async fn destroy_rubric_association_permanently(
    pool: &PgPool,
    id: i64,
    now: NaiveDateTime,
) -> Result<Vec<(i64, i64)>, Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, id).await?;
    let local_id = scope.stored(id)?;
    sqlx::query("UPDATE rubric_assessments SET rubric_association_id = NULL WHERE rubric_association_id = $1")
        .bind(local_id)
        .execute(&mut *scope.tx)
        .await?;
    sqlx::query("UPDATE assessment_requests SET rubric_association_id = NULL WHERE rubric_association_id = $1")
        .bind(local_id)
        .execute(&mut *scope.tx)
        .await?;
    sqlx::query(
        "DELETE FROM learning_outcome_question_results q
         USING learning_outcome_results r
         WHERE r.association_type = 'RubricAssociation' AND r.association_id = $1
           AND q.learning_outcome_result_id = r.id",
    )
    .bind(local_id)
    .execute(&mut *scope.tx)
    .await?;
    let pairs: Vec<(i64, i64)> = sqlx::query_as(
        "WITH deleted AS (
           UPDATE learning_outcome_results SET workflow_state = 'deleted', updated_at = $2
           WHERE association_type = 'RubricAssociation' AND association_id = $1 AND workflow_state <> 'deleted'
           RETURNING context_id, user_id
         ) SELECT DISTINCT context_id, user_id FROM deleted
           WHERE context_id IS NOT NULL AND user_id IS NOT NULL ORDER BY context_id, user_id",
    )
    .bind(local_id)
    .bind(now)
    .fetch_all(&mut *scope.tx)
    .await?;
    sqlx::query("DELETE FROM rubric_associations WHERE id = $1")
        .bind(local_id)
        .execute(&mut *scope.tx)
        .await?;
    let pairs = pairs
        .into_iter()
        .map(|(c, u)| Ok((scope.returned(c)?, scope.returned(u)?)))
        .collect::<Result<Vec<_>, Error>>()?;
    scope.tx.commit().await?;
    Ok(pairs)
}

#[derive(Debug, sqlx::FromRow)]
pub struct AssessmentRequestRow {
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

/// `rubric_association.assessment_requests` (Rails reads them with no ORDER BY).
pub async fn assessment_requests_for_association(pool: &PgPool, id: i64) -> Result<Vec<AssessmentRequestRow>, Error> {
    sqlx::query_as(
        "SELECT id, rubric_assessment_id, user_id, asset_id, asset_type, assessor_asset_id, assessor_asset_type,
                workflow_state, created_at, updated_at, uuid, rubric_association_id, assessor_id,
                peer_review_sub_assignment_id
         FROM assessment_requests WHERE rubric_association_id = $1 ORDER BY id",
    )
    .bind(id)
    .fetch_all(pool)
    .await
}

// ---- `RubricAssociationsController#destroy` ----

/// What `destroy`'s callbacks need of the associated assignment.
#[derive(Debug, sqlx::FromRow)]
pub struct RaDestroyAssignment {
    pub id: i64,
    pub points_possible: Option<f64>,
    pub anonymous_grading: Option<bool>,
    pub moderated_grading: Option<bool>,
}

pub async fn ra_destroy_assignment(pool: &PgPool, id: i64) -> Result<Option<RaDestroyAssignment>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, points_possible, anonymous_grading, moderated_grading FROM assignments WHERE id = $1",
    )
    .bind(id)
    .fetch_optional(pool)
    .await
}

/// `Canvas::SoftDeletable#destroy`: `workflow_state = "deleted"` and a save,
/// with `update_values` filling `bookmarked` and `context_code`.
pub async fn ra_soft_delete(pool: &PgPool, id: i64, now: NaiveDateTime) -> Result<(), sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, id).await?;
    let __res = {
    sqlx::query(
        "UPDATE rubric_associations SET workflow_state = 'deleted', updated_at = $2,
           bookmarked = CASE WHEN purpose = 'bookmark' OR bookmarked IS NULL THEN true ELSE bookmarked END,
           context_code = COALESCE(context_code, lower(context_type) || '_' || context_id)
         WHERE id = $1",
    )
    .bind(scope.stored(id)?)
    .bind(now)
    .execute(&mut *scope.tx)
    .await
    .map(drop)

    }?;
    scope.tx.commit().await?;
    Ok(__res)
}

/// `RubricAssociation.active.where(context:, rubric_id:).for_grading.count`
pub async fn ra_active_grading_count_in_context(
    pool: &PgPool,
    rubric_id: i64,
    context_type: &str,
    context_id: i64,
) -> Result<i64, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT COUNT(*) FROM rubric_associations WHERE (rubric_associations.workflow_state<>'deleted')
           AND context_id = $3 AND context_type = $2 AND rubric_id = $1 AND purpose = 'grading'",
    )
    .bind(rubric_id)
    .bind(context_type)
    .bind(context_id)
    .fetch_one(pool)
    .await
}

/// `RubricAssociation.active.for_purpose("bookmark").where(rubric_id:).first` exists
pub async fn ra_active_bookmark_exists(pool: &PgPool, rubric_id: i64) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM rubric_associations WHERE (rubric_associations.workflow_state<>'deleted')
           AND purpose = 'bookmark' AND rubric_id = $1)",
    )
    .bind(rubric_id)
    .fetch_one(pool)
    .await
}

/// Insert an `AnonymousOrModerationEvent` row for rubric association changes on
/// auditable (anonymous or moderated grading) assignments.
pub async fn insert_rubric_audit_event(
    pool: &PgPool,
    assignment_id: i64,
    user_id: i64,
    event_type: &str,
    payload_json: &str,
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, assignment_id).await?;
    let __res = {
    sqlx::query(
        "INSERT INTO anonymous_or_moderation_events
            (assignment_id, user_id, event_type, payload, created_at, updated_at)
         VALUES ($1, $2, $3, $4::jsonb, $5, $5)",
    )
    .bind(scope.stored(assignment_id)?)
    .bind(scope.stored(user_id)?)
    .bind(event_type)
    .bind(payload_json)
    .bind(now)
    .execute(&mut *scope.tx)
    .await
    .map(drop)

    }?;
    scope.tx.commit().await?;
    Ok(__res)
}

/// `assignment.active_rubric_association? ? assignment.rubric_association.rubric_id : nil`
pub async fn assignment_active_grading_rubric_id(
    pool: &PgPool,
    assignment_id: i64,
) -> Result<Option<i64>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT rubric_id FROM rubric_associations
         WHERE association_type = 'Assignment' AND association_id = $1
           AND purpose = 'grading' AND workflow_state = 'active'
         ORDER BY id ASC
         LIMIT 1",
    )
    .bind(assignment_id)
    .fetch_optional(pool)
    .await
}

/// Active auditable assignment IDs associated with `rubric_id` in `(context_type, context_id)`.
pub async fn rubric_auditable_assignment_ids_in_context(
    pool: &PgPool,
    rubric_id: i64,
    context_type: &str,
    context_id: i64,
) -> Result<Vec<i64>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT ra.association_id FROM rubric_associations ra
         INNER JOIN assignments a ON a.id = ra.association_id
         WHERE ra.rubric_id = $1 AND ra.context_type = $2 AND ra.context_id = $3
           AND ra.workflow_state = 'active' AND ra.association_type = 'Assignment'
           AND (COALESCE(a.anonymous_grading, FALSE) OR COALESCE(a.moderated_grading, FALSE))
         ORDER BY ra.id ASC",
    )
    .bind(rubric_id)
    .bind(context_type)
    .bind(context_id)
    .fetch_all(pool)
    .await
}

/// Check if a user exists (for `/users/:user_id/rubrics` and `/users/:user_id/rubric_associations`).
pub async fn user_exists_by_id(pool: &PgPool, user_id: i64) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM users WHERE id = $1)")
        .bind(user_id)
        .fetch_one(pool)
        .await
}

/// Basic user info for `/users/:user_id/rubrics` HTML pages.
#[derive(Debug, sqlx::FromRow)]
pub struct UserBasicRow {
    pub id: i64,
    pub name: Option<String>,
    pub short_name: Option<String>,
}

pub async fn find_user_basic(pool: &PgPool, user_id: i64) -> Result<Option<UserBasicRow>, sqlx::Error> {
    sqlx::query_as("SELECT id, name, short_name FROM users WHERE id = $1")
        .bind(user_id)
        .fetch_optional(pool)
        .await
}

/// Active `RubricAssociation` for `(rubric_id, context_type, context_id)` — used by `RubricsController#destroy`.
pub async fn find_active_assoc_for_rubric_destroy(
    pool: &PgPool,
    rubric_id: i64,
    context_type: &str,
    context_id: i64,
) -> Result<Option<RubricAssociationFullRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, rubric_id, association_id, association_type, use_for_grading, \
         created_at, updated_at, title, summary_data, purpose, url, context_id, \
         context_type, hide_score_total, bookmarked, context_code, hide_points, \
         hide_outcome_results, root_account_id, workflow_state \
         FROM rubric_associations \
         WHERE rubric_id = $1 AND context_type = $2 AND context_id = $3 \
           AND workflow_state <> 'deleted' \
         ORDER BY id ASC LIMIT 1",
    )
    .bind(rubric_id)
    .bind(context_type)
    .bind(context_id)
    .fetch_optional(pool)
    .await
}

/// Rubric is simply_versioned. The initial shell save skips versioning.
pub(crate) async fn version_rubric(
    tx: &mut Transaction<'_, Postgres>,
    id: i64,
    leading: &[&str],
    now: NaiveDateTime,
) -> Result<(), crate::assignment_versions::VersionError> {
    use crate::assignment_versions as av;
    let row = av::load_row_attrs(tx, "rubrics", id).await?;
    av::insert_typed_version(tx, "Rubric", id, &row.version_yaml(leading), i32::MAX, now).await?;
    Ok(())
}

/// Resolve an active course association before replaying a rubric assessment.
pub async fn assessment_course_association(
    pool: &sqlx::PgPool,
    assessment_id: i64,
) -> Result<Option<(i64, i64)>, sqlx::Error> {
    sqlx::query_as::<_, (i64, i64)>(
        "SELECT a.context_id,a.id FROM rubric_assessments r
         JOIN rubric_associations a ON a.id=r.rubric_association_id
         WHERE r.id=$1 AND a.context_type='Course' AND a.workflow_state='active'",
    )
    .bind(assessment_id)
    .fetch_optional(pool)
    .await
}
