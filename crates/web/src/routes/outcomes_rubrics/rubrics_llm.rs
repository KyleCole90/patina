//! Batch 5 handlers:
//! - `POST /courses/{course_id}/rubrics/llm_criteria` (`RubricsController#llm_criteria`)
//! - `POST /courses/{course_id}/rubrics/llm_regenerate_criteria` (`RubricsController#llm_regenerate_criteria`)

use axum::extract::{Path, Request, State};
use axum::http::StatusCode;
use axum::response::Response;
use canvas_db::outcomes_rubrics_writes as wdb;
use canvas_jobs::progress as jprog;
use canvas_jobs::queue::{Strand, priority};
use canvas_jobs::ruby::{
    RubyOptions, RubyValue, Target as RubyTarget, progress_process_job, shard_id_from_default,
};
use canvas_policy::coursework_facts::{CourseworkScope, load as load_coursework};
use canvas_policy::ids::{CourseId, UserId};
use canvas_policy::outcomes_rubrics_facts::OutcomesRubricsScope;
use serde_json::json;

use super::common::{
    ContextObj, Outcome, Perm, ScopeKind, load_context, scope_for_context, unauthorized,
};
use crate::AppState;
use crate::api::{self, ApiError, Call, Fallback, Param};

const MAX_LLM_INPUT_CHARS: usize = 1000;
const ALLOWED_GENERATE_PARAMS: &[&str] = &[
    "criteria_count",
    "rating_count",
    "total_points",
    "use_range",
    "additional_prompt_info",
    "grade_level",
    "standard",
];

pub async fn llm_criteria(
    State(app): State<AppState>,
    Path(course_id): Path<String>,
    req: Request,
) -> Response {
    api::serve_json(app, req, move |call| llm_criteria_inner(call, course_id)).await
}

pub async fn llm_regenerate_criteria(
    State(app): State<AppState>,
    Path(course_id): Path<String>,
    req: Request,
) -> Response {
    api::serve_json(app, req, move |call| {
        llm_regenerate_criteria_inner(call, course_id)
    })
    .await
}

fn value_to_boolean(p: Option<&Param>) -> bool {
    match p {
        Some(Param::Bool(b)) => *b,
        Some(Param::Str(s) | Param::Num(s)) => {
            let low = s.trim().to_ascii_lowercase();
            !matches!(low.as_str(), "" | "0" | "f" | "false" | "off" | "no" | "n")
        }
        _ => false,
    }
}

fn param_as_string(p: &Param) -> Option<String> {
    p.text().map(str::to_string)
}

fn param_is_present(p: Option<&Param>) -> bool {
    match p {
        None | Some(Param::Null) => false,
        Some(Param::Str(s) | Param::Num(s)) => !s.trim().is_empty(),
        _ => true,
    }
}

fn param_to_ruby_value(p: &Param) -> RubyValue {
    match p {
        Param::Null => RubyValue::Nil,
        Param::Bool(b) => RubyValue::Bool(*b),
        Param::Num(s) => {
            if let Ok(i) = s.parse::<i64>() {
                RubyValue::Int(i)
            } else if let Ok(f) = s.parse::<f64>() {
                RubyValue::Float(f)
            } else {
                RubyValue::Str(s.clone())
            }
        }
        Param::Str(s) => RubyValue::Str(s.clone()),
        Param::List(items) => RubyValue::Array(items.iter().map(param_to_ruby_value).collect()),
        Param::Hash(map) => RubyValue::Hash(
            map.iter()
                .map(|(k, v)| (RubyValue::Str(k.clone()), param_to_ruby_value(v)))
                .collect(),
        ),
    }
}

fn parse_i64_param(p: &Param) -> Option<i64> {
    let s = p.text()?.trim();
    if let Ok(i) = s.parse::<i64>() {
        Some(i)
    } else {
        s.parse::<f64>().ok().map(|f| f as i64)
    }
}

fn parse_f64_param(p: &Param) -> Option<f64> {
    p.text()?.trim().parse::<f64>().ok()
}

#[derive(Clone, Debug)]
struct AssocObj {
    class_name: &'static str,
    id: i64,
}

async fn resolve_and_authorize_llm(
    call: &Call,
    raw_course_id: &str,
) -> Result<Result<(ContextObj, i64, AssocObj), Response>, Fallback> {
    let ctx = match load_context(call, ScopeKind::Course, Some(raw_course_id)).await? {
        Ok(c) => c,
        Err(res) => return Ok(Err(res)),
    };
    let ContextObj::Course(ref course) = ctx else {
        return Ok(Err(unauthorized(call)));
    };
    let Some(me_id) = call.ctx.login.as_ref().map(|l| l.user.id) else {
        return Ok(Err(unauthorized(call)));
    };
    let me = Some(UserId(me_id));

    let pool = call.ctx.app.db.default_pool();
    let mut perm =
        Perm::load(call, scope_for_context(&ctx, me), &OutcomesRubricsScope::default()).await?;

    let enhanced = perm
        .course_feature_enabled(course.id, "enhanced_rubrics")
        .await?;
    let ai = perm.course_feature_enabled(course.id, "ai_rubrics").await?;
    if !(enhanced && ai) {
        return Ok(Err(unauthorized(call)));
    }

    let Some(Param::Hash(ra_map)) = call.params.value("rubric_association") else {
        return Ok(Err(unauthorized(call)));
    };
    let a_type = ra_map.get("association_type").and_then(param_as_string);
    let a_id = ra_map.get("association_id").and_then(parse_i64_param);
    let (Some(a_type), Some(a_id)) = (a_type, a_id) else {
        return Ok(Err(unauthorized(call)));
    };

    let assoc = match a_type.as_str() {
        "Assignment" => {
            let Some(asg) = wdb::find_assignment_for_rubric(pool, a_id).await? else {
                return Ok(Err(unauthorized(call)));
            };
            let mut gscope = scope_for_context(&ctx, me);
            gscope.courses.push(CourseId(asg.context_id));
            let mut cw_scope = CourseworkScope::default();
            cw_scope.assignments.push(asg.id);
            let mut aperm = Perm::load(call, gscope, &OutcomesRubricsScope::default()).await?;
            load_coursework(pool, &mut aperm.facts, &cw_scope).await?;
            let (can_update, can_read) = aperm
                .ask(|p| {
                    let Some(a) = p.facts.coursework.assignments.get(&asg.id) else {
                        return (false, false);
                    };
                    (p.grants(a, me, "update"), p.grants(a, me, "read"))
                })
                .await?;
            let can_manage = aperm.context_grants(&ctx, me, "manage_rubrics").await?;
            if !(can_update || (can_read && can_manage)) {
                return Ok(Err(unauthorized(call)));
            }
            AssocObj {
                class_name: "Assignment",
                id: asg.id,
            }
        }
        "Course" => {
            if a_id != course.id {
                return Err(Fallback("llm cross-course association_object"));
            }
            let can_update = perm.context_grants(&ctx, me, "update").await?;
            let can_read = perm.context_grants(&ctx, me, "read").await?;
            let can_manage = perm.context_grants(&ctx, me, "manage_rubrics").await?;
            if !(can_update || (can_read && can_manage)) {
                return Ok(Err(unauthorized(call)));
            }
            AssocObj {
                class_name: "Course",
                id: course.id,
            }
        }
        _ => return Err(Fallback("llm unsupported association_type")),
    };

    Ok(Ok((ctx, me_id, assoc)))
}

fn validate_and_build_generate_options(
    call: &Call,
    blank_to_nil_additional: bool,
) -> Result<Vec<(RubyValue, RubyValue)>, Response> {
    let mut entries: Vec<(RubyValue, RubyValue)> = Vec::new();
    let map = match call.params.value("generate_options") {
        Some(Param::Hash(m)) => Some(m),
        _ => None,
    };

    let get = |k: &str| map.and_then(|m| m.get(k));

    if let Some(p) = get("criteria_count") {
        if param_is_present(Some(p)) {
            let v = parse_i64_param(p).unwrap_or(0);
            if !(2..=8).contains(&v) {
                return Err(call.error(ApiError::Json(
                    StatusCode::BAD_REQUEST,
                    json!({ "error": "criteria_count must be between 2 and 8 inclusive" }),
                )));
            }
        }
    }
    if let Some(p) = get("rating_count") {
        if param_is_present(Some(p)) {
            let v = parse_i64_param(p).unwrap_or(0);
            if !(2..=8).contains(&v) {
                return Err(call.error(ApiError::Json(
                    StatusCode::BAD_REQUEST,
                    json!({ "error": "rating_count must be between 2 and 8 inclusive" }),
                )));
            }
        }
    }
    if let Some(p) = get("total_points") {
        if param_is_present(Some(p)) {
            let v = parse_f64_param(p).unwrap_or(0.0);
            if v <= 0.0 {
                return Err(call.error(ApiError::Json(
                    StatusCode::BAD_REQUEST,
                    json!({ "error": "total_points must be greater than 0" }),
                )));
            }
        }
    }
    if let Some(p) = get("additional_prompt_info") {
        if let Some(s) = param_as_string(p) {
            if !s.trim().is_empty() && s.chars().count() > MAX_LLM_INPUT_CHARS {
                return Err(call.error(ApiError::Json(
                    StatusCode::BAD_REQUEST,
                    json!({ "error": format!("additional_prompt_info must be {MAX_LLM_INPUT_CHARS} characters or less") }),
                )));
            }
        }
    }
    if let Some(p) = get("standard") {
        if let Some(s) = param_as_string(p) {
            if !s.trim().is_empty() && s.chars().count() > MAX_LLM_INPUT_CHARS {
                return Err(call.error(ApiError::Json(
                    StatusCode::BAD_REQUEST,
                    json!({ "error": format!("standard must be {MAX_LLM_INPUT_CHARS} characters or less") }),
                )));
            }
        }
    }

    if let Some(m) = map {
        for &k in ALLOWED_GENERATE_PARAMS {
            if k == "use_range" {
                continue;
            }
            if let Some(v) = m.get(k) {
                if k == "additional_prompt_info" && blank_to_nil_additional {
                    if param_is_present(Some(v)) {
                        entries.push((RubyValue::Str(k.into()), param_to_ruby_value(v)));
                    } else {
                        entries.push((RubyValue::Str(k.into()), RubyValue::Nil));
                    }
                } else {
                    entries.push((RubyValue::Str(k.into()), param_to_ruby_value(v)));
                }
            }
        }
    }
    entries.push((
        RubyValue::Str("use_range".into()),
        RubyValue::Bool(value_to_boolean(get("use_range"))),
    ));
    if blank_to_nil_additional
        && !entries
            .iter()
            .any(|(k, _)| matches!(k, RubyValue::Str(s) if s == "additional_prompt_info"))
    {
        entries.push((RubyValue::Str("additional_prompt_info".into()), RubyValue::Nil));
    }

    Ok(entries)
}

async fn llm_criteria_inner(call: Call, raw_course_id: String) -> Outcome {
    let (ctx, me_id, assoc) = match resolve_and_authorize_llm(&call, &raw_course_id).await? {
        Ok(v) => v,
        Err(res) => return Ok(res),
    };
    let gen_entries = match validate_and_build_generate_options(&call, true) {
        Ok(e) => e,
        Err(res) => return Ok(res),
    };

    let ContextObj::Course(ref course) = ctx else {
        return Ok(unauthorized(&call));
    };
    let pool = call.ctx.app.db.default_pool();
    let now = call.ctx.clock.now_naive();
    let default_shard = canvas_db::default_shard_id(pool).await?;
    let shard_id = shard_id_from_default(default_shard);
    let domain_root_gid =
        default_shard * 10_000_000_000_000 + call.ctx.domain_root_account.id;

    let mut conn = pool.acquire().await?;
    let progress = jprog::create(
        &mut conn,
        "llm_rubric_generation",
        assoc.class_name,
        assoc.id,
        Some(me_id),
        now,
    )
    .await
    .map_err(|_| Fallback("llm_criteria progress create"))?;

    let opts = RubyOptions {
        priority: priority::HIGH,
        max_attempts: 3,
        strand: Strand::N(
            "Rubric.process_generate_criteria_via_llm".into(),
            Some(domain_root_gid.to_string()),
        ),
        shard_id,
        ..RubyOptions::default()
    };
    let args = vec![
        RubyValue::ActiveRecord {
            class: "Course".into(),
            id: course.id,
        },
        RubyValue::ActiveRecord {
            class: "User".into(),
            id: me_id,
        },
        RubyValue::ActiveRecord {
            class: assoc.class_name.into(),
            id: assoc.id,
        },
        RubyValue::Hash(gen_entries),
    ];
    progress_process_job(
        &mut conn,
        &progress,
        RubyTarget::Class("Rubric".into()),
        "process_generate_criteria_via_llm",
        args,
        Vec::new(),
        opts,
        false,
        now,
    )
    .await
    .map_err(|_| Fallback("llm_criteria enqueue"))?;
    drop(conn);

    Ok(call.json(progress.json(None, &call.origin)))
}

async fn llm_regenerate_criteria_inner(call: Call, raw_course_id: String) -> Outcome {
    let (ctx, me_id, assoc) = match resolve_and_authorize_llm(&call, &raw_course_id).await? {
        Ok(v) => v,
        Err(res) => return Ok(res),
    };

    const CRIT_FIELDS: &[&str] = &[
        "id",
        "description",
        "long_description",
        "points",
        "criterion_use_range",
        "learning_outcome_id",
        "ignore_for_scoring",
        "mastery_points",
        "generated",
    ];
    const RATING_FIELDS: &[&str] = &[
        "id",
        "criterion_id",
        "description",
        "long_description",
        "points",
    ];

    let mut criteria_ruby: Vec<RubyValue> = Vec::new();
    if let Some(Param::Hash(cmap)) = call.params.value("criteria") {
        for (_k, v) in cmap {
            if let Param::Hash(crit) = v {
                let mut centries: Vec<(RubyValue, RubyValue)> = Vec::new();
                for &f in CRIT_FIELDS {
                    if let Some(fv) = crit.get(f) {
                        centries.push((RubyValue::Str(f.into()), param_to_ruby_value(fv)));
                    }
                }
                if let Some(Param::List(ratings)) = crit.get("ratings") {
                    let mut rlist: Vec<RubyValue> = Vec::new();
                    for rv in ratings {
                        if let Param::Hash(rmap) = rv {
                            let mut rentries: Vec<(RubyValue, RubyValue)> = Vec::new();
                            for &rf in RATING_FIELDS {
                                if let Some(rfv) = rmap.get(rf) {
                                    rentries.push((
                                        RubyValue::Str(rf.into()),
                                        param_to_ruby_value(rfv),
                                    ));
                                }
                            }
                            rlist.push(RubyValue::Hash(rentries));
                        }
                    }
                    centries.push((RubyValue::Str("ratings".into()), RubyValue::Array(rlist)));
                }
                criteria_ruby.push(RubyValue::Hash(centries));
            }
        }
    }
    if criteria_ruby.is_empty() {
        return Ok(call.error(ApiError::Json(
            StatusCode::BAD_REQUEST,
            json!({ "error": "criteria must be provided" }),
        )));
    }

    let mut regen_entries: Vec<(RubyValue, RubyValue)> = Vec::new();
    if let Some(Param::Hash(rmap)) = call.params.value("regenerate_options") {
        if let Some(p) = rmap.get("additional_user_prompt") {
            if let Some(s) = param_as_string(p) {
                if !s.trim().is_empty() && s.chars().count() > MAX_LLM_INPUT_CHARS {
                    return Ok(call.error(ApiError::Json(
                        StatusCode::BAD_REQUEST,
                        json!({ "error": format!("additional_user_prompt must be {MAX_LLM_INPUT_CHARS} characters or less") }),
                    )));
                }
            }
        }
        for k in ["criterion_id", "additional_user_prompt"] {
            if let Some(v) = rmap.get(k) {
                regen_entries.push((RubyValue::Str(k.into()), param_to_ruby_value(v)));
            }
        }
    }
    regen_entries.push((
        RubyValue::Str("criteria".into()),
        RubyValue::Array(criteria_ruby),
    ));

    let gen_entries = match validate_and_build_generate_options(&call, false) {
        Ok(e) => e,
        Err(res) => return Ok(res),
    };

    let ContextObj::Course(ref course) = ctx else {
        return Ok(unauthorized(&call));
    };
    let pool = call.ctx.app.db.default_pool();
    let now = call.ctx.clock.now_naive();
    let default_shard = canvas_db::default_shard_id(pool).await?;
    let shard_id = shard_id_from_default(default_shard);
    let domain_root_gid =
        default_shard * 10_000_000_000_000 + call.ctx.domain_root_account.id;

    let mut conn = pool.acquire().await?;
    let progress = jprog::create(
        &mut conn,
        "llm_rubric_regeneration",
        assoc.class_name,
        assoc.id,
        Some(me_id),
        now,
    )
    .await
    .map_err(|_| Fallback("llm_regenerate_criteria progress create"))?;

    let opts = RubyOptions {
        priority: priority::HIGH,
        max_attempts: 3,
        strand: Strand::N(
            "Rubric.process_regenerate_criteria_via_llm".into(),
            Some(domain_root_gid.to_string()),
        ),
        shard_id,
        ..RubyOptions::default()
    };
    let args = vec![
        RubyValue::ActiveRecord {
            class: "Course".into(),
            id: course.id,
        },
        RubyValue::ActiveRecord {
            class: "User".into(),
            id: me_id,
        },
        RubyValue::ActiveRecord {
            class: assoc.class_name.into(),
            id: assoc.id,
        },
        RubyValue::Hash(regen_entries),
        RubyValue::Hash(gen_entries),
    ];
    progress_process_job(
        &mut conn,
        &progress,
        RubyTarget::Class("Rubric".into()),
        "process_regenerate_criteria_via_llm",
        args,
        Vec::new(),
        opts,
        false,
        now,
    )
    .await
    .map_err(|_| Fallback("llm_regenerate_criteria enqueue"))?;
    drop(conn);

    Ok(call.json(progress.json(None, &call.origin)))
}
