//! Write queries for outcomes and rubrics tables:
//! `learning_outcomes`, `learning_outcome_groups`, `content_tags` (outcome links),
//! `outcome_proficiencies`, `outcome_proficiency_ratings`,
//! `user_lmgb_outcome_orderings`, `users.preferences` (LMGB settings),
//! `live_assessments_assessments`, `live_assessments_results`.

use chrono::NaiveDateTime;
use sqlx::{Error, PgPool, Postgres, Transaction};

use crate::outcomes_rubrics_rows::{
    ContentTagRow, GROUP_COLS, LearningOutcomeGroupRow, LearningOutcomeRow, LiveAssessmentRow,
    OUTCOME_COLS, OutcomeProficiencyRatingRow, OutcomeProficiencyRow, TAG_COLS,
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
    let mut tx: Transaction<'_, Postgres> = pool.begin().await?;
    let existing: Option<OutcomeProficiencyRow> = sqlx::query_as(
        "SELECT id, context_type, context_id, root_account_id, workflow_state \
         FROM outcome_proficiencies \
         WHERE context_type = $1 AND context_id = $2 LIMIT 1",
    )
    .bind(context_type)
    .bind(context_id)
    .fetch_optional(&mut *tx)
    .await?;

    let prof: OutcomeProficiencyRow = match existing {
        Some(p) => {
            sqlx::query_as(
                "UPDATE outcome_proficiencies SET workflow_state = 'active', updated_at = $2 \
                 WHERE id = $1 \
                 RETURNING id, context_type, context_id, root_account_id, workflow_state",
            )
            .bind(p.id)
            .bind(now)
            .fetch_one(&mut *tx)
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
            .bind(context_id)
            .bind(root_account_id)
            .bind(now)
            .fetch_one(&mut *tx)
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
    .fetch_all(&mut *tx)
    .await?;

    for (idx, r) in ratings.iter().enumerate() {
        if let Some(ex) = existing_ratings.get(idx) {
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
            .execute(&mut *tx)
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
            .bind(root_account_id)
            .bind(now)
            .execute(&mut *tx)
            .await?;
        }
    }
    if existing_ratings.len() > ratings.len() {
        let drop_ids: Vec<i64> = existing_ratings[ratings.len()..].iter().map(|r| r.id).collect();
        sqlx::query("DELETE FROM outcome_proficiency_ratings WHERE id = ANY($1)")
            .bind(&drop_ids)
            .execute(&mut *tx)
            .await?;
    }

    let final_ratings: Vec<OutcomeProficiencyRatingRow> = sqlx::query_as(
        "SELECT id, outcome_proficiency_id, description, points, mastery, color, workflow_state \
         FROM outcome_proficiency_ratings \
         WHERE outcome_proficiency_id = $1 AND workflow_state <> 'deleted' \
         ORDER BY points DESC, id ASC",
    )
    .bind(prof.id)
    .fetch_all(&mut *tx)
    .await?;

    tx.commit().await?;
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
    pool: &PgPool,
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
    pool: &PgPool,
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
    pool: &PgPool,
    context: Option<(&str, i64)>,
    parent_id: Option<i64>,
    root_group_id: Option<i64>,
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
         (context_type, context_id, learning_outcome_group_id, root_learning_outcome_group_id, \
          title, description, vendor_guid, root_account_id, workflow_state, created_at, updated_at) \
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, 'active', $9, $9) \
         RETURNING {GROUP_COLS}"
    );
    sqlx::query_as(&sql)
        .bind(ct)
        .bind(cid)
        .bind(parent_id)
        .bind(root_group_id)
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
        .fetch_optional(pool)
        .await?;
        cur = parent.and_then(|(p,)| p);
    }
    Ok(())
}

pub async fn create_outcome_link(
    pool: &PgPool,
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
    let mut tx = pool.begin().await?;
    sqlx::query("UPDATE content_tags SET workflow_state = 'deleted', updated_at = $2 WHERE id = $1")
        .bind(tag_id)
        .bind(now)
        .execute(&mut *tx)
        .await?;
    if let Some(oid) = destroy_outcome_id {
        sqlx::query(
            "UPDATE content_tags SET workflow_state = 'deleted', updated_at = $2 \
             WHERE tag_type = 'learning_outcome_association' AND content_id = $1 AND workflow_state <> 'deleted'",
        )
        .bind(oid)
        .bind(now)
        .execute(&mut *tx)
        .await?;
        sqlx::query(
            "UPDATE content_tags SET workflow_state = 'deleted', updated_at = $2 \
             WHERE tag_type = 'learning_outcome' AND learning_outcome_id = $1 AND workflow_state <> 'deleted'",
        )
        .bind(oid)
        .bind(now)
        .execute(&mut *tx)
        .await?;
        sqlx::query(
            "UPDATE learning_outcomes SET workflow_state = 'deleted', updated_at = $2 WHERE id = $1",
        )
        .bind(oid)
        .bind(now)
        .execute(&mut *tx)
        .await?;
    }
    tx.commit().await?;
    Ok(())
}

pub async fn soft_delete_outcome_group(
    pool: &PgPool,
    group_id: i64,
    now: NaiveDateTime,
) -> Result<(), Error> {
    sqlx::query(
        "UPDATE learning_outcome_groups SET workflow_state = 'deleted', updated_at = $2 WHERE id = $1",
    )
    .bind(group_id)
    .bind(now)
    .execute(pool)
    .await?;
    Ok(())
}

// ---- User LMGB Outcome Ordering & Preferences ----

pub async fn set_lmgb_outcome_ordering(
    pool: &PgPool,
    root_account_id: i64,
    user_id: i64,
    course_id: i64,
    entries: &[(i64, i32)],
    now: NaiveDateTime,
) -> Result<(), Error> {
    let mut tx = pool.begin().await?;
    sqlx::query("DELETE FROM user_lmgb_outcome_orderings WHERE user_id = $1 AND course_id = $2")
        .bind(user_id)
        .bind(course_id)
        .execute(&mut *tx)
        .await?;
    for &(outcome_id, position) in entries {
        sqlx::query(
            "INSERT INTO user_lmgb_outcome_orderings \
             (root_account_id, user_id, course_id, learning_outcome_id, position, created_at, updated_at) \
             VALUES ($1, $2, $3, $4, $5, $6, $6) \
             ON CONFLICT (user_id, course_id, learning_outcome_id) DO NOTHING",
        )
        .bind(root_account_id)
        .bind(user_id)
        .bind(course_id)
        .bind(outcome_id)
        .bind(position)
        .bind(now)
        .execute(&mut *tx)
        .await?;
    }
    tx.commit().await?;
    Ok(())
}

pub async fn update_user_preferences(
    pool: &PgPool,
    user_id: i64,
    preferences_yaml: &str,
    now: NaiveDateTime,
) -> Result<(), Error> {
    sqlx::query("UPDATE users SET preferences = $2, updated_at = $3 WHERE id = $1")
        .bind(user_id)
        .bind(preferences_yaml)
        .bind(now)
        .execute(pool)
        .await?;
    Ok(())
}

pub async fn upsert_user_preference_value(
    pool: &PgPool,
    user_id: i64,
    key: &str,
    sub_key: &str,
    value_yaml: &str,
) -> Result<(), Error> {
    sqlx::query(
        "INSERT INTO public.user_preference_values (user_id, key, sub_key, value) \
         VALUES ($1, $2, $3, $4) \
         ON CONFLICT (user_id, key, sub_key) DO UPDATE SET value = EXCLUDED.value",
    )
    .bind(user_id)
    .bind(key)
    .bind(sub_key)
    .bind(value_yaml)
    .execute(pool)
    .await?;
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
            sqlx::query_as(
                "UPDATE live_assessments_assessments SET title = $2, updated_at = $3 \
                 WHERE id = $1 \
                 RETURNING id, key, title, context_id, context_type, created_at, updated_at",
            )
            .bind(a.id)
            .bind(title)
            .bind(now)
            .fetch_one(pool)
            .await
        }
        None => {
            sqlx::query_as(
                "INSERT INTO live_assessments_assessments \
                 (context_type, context_id, key, title, created_at, updated_at) \
                 VALUES ($1, $2, $3, $4, $5, $5) \
                 RETURNING id, key, title, context_id, context_type, created_at, updated_at",
            )
            .bind(context_type)
            .bind(context_id)
            .bind(key)
            .bind(title)
            .bind(now)
            .fetch_one(pool)
            .await
        }
    }
}
