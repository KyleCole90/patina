//! `Course#grading_standard_or_default` and `Course#score_to_grade`.

use canvas_db::grading_config_rows;
use serde_json::{Value, json};

use super::super::ops_grading::{DEFAULT_GRADING_SCHEME, course_has_restrict_quantitative_data, parse_standard_data_local};
use super::super::raised::db_err;
use crate::api::Fallback;

/// A course's grading scheme and whether its scores map to grades.
pub(super) struct Scheme {
    /// `grading_standard_enabled? || restrict_quantitative_data?`
    grades: bool,
    rows: Vec<(String, f64)>,
    points_based: bool,
    scaling_factor: f64,
}

impl Scheme {
    pub(super) async fn load(pool: &canvas_db::PgPool, course_id: i64, account_id: i64, course_state: &str) -> Result<Self, Fallback> {
        let course_gs = canvas_db::graphql_grading::course_grading_standard_row(pool, course_id)
            .await
            .map_err(db_err)?
            .and_then(|r| r.grading_standard_id);
        let mut gs_id = course_gs;
        if gs_id.is_none() && course_state != "completed" {
            for acct in grading_config_rows::account_chain(pool, account_id).await.map_err(db_err)? {
                if let Some(id) = acct.grading_standard_id {
                    gs_id = Some(id);
                    break;
                }
            }
        }
        let restrict_qd = course_has_restrict_quantitative_data(pool, course_id, account_id).await?;
        let default = || (DEFAULT_GRADING_SCHEME.iter().map(|(k, v)| ((*k).to_string(), *v)).collect(), false, 100.0);
        let (rows, points_based, scaling_factor) = match gs_id.filter(|&id| id > 0) {
            Some(id) => match grading_config_rows::standard(pool, id).await.map_err(db_err)? {
                Some(s) => match parse_standard_data_local(s.data.as_deref(), s.version) {
                    Some(rows) => (rows, s.points_based, s.scaling_factor),
                    None => default(),
                },
                None => default(),
            },
            None => default(),
        };
        Ok(Self { grades: gs_id.is_some() || restrict_qd, rows, points_based, scaling_factor })
    }

    /// `course.score_to_grade(score)`.
    pub(super) fn grade(&self, score: Option<f64>) -> Value {
        match score {
            Some(s) if self.grades => grading_config_rows::score_to_grade(&self.rows, self.points_based, self.scaling_factor, s)
                .map_or(Value::Null, Value::String),
            _ => Value::Null,
        }
    }

    /// `gradingStandard { data { letterGrade baseValue } }`.
    pub(super) fn data(&self) -> Value {
        Value::Array(
            self.rows
                .iter()
                .map(|(letter, base)| json!({"__typename": "GradingStandardItem", "letterGrade": letter, "baseValue": base}))
                .collect(),
        )
    }
}
