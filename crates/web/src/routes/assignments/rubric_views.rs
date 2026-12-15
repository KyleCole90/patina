//! Active rubric HTML + enhanced rubrics ENV + `assignments#rubric` partial.

use std::collections::HashSet;

use axum::http::header::CONTENT_TYPE;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use canvas_core::yaml::Value as YamlVal;
use canvas_db::assignments_store as store;
use canvas_db::serializer_assignment_rows as adb;
use canvas_db::speedgrader_rows as sgdb;
use chrono::NaiveDateTime;
use minijinja::{Environment, context};
use serde_json::{Map, Value, json};
use canvas_db::PgPool;

use crate::api::Fallback;
use crate::page::CourseShell;

pub(crate) struct ActiveRubricCtx {
    pub assoc: sgdb::SgRubricAssociation,
    pub rubric: sgdb::SgRubric,
    pub assessments_count: i64,
    pub can_update_assoc: bool,
    pub can_delete_assoc: bool,
    pub can_update_rubric: bool,
    pub data_json: Value,
}

fn json_number_f64(f: f64) -> Value {
    if !f.is_finite() {
        return Value::Null;
    }
    json!(f)
}

fn format_rubric_num(f: f64) -> String {
    if !f.is_finite() {
        return "0".into();
    }
    if (f - f.round()).abs() < 1e-9 {
        format!("{}", f.round() as i64)
    } else {
        let s = format!("{:.2}", f);
        s.trim_end_matches('0').trim_end_matches('.').to_string()
    }
}

fn format_rubric_num_raw(f: f64) -> String {
    if !f.is_finite() {
        return "0".into();
    }
    if (f - f.round()).abs() < 1e-9 {
        format!("{:.1}", f)
    } else {
        format!("{}", f)
    }
}

/// `I18n.n` (`number_to_delimited`) on a number already printed the Ruby way.
pub(super) fn localize_num(locale: &str, printed: &str) -> String {
    let (int, frac) = printed.split_once('.').map_or((printed, None), |(i, f)| (i, Some(f)));
    let int = int.parse::<i64>().map_or_else(|_| int.to_string(), |i| crate::i18n::delimited(locale, i));
    match frac {
        Some(f) => format!("{int}{}{f}", crate::i18n::t(locale, "number.format.separator", ".", &[])),
        None => int,
    }
}

fn yaml_to_json(v: &YamlVal) -> Result<Value, Fallback> {
    // `as_json`, as checked against Rails in canvas-core's psych_diff
    crate::api::raised::yaml_json(v)
}

pub(super) fn decode_rubric_data_pub(raw: Option<&str>) -> Result<Value, Fallback> {
    decode_rubric_data(raw)
}

fn decode_rubric_data(raw: Option<&str>) -> Result<Value, Fallback> {
    match raw.filter(|s| !s.trim().is_empty()) {
        None => Ok(Value::Array(vec![])),
        Some(s) => {
            let doc = crate::api::raised::yaml(s)?;
            yaml_to_json(&doc)
        }
    }
}

/// Rubric#update checks the rubric's owner. The association still checks
/// the course in which the assignment is being edited.
pub(super) async fn can_update_rubric(
    ctx: &crate::ctx::Ctx,
    rubric: &sgdb::SgRubric,
    user_id: i64,
    course_id: i64,
    can_edit_here: bool,
) -> Result<bool, Fallback> {
    use canvas_policy::coursework_facts::CourseworkScope;
    use canvas_policy::enrollment_facts::GroupScope;
    use canvas_policy::ids::{AccountId, CourseId, UserId};

    if rubric.read_only.unwrap_or(false)
        || store::rubric_for_grading_association_count(ctx.app.db.default_pool(), rubric.id).await? >= 2
    {
        return Ok(false);
    }
    let Some(id) = rubric.context_id else { return Ok(false) };
    let me = UserId(user_id);
    let mut scope = GroupScope {
        users: vec![me],
        ..Default::default()
    };
    match rubric.context_type.as_deref() {
        Some("Course") if id == course_id => return Ok(can_edit_here),
        Some("Course") => scope.courses.push(CourseId(id)),
        Some("Account") => scope.accounts.push(AccountId(id)),
        _ => return Ok(false),
    }
    let mut permission = super::CwPerm::load_for_context(ctx, &scope, &CourseworkScope::default(), None).await?;
    permission
        .ask(|p| {
            if rubric.context_type.as_deref() == Some("Course") {
                p.facts.courses.get(&CourseId(id)).is_some_and(|course| {
                    p.grants(course, Some(me), "manage_assignments_edit")
                        || p.grants(course, Some(me), "manage_rubrics")
                })
            } else {
                p.facts.accounts.get(&AccountId(id)).is_some_and(|account| {
                    p.grants(account, Some(me), "manage_assignments_edit")
                        || p.grants(account, Some(me), "manage_rubrics")
                })
            }
        })
        .await
}

pub(crate) async fn load_active_rubric(
    req: &crate::page::Req,
    shell: &crate::page::Shell,
    pool: &PgPool,
    ctx: &CourseShell,
    course_id: i64,
    asg_id: i64,
) -> Result<Option<ActiveRubricCtx>, Fallback> {
    let Some(assoc) = sgdb::active_rubric_association_for_assignment(pool, asg_id).await? else {
        return Ok(None);
    };
    let Some(rubric) = sgdb::find_rubric(pool, assoc.rubric_id).await? else {
        return Ok(None);
    };
    if rubric.workflow_state == "deleted" {
        return Ok(None);
    }
    let assessments_count = sgdb::rubric_assessment_count_for_association(pool, assoc.id).await?;
    let can_manage_rubrics = ctx.can("manage_rubrics");
    let can_update_assoc = can_manage_rubrics;
    let can_delete_assoc = can_manage_rubrics;
    let can_update_rubric = can_update_rubric(
        &req.ctx,
        &rubric,
        shell.user.id,
        course_id,
        ctx.can("manage_assignments_edit") || can_manage_rubrics,
    )
    .await?;
    let data_json = decode_rubric_data(rubric.data.as_deref())?;
    Ok(Some(ActiveRubricCtx {
        assoc,
        rubric,
        assessments_count,
        can_update_assoc,
        can_delete_assoc,
        can_update_rubric,
        data_json,
    }))
}

pub(crate) async fn insert_enhanced_rubrics_env(
    env: &mut Map<String, Value>,
    pool: &PgPool,
    a_row: &adb::Assignment,
    active: Option<&ActiveRubricCtx>,
    now: NaiveDateTime,
    ai_rubrics: bool,
    rubric_self_assess_ff: bool,
) -> Result<(), Fallback> {
    let has_group_cat = a_row.group_category_id.is_some();
    let self_assess_col = store::assignment_rubric_self_assessment_enabled(pool, a_row.id).await?;
    let rubric_self_assessment_enabled = !has_group_cat && self_assess_col;

    let (assigned_rubric_val, rubric_assoc_val, can_update_self_assess) = if let Some(ar) = active {
        let unassessed = store::rubric_is_unassessed(pool, ar.rubric.id).await?;
        let assoc_count = store::rubric_active_association_count(pool, ar.rubric.id).await?;

        let mut rm = Map::new();
        rm.insert("id".into(), json!(ar.rubric.id));
        rm.insert("title".into(), ar.rubric.title.as_deref().map_or(Value::Null, |s| json!(s)));
        rm.insert("context_id".into(), ar.rubric.context_id.map_or(Value::Null, |v| json!(v)));
        rm.insert(
            "context_type".into(),
            ar.rubric.context_type.as_deref().map_or(Value::Null, |s| json!(s)),
        );
        rm.insert(
            "points_possible".into(),
            ar.rubric.points_possible.map(json_number_f64).unwrap_or(Value::Null),
        );
        rm.insert("reusable".into(), ar.rubric.reusable.map_or(Value::Null, |b| json!(b)));
        rm.insert("public".into(), ar.rubric.public.map_or(Value::Null, |b| json!(b)));
        rm.insert("read_only".into(), ar.rubric.read_only.map_or(Value::Null, |b| json!(b)));
        rm.insert(
            "free_form_criterion_comments".into(),
            ar.rubric.free_form_criterion_comments.map_or(Value::Null, |b| json!(b)),
        );
        rm.insert(
            "hide_score_total".into(),
            ar.rubric.hide_score_total.map_or(Value::Null, |b| json!(b)),
        );
        rm.insert("data".into(), ar.data_json.clone());
        rm.insert(
            "rating_order".into(),
            ar.rubric.rating_order.as_deref().map_or(Value::Null, |s| json!(s)),
        );
        rm.insert(
            "button_display".into(),
            ar.rubric.button_display.as_deref().map_or(Value::Null, |s| json!(s)),
        );
        rm.insert("criteria".into(), ar.data_json.clone());
        rm.insert("unassessed".into(), json!(unassessed));
        rm.insert("can_update".into(), json!(ar.can_update_rubric));
        rm.insert("association_count".into(), json!(assoc_count));

        let mut am = Map::new();
        am.insert("id".into(), json!(ar.assoc.id));
        am.insert("rubric_id".into(), json!(ar.assoc.rubric_id));
        am.insert("association_type".into(), json!(ar.assoc.association_type));
        am.insert("association_id".into(), json!(ar.assoc.association_id));
        am.insert(
            "use_for_grading".into(),
            ar.assoc.use_for_grading.map_or(Value::Null, |b| json!(b)),
        );
        am.insert(
            "summary_data".into(),
            ar.assoc.summary_data.as_deref().map_or(Value::Null, |s| json!(s)),
        );
        am.insert("purpose".into(), ar.assoc.purpose.as_deref().map_or(Value::Null, |s| json!(s)));
        am.insert(
            "hide_score_total".into(),
            ar.assoc.hide_score_total.map_or(Value::Null, |b| json!(b)),
        );
        am.insert("hide_points".into(), ar.assoc.hide_points.map_or(Value::Null, |b| json!(b)));
        am.insert(
            "hide_outcome_results".into(),
            ar.assoc.hide_outcome_results.map_or(Value::Null, |b| json!(b)),
        );
        am.insert("can_update".into(), json!(ar.can_update_assoc));
        am.insert("can_delete".into(), json!(ar.can_delete_assoc));

        let can_upd_sa = if has_group_cat
            || store::rubric_association_has_self_assessment(pool, ar.assoc.id).await?
        {
            false
        } else {
            match store::assignment_earliest_submission_due_date(pool, a_row.id).await? {
                None => true,
                Some(earliest) => now < earliest,
            }
        };

        (Value::Object(rm), Value::Object(am), can_upd_sa)
    } else {
        (Value::Null, Value::Null, false)
    };

    env.insert("ASSIGNMENT_POINTS".into(), json!(a_row.points_possible));
    env.insert("assigned_rubric".into(), assigned_rubric_val);
    env.insert("rubric_association".into(), rubric_assoc_val);
    env.insert(
        "rubric_self_assessment_enabled".into(),
        json!(rubric_self_assessment_enabled),
    );
    env.insert(
        "can_update_rubric_self_assessment".into(),
        json!(can_update_self_assess),
    );
    env.insert("ACCOUNT_LEVEL_MASTERY_SCALES".into(), json!(false));
    env.insert("ai_rubrics_enabled".into(), json!(ai_rubrics));
    env.insert(
        "rubric_self_assessment_ff_enabled".into(),
        json!(rubric_self_assess_ff),
    );
    Ok(())
}

pub(super) struct RenderRubricOpts<'a> {
    pub course_id: i64,
    pub base_url: &'a str,
    pub locale: &'a str,
    pub find_png: &'a str,
    pub rubric_comment_png: &'a str,
    pub editable: bool,
    pub edit_view: bool,
    pub restrict_quantitative_data: bool,
    pub non_scoring_rubrics: bool,
    pub range_rating_enabled: bool,
    pub show_grading_checkbox: bool,
    pub viewer_is_student: bool,
}

pub(super) async fn render_active_rubric_html(
    pool: &PgPool,
    env_tpl: &Environment<'static>,
    ar: &ActiveRubricCtx,
    opts: &RenderRubricOpts<'_>,
) -> Result<String, Fallback> {
    let raw_criteria: &[Value] = ar.data_json.as_array().map(Vec::as_slice).unwrap_or(&[]);
    let l = opts.locale;
    let num = |f: f64| localize_num(l, &format_rubric_num(f));
    let num_raw = |f: f64| localize_num(l, &format_rubric_num_raw(f));

    let mut outcome_ids: Vec<i64> = Vec::new();
    for c in raw_criteria {
        if let Some(oid) = c.get("learning_outcome_id").and_then(Value::as_i64) {
            outcome_ids.push(oid);
        }
    }
    let friendly_descs: std::collections::HashMap<i64, String> = if opts.viewer_is_student && !outcome_ids.is_empty() {
        store::rubric_outcome_friendly_descriptions(pool, &outcome_ids)
            .await?
            .into_iter()
            .collect()
    } else {
        std::collections::HashMap::new()
    };
    let result_outcome_ids: HashSet<i64> = if opts.edit_view && !outcome_ids.is_empty() {
        store::rubric_learning_outcome_ids_from_results(pool, ar.rubric.id)
            .await?
            .into_iter()
            .collect()
    } else {
        HashSet::new()
    };

    let assoc_hide_points = ar.assoc.hide_points.unwrap_or(false);
    let hide_points = opts.restrict_quantitative_data || assoc_hide_points;
    let assoc_hide_score_total = ar.assoc.hide_score_total.unwrap_or(false);
    let rubric_hide_score_total = ar.rubric.hide_score_total.unwrap_or(false);
    let free_form = ar.rubric.free_form_criterion_comments.unwrap_or(false);
    let use_for_grading = ar.assoc.use_for_grading.unwrap_or(false);
    let hide_outcome_results = ar.assoc.hide_outcome_results.unwrap_or(false);

    // Optional saved comments from `rubric_association.summary_data` when `!edit_view && free_form`
    let saved_comments_map: Map<String, Value> = if !opts.edit_view && free_form {
        if let Some(sd_raw) = ar.assoc.summary_data.as_deref().filter(|s| !s.trim().is_empty()) {
            let sd_val = decode_rubric_data(Some(sd_raw))?;
            sd_val
                .get("saved_comments")
                .and_then(Value::as_object)
                .cloned()
                .unwrap_or_default()
        } else {
            Map::new()
        }
    } else {
        Map::new()
    };

    let mut criteria_ctx: Vec<Value> = Vec::with_capacity(raw_criteria.len());
    for c in raw_criteria {
        let cid = c
            .get("id")
            .and_then(|v| match v {
                Value::String(s) => Some(s.clone()),
                Value::Number(n) => Some(n.to_string()),
                _ => None,
            })
            .unwrap_or_default();
        let desc = c
            .get("description")
            .and_then(Value::as_str)
            .map_or_else(
                || crate::i18n::t(l, "shared.rubric_criterion.defaults.description", "Description of criterion", &[]),
                str::to_string,
            );
        let long_desc = c
            .get("long_description")
            .and_then(Value::as_str)
            .unwrap_or("");
        let lo_id = c.get("learning_outcome_id").and_then(Value::as_i64);
        // `_rubric_criterion.html.erb`: students see non-empty friendly_description;
        // otherwise `long_description_text = Sanitize.clean(long_description_text) if learning_outcome_criterion`
        let long_desc = if let Some(oid) = lo_id {
            if let Some(fd) = friendly_descs.get(&oid).filter(|s| !s.is_empty()) {
                fd.clone()
            } else {
                crate::user_content::sanitize_default(long_desc)?
            }
        } else {
            long_desc.to_string()
        };
        let ignore_for_scoring = c
            .get("ignore_for_scoring")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let crit_use_range = c
            .get("criterion_use_range")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let points = c.get("points").and_then(Value::as_f64).unwrap_or(5.0);
        let mastery_points = c.get("mastery_points").and_then(Value::as_f64);

        let should_show_delete = if opts.edit_view {
            if result_outcome_ids.is_empty() {
                true
            } else {
                lo_id.is_none_or(|id| !result_outcome_ids.contains(&id))
            }
        } else {
            false
        };

        let raw_ratings: Vec<Value> = match c.get("ratings").and_then(Value::as_array) {
            Some(arr) if !arr.is_empty() => arr.clone(),
            _ => vec![
                json!({"id": "blank", "description": crate::i18n::t(l, "shared.rubric_criterion.full_marks", "Full Marks", &[]), "long_description": "", "points": 5.0}),
                json!({"id": "blank_2", "description": crate::i18n::t(l, "shared.rubric_criterion.no_marks", "No Marks", &[]), "long_description": "", "points": 0.0}),
            ],
        };
        let mut ratings_ctx: Vec<Value> = Vec::with_capacity(raw_ratings.len());
        for (idx, r) in raw_ratings.iter().enumerate() {
            let last = idx + 1 == raw_ratings.len();
            let edge = idx == 0 || last;
            let r_pts = r.get("points").and_then(Value::as_f64).unwrap_or(0.0);
            let next_pts = raw_ratings
                .get(idx + 1)
                .and_then(|nr| nr.get("points"))
                .and_then(Value::as_f64)
                .unwrap_or(0.0);
            let infinitesimal = (next_pts - r_pts).abs() < 1e-9;
            let use_range = crit_use_range && !infinitesimal && opts.range_rating_enabled;
            let rid = r
                .get("id")
                .and_then(|v| match v {
                    Value::String(s) => Some(s.clone()),
                    Value::Number(n) => Some(n.to_string()),
                    _ => None,
                })
                .unwrap_or_default();
            ratings_ctx.push(json!({
                "id": rid,
                "description": r.get("description").and_then(Value::as_str).unwrap_or(""),
                "long_description": r.get("long_description").and_then(Value::as_str).unwrap_or(""),
                "points_rounded": num(r_pts),
                // `n(next_rating&.points || 0)`: a Float point value prints as Ruby's `0.0`
                "min_points": match raw_ratings.get(idx + 1).and_then(|nr| nr.get("points")) {
                    Some(Value::Number(n)) if n.is_f64() => num_raw(next_pts),
                    _ => num(next_pts),
                },
                "edge": edge,
                "last": last,
                "infinitesimal": infinitesimal,
                "use_range": use_range,
            }));
        }

        let sc_list: Vec<Value> = saved_comments_map
            .get(&cid)
            .and_then(Value::as_array)
            .map(|arr| {
                arr.iter()
                    .filter_map(Value::as_str)
                    .map(|s| {
                        let short: String = s.chars().take(51).collect();
                        json!({ "full": s, "short": short })
                    })
                    .collect()
            })
            .unwrap_or_default();

        criteria_ctx.push(json!({
            "id": cid,
            "description": desc,
            "long_description": long_desc,
            "learning_outcome_id": lo_id.is_some(),
            "learning_outcome_id_str": lo_id.map(|v| v.to_string()).unwrap_or_default(),
            "ignore_for_scoring": ignore_for_scoring,
            // `n(criterion.mastery_points)`: a Float prints as Ruby's `3.0`
            "mastery_points_str": match c.get("mastery_points") {
                Some(Value::Number(n)) if n.is_f64() => mastery_points.map(num_raw).unwrap_or_default(),
                _ => mastery_points.map(num).unwrap_or_default(),
            },
            "range_visible": opts.range_rating_enabled && lo_id.is_none(),
            "use_range_checked": crit_use_range && opts.range_rating_enabled,
            "should_show_delete": should_show_delete,
            "has_saved_comments": !sc_list.is_empty(),
            "saved_comments": sc_list,
            "ratings": ratings_ctx,
            "points_rounded": num(points),
            "points_str": num_raw(points),
        }));
    }

    let rubric_title = ar
        .rubric
        .title
        .as_deref()
        .unwrap_or("Some Rubric");
    let points_possible_rounded = ar
        .rubric
        .points_possible
        .map(num)
        .unwrap_or_default();
    let assessments_warning = crate::i18n::t_count(
        l,
        "shared.rubric.messages.rubric_in_use",
        "Keep in mind that 1 student has already been assessed using this rubric.  Changing it will affect their evaluation.",
        "Keep in mind that %{count} students have already been assessed using this rubric.  Changing it will affect their evaluations.",
        ar.assessments_count,
        &[],
    );

    env_tpl
        .get_template("rubric_full.html")
        .expect("registered in templates()")
        .render(context! {
            locale => l,
            assessments_warning => assessments_warning,
            rubric_id => ar.rubric.id,
            rubric_title => rubric_title,
            association_id => ar.assoc.id,
            course_id => opts.course_id,
            base_url => opts.base_url,
            find_png => opts.find_png,
            rubric_comment_png => opts.rubric_comment_png,
            assessing => false,
            use_for_grading => use_for_grading,
            assessments_count => ar.assessments_count,
            has_assessments => ar.assessments_count > 0,
            editable => opts.editable,
            edit_view => opts.edit_view,
            can_update_association => ar.can_update_assoc,
            can_delete_association => ar.can_delete_assoc,
            can_update_rubric => ar.can_update_rubric,
            free_form => free_form,
            rubric_hide_score_total => rubric_hide_score_total,
            assoc_hide_score_total => assoc_hide_score_total,
            hide_outcome_results => hide_outcome_results,
            hide_points => hide_points,
            assoc_hide_points => assoc_hide_points,
            anonymize_student => false,
            range_rating_enabled => opts.range_rating_enabled,
            non_scoring_rubrics => opts.non_scoring_rubrics,
            show_grading_checkbox => opts.show_grading_checkbox,
            points_possible_rounded => points_possible_rounded,
            criteria => criteria_ctx,
        })
        .map_err(|e| Fallback::template_error("rubric_full", &e))
}

pub(super) struct PartialDialogParams<'a> {
    pub course_id: i64,
    pub assignment_id: i64,
    pub base_url: &'a str,
    pub find_png: &'a str,
    pub rubric_comment_png: &'a str,
    pub rubric_png: &'a str,
    pub points_possible: Option<f64>,
    pub can_update: bool,
    pub non_scoring_rubrics: bool,
    pub show_grading: bool,
    pub active_rubric_html: String,
    pub has_active_rubric: bool,
    pub root_outcome_group_json: String,
}

pub(super) fn render_rubric_dialog_response(
    env_tpl: &Environment<'static>,
    p: PartialDialogParams<'_>,
) -> Result<Response, Fallback> {
    let rubric_dialog_html = if p.can_update {
        env_tpl
            .get_template("rubric_dialog.html")
            .expect("registered in templates()")
            .render(context! {
                course_id => p.course_id,
                assignment_id => p.assignment_id,
            })
            .map_err(|e| Fallback::template_error("rubric_dialog", &e))?
    } else {
        String::new()
    };
    let rubric_criterion_dialog_html = env_tpl
        .get_template("rubric_criterion_dialog.html")
        .expect("registered in templates()")
        .render(context! {})
        .map_err(|e| Fallback::template_error("rubric_criterion_dialog", &e))?;
    let empty_rubric_html = env_tpl
        .get_template("rubric_empty.html")
        .expect("registered in templates()")
        .render(context! {
            course_id => p.course_id,
            base_url => p.base_url,
            find_png => p.find_png,
            rubric_comment_png => p.rubric_comment_png,
            can_update => p.can_update,
            non_scoring_rubrics => p.non_scoring_rubrics,
            show_grading => p.show_grading,
        })
        .map_err(|e| Fallback::template_error("rubric_empty", &e))?;
    let pts_str = p
        .points_possible
        .map(format_rubric_num)
        .unwrap_or_default();
    let html = env_tpl
        .get_template("assignment_rubric_dialog.html")
        .expect("registered in templates()")
        .render(context! {
            course_id => p.course_id,
            assignment_id => p.assignment_id,
            points_possible_rounded => pts_str,
            can_update => p.can_update,
            has_active_rubric => p.has_active_rubric,
            active_rubric_html => p.active_rubric_html,
            rubric_dialog_html => rubric_dialog_html,
            rubric_criterion_dialog_html => rubric_criterion_dialog_html,
            empty_rubric_html => empty_rubric_html,
            rubric_png => p.rubric_png,
            root_outcome_group_json => p.root_outcome_group_json,
        })
        .map_err(|e| Fallback::template_error("assignment_rubric_dialog", &e))?;

    Ok((
        StatusCode::OK,
        [(CONTENT_TYPE, "text/html; charset=utf-8")],
        html,
    )
        .into_response())
}
