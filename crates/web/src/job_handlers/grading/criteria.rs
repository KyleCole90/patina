//! RubricLLMService preserves outcome-only rubrics without calling Cedar.
//! In the open-source distribution CedarClient has no conversation method
//! and Rubric's CedarLimitReachedError rescue references an absent plugin.
use super::{Call, Env, JobError, R, capture, dates::field};
use canvas_core::yaml;
use canvas_jobs::progress;
use canvas_web_grading::routes::gradebook::can_edit_rubric;

fn number(v: &R) -> Option<f64> {
    match v {
        R::Float(f) => Some(*f),
        R::Int(i) => Some(*i as f64),
        R::Str(s) => s.parse().ok(),
        _ => None,
    }
}
fn normalize(value: &mut R) {
    let entries = match value {
        R::Hash(entries) | R::HashWithIndifferentAccess(entries) => entries,
        _ => return,
    };
    for (key, v) in entries {
        if let R::Str(s) = key {
            *key = R::Symbol(std::mem::take(s))
        }
        let R::Symbol(name) = key else { continue };
        match name.as_str() {
            "criterion_use_range" | "ignore_for_scoring" | "generated" if !matches!(v, R::Nil) => {
                *v = match v {
                    R::Str(s) if s.is_empty() => R::Nil,
                    R::Str(s) => R::Bool(!matches!(
                        s.to_ascii_lowercase().as_str(),
                        "f" | "false" | "0" | "off"
                    )),
                    _ => R::Bool(!matches!(v, R::Bool(false) | R::Int(0))),
                }
            }
            "points" | "mastery_points" if !matches!(v, R::Nil) => {
                *v = R::Float(number(v).unwrap_or_default())
            }
            "id" | "criterion_id" => {
                if let R::Int(id) = v {
                    *v = R::Str(id.to_string())
                }
            }
            "ratings" => {
                if let R::Hash(fields) | R::HashWithIndifferentAccess(fields) = v {
                    *v = R::Array(std::mem::take(fields).into_iter().map(|(_, v)| v).collect())
                }
                if let R::Array(ratings) = v {
                    ratings.iter_mut().for_each(normalize)
                }
            }
            _ => {}
        }
    }
}

fn outcome_only(regen: &R, generate: &R) -> Option<Vec<R>> {
    if field(regen, "criterion_id").is_some_and(|v| !matches!(v, R::Nil)) {
        return None;
    }
    let mut criteria = match field(regen, "criteria") {
        Some(R::Array(items)) => items.clone(),
        Some(R::Nil) | None => return Some(Vec::new()),
        _ => return None,
    };
    if criteria.is_empty() {
        return Some(criteria);
    }
    let total = field(generate, "total_points")
        .and_then(number)
        .unwrap_or(100.);
    let round = |n: f64| (n * 100.).round() / 100.;
    let count = criteria.len();
    let each = round(total / count as f64);
    for (i, c) in criteria.iter_mut().enumerate() {
        if matches!(field(c, "learning_outcome_id"), None | Some(R::Nil)) {
            return None;
        }
        normalize(c);
        let R::Hash(fields) = c else { return None };
        let mut set = |key: &str, val: R, default: bool| {
            if let Some((_, v)) = fields
                .iter_mut()
                .find(|(k, _)| matches!(k,R::Symbol(s) if s==key))
            {
                if !default || matches!(v, R::Nil) {
                    *v = val
                }
            } else {
                fields.push((R::Symbol(key.into()), val))
            }
        };
        set("generated", R::Bool(false), true);
        set(
            "points",
            R::Float(if i + 1 == count {
                round(total - each * i as f64)
            } else {
                each
            }),
            false,
        );
    }
    Some(criteria)
}

pub(super) async fn perform(env: &Env<'_>, call: &Call) -> Result<(), JobError> {
    let [
        R::ActiveRecord {
            class: p,
            id: progress,
        },
        R::ActiveRecord {
            class: c,
            id: course,
        },
        R::ActiveRecord {
            class: u,
            id: teacher,
        },
        assoc,
        options @ ..,
    ] = call.args.as_slice()
    else {
        return Err(JobError::new("Invalid rubric generation arguments"));
    };
    if p != "Progress" || c != "Course" || u != "User" {
        return Err(JobError::new("Invalid rubric generation context"));
    }
    if !can_edit_rubric(super::super::app(), env, *course, *teacher).await? {
        return Ok(());
    }
    if matches!(assoc,R::ActiveRecord{class,..} if class=="Assignment")
        && call.method == "process_regenerate_criteria_via_llm"
        && let [regen, generate] = options
        && let Some(criteria) = outcome_only(regen, generate)
    {
        let result = yaml::encode_ruby(&R::Hash(vec![(
            R::Symbol("criteria".into()),
            R::Array(criteria),
        )]));
        let mut conn = env.pool.acquire().await?;
        progress::set_results(&mut conn, *progress, &result, env.now()).await?;
        return Ok(());
    }
    let reason = "uninitialized constant Rubric::InstructureMiscPlugin";
    let message =
        format!("{reason} caused by undefined method 'conversation' for class CedarClient");
    capture::background(env, call, "evaluate", "NameError", &message).await?;
    Err(JobError::new(format!(
        "{reason}\n{}",
        std::backtrace::Backtrace::force_capture()
    )))
}
