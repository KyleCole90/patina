//! Row types, loader, and helpers for `LearningOutcome`, `Rubric`,
//! `RubricAssociation`, `LiveAssessments::Assessment`, and `LiveAssessments::Result`.

use std::collections::HashMap;

use sqlx::{FromRow, PgPool};

use crate::facts::{Account, Course, Facts};
use crate::ids::{AccountId, CourseId, UserId};
use crate::rules::Model;
use crate::Policy;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ContextRef {
    Account(AccountId),
    Course(CourseId),
    None,
}

impl ContextRef {
    pub fn parse(context_type: Option<&str>, context_id: Option<i64>) -> ContextRef {
        match (context_type, context_id) {
            (Some("Account"), Some(id)) => ContextRef::Account(AccountId(id)),
            (Some("Course"), Some(id)) => ContextRef::Course(CourseId(id)),
            _ => ContextRef::None,
        }
    }
}

/// Scope for loading outcomes/rubrics policy rows into `Facts`.
#[derive(Clone, Debug, Default)]
pub struct OutcomesRubricsScope {
    pub learning_outcomes: Vec<i64>,
    pub rubrics: Vec<i64>,
    pub rubric_associations: Vec<i64>,
    pub live_assessments: Vec<i64>,
    pub live_assessment_results: Vec<i64>,
}

/// Extra rows needed by outcomes and rubrics policy rules.
#[derive(Clone, Debug, Default)]
pub struct OutcomesRubricsFacts {
    pub learning_outcomes: HashMap<i64, LearningOutcome>,
    pub rubrics: HashMap<i64, Rubric>,
    pub rubric_associations: HashMap<i64, RubricAssociation>,
    pub live_assessments: HashMap<i64, LiveAssessment>,
    pub live_assessment_results: HashMap<i64, LiveAssessmentResult>,
}

#[derive(Clone, Debug)]
pub struct LearningOutcome {
    pub id: i64,
    pub context: ContextRef,
}

#[derive(Clone, Debug)]
pub struct Rubric {
    pub id: i64,
    pub context: ContextRef,
    pub read_only: bool,
    pub grading_association_count: i64,
}

#[derive(Clone, Debug)]
pub struct RubricAssociation {
    pub id: i64,
    pub context: ContextRef,
}

#[derive(Clone, Debug)]
pub struct LiveAssessment {
    pub id: i64,
    pub context: ContextRef,
}

#[derive(Clone, Debug)]
pub struct LiveAssessmentResult {
    pub id: i64,
    pub assessment_id: i64,
}

pub(crate) fn context_grants(
    p: &Policy<'_>,
    ctx: ContextRef,
    user: Option<UserId>,
    right: &str,
) -> bool {
    match ctx {
        ContextRef::Account(id) => {
            Account::right(right).is_some() && p.grants(p.account(id), user, right)
        }
        ContextRef::Course(id) => {
            Course::right(right).is_some() && p.grants(&p.facts.courses[&id], user, right)
        }
        ContextRef::None => false,
    }
}

#[derive(FromRow)]
struct ContextObjRow {
    id: i64,
    context_type: Option<String>,
    context_id: Option<i64>,
}

#[derive(FromRow)]
struct RubricRow {
    id: i64,
    context_type: Option<String>,
    context_id: Option<i64>,
    read_only: Option<bool>,
    grading_association_count: i64,
}

#[derive(FromRow)]
struct ResultRow {
    id: i64,
    assessment_id: i64,
}

/// Loads requested outcomes/rubrics policy rows into `facts.outcomes_rubrics`.
/// Callers should ensure the objects' context accounts/courses are loaded in `facts`.
pub async fn load(
    pool: &PgPool,
    facts: &mut Facts,
    scope: &OutcomesRubricsScope,
) -> Result<(), sqlx::Error> {
    if !scope.learning_outcomes.is_empty() {
        let rows: Vec<ContextObjRow> = sqlx::query_as(
            "SELECT id, context_type, context_id FROM learning_outcomes WHERE id = ANY($1)",
        )
        .bind(&scope.learning_outcomes)
        .fetch_all(pool)
        .await?;
        for r in rows {
            facts.outcomes_rubrics.learning_outcomes.insert(
                r.id,
                LearningOutcome {
                    id: r.id,
                    context: ContextRef::parse(r.context_type.as_deref(), r.context_id),
                },
            );
        }
    }

    if !scope.rubrics.is_empty() {
        let rows: Vec<RubricRow> = sqlx::query_as(
            "SELECT r.id, r.context_type, r.context_id, r.read_only,
                    (SELECT COUNT(*) FROM rubric_associations ra
                     WHERE ra.rubric_id = r.id
                       AND ra.workflow_state = 'active'
                       AND ra.purpose = 'grading') AS grading_association_count
             FROM rubrics r
             WHERE r.id = ANY($1)",
        )
        .bind(&scope.rubrics)
        .fetch_all(pool)
        .await?;
        for r in rows {
            facts.outcomes_rubrics.rubrics.insert(
                r.id,
                Rubric {
                    id: r.id,
                    context: ContextRef::parse(r.context_type.as_deref(), r.context_id),
                    read_only: r.read_only.unwrap_or(false),
                    grading_association_count: r.grading_association_count,
                },
            );
        }
    }

    if !scope.rubric_associations.is_empty() {
        let rows: Vec<ContextObjRow> = sqlx::query_as(
            "SELECT id, context_type, context_id FROM rubric_associations WHERE id = ANY($1)",
        )
        .bind(&scope.rubric_associations)
        .fetch_all(pool)
        .await?;
        for r in rows {
            facts.outcomes_rubrics.rubric_associations.insert(
                r.id,
                RubricAssociation {
                    id: r.id,
                    context: ContextRef::parse(r.context_type.as_deref(), r.context_id),
                },
            );
        }
    }

    let mut assessment_ids = scope.live_assessments.clone();
    if !scope.live_assessment_results.is_empty() {
        let rows: Vec<ResultRow> = sqlx::query_as(
            "SELECT id, assessment_id FROM live_assessments_results WHERE id = ANY($1)",
        )
        .bind(&scope.live_assessment_results)
        .fetch_all(pool)
        .await?;
        for r in rows {
            assessment_ids.push(r.assessment_id);
            facts.outcomes_rubrics.live_assessment_results.insert(
                r.id,
                LiveAssessmentResult {
                    id: r.id,
                    assessment_id: r.assessment_id,
                },
            );
        }
    }

    assessment_ids.sort_unstable();
    assessment_ids.dedup();
    if !assessment_ids.is_empty() {
        let rows: Vec<ContextObjRow> = sqlx::query_as(
            "SELECT id, context_type, context_id FROM live_assessments_assessments WHERE id = ANY($1)",
        )
        .bind(&assessment_ids)
        .fetch_all(pool)
        .await?;
        for r in rows {
            facts.outcomes_rubrics.live_assessments.insert(
                r.id,
                LiveAssessment {
                    id: r.id,
                    context: ContextRef::parse(r.context_type.as_deref(), r.context_id),
                },
            );
        }
    }

    Ok(())
}
