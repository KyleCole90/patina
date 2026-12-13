//! `POST /courses/{course_id}/gradebook/update_submission` (`GradebooksController#update_submission`).

use std::collections::{HashMap, HashSet};

use axum::extract::{Path, Request, State};
use axum::http::StatusCode;
use axum::response::Response;
use canvas_db::speedgrader_rows as sgdb;
use canvas_db::submissions_grading::{self as sg, GradeError, GradeStudentOpts, StatusStickerOpts};
use canvas_policy::enrollment_facts::GroupScope;
use canvas_policy::ids::{AccountId, CourseId, UserId};
use canvas_serializers::assignment::{AssignmentNeed, AssignmentRows, AssignmentView};
use canvas_serializers::submissions_ext::assignment_post_manually;
use chrono::NaiveDateTime;
use serde_json::{Value, json};

use super::{Outcome, Perms, load_course, not_found, param_to_bool, unauthorized};
use crate::AppState;
use crate::api::{self, ApiError, Call, Fallback, Param};
use crate::routes::courses::view;
use crate::routes::speedgrader::common as sgc;
use crate::routes::speedgrader::{format_points_grade, submission_attrs_map, submission_word_count};

pub async fn update_submission(
    State(app): State<AppState>,
    Path(course_id): Path<String>,
    req: Request,
) -> Response {
    let wants_json = accepts_json(&req);
    api::serve_json(app, req, move |call| {
        handle_update_submission(call, course_id, false, wants_json)
    })
    .await
}

pub async fn update_submission_json(
    State(app): State<AppState>,
    Path(course_id): Path<String>,
    req: Request,
) -> Response {
    api::serve_json(app, req, move |call| {
        handle_update_submission(call, course_id, true, true)
    })
    .await
}

fn accepts_json(req: &Request) -> bool {
    crate::routes::modules::wants_json(
        req.headers()
            .get(axum::http::header::ACCEPT)
            .and_then(|v| v.to_str().ok()),
    )
}

fn param_bool(p: Option<&Param>) -> bool {
    match p {
        None | Some(Param::Null) => false,
        Some(other) => param_to_bool(other),
    }
}

fn param_non_blank_str(p: Option<&Param>) -> Option<&str> {
    p.and_then(Param::text).filter(|s| !s.trim().is_empty())
}

fn parse_i64(p: Option<&Param>) -> Option<i64> {
    let s = param_non_blank_str(p)?;
    if let Ok(v) = s.trim().parse::<i64>() {
        return Some(v);
    }
    s.trim()
        .parse::<f64>()
        .ok()
        .filter(|f| f.is_finite())
        .map(|f| f as i64)
}

fn parse_f64(p: Option<&Param>) -> Option<f64> {
    let s = param_non_blank_str(p)?;
    s.trim().parse::<f64>().ok().filter(|f| f.is_finite())
}

fn param_is_blank(p: Option<&Param>) -> bool {
    match p {
        None | Some(Param::Null) => true,
        Some(Param::Str(s)) => s.trim().is_empty(),
        Some(Param::List(a)) => a.is_empty(),
        Some(Param::Hash(h)) => h.is_empty(),
        _ => false,
    }
}

fn extract_submission_maps(call: &Call) -> Result<Option<Vec<HashMap<String, Param>>>, Fallback> {
    let subs_p = call.params.value("submissions");
    let sub_p = call.params.value("submission");
    if param_is_blank(subs_p) && param_is_blank(sub_p) {
        return Ok(None);
    }
    // `params[:submissions] ? params[:submissions].values : [params[:submission]]`
    let items: Vec<&Param> = match subs_p {
        None | Some(Param::Null | Param::Bool(false)) => vec![sub_p.unwrap_or(&Param::Null)],
        Some(Param::Hash(h)) => {
            let mut pairs: Vec<(&String, &Param)> = h.iter().collect();
            let all_numeric = pairs.iter().all(|(k, _)| k.parse::<usize>().is_ok());
            if all_numeric {
                pairs.sort_by_key(|(k, _)| k.parse::<usize>().unwrap_or(usize::MAX));
            } else {
                pairs.sort_by(|(a, _), (b, _)| a.cmp(b));
            }
            pairs.into_iter().map(|(_, v)| v).collect()
        }
        Some(other) => return Err(Fallback::no_method_on("values", other)),
    };
    // `submissions.select { |s| s[:user_id].blank? }`
    let mut out = Vec::with_capacity(items.len());
    for v in items {
        match v {
            Param::Hash(m) => out.push(m.iter().map(|(k, v)| (k.clone(), v.clone())).collect()),
            Param::Str(_) | Param::List(_) => {
                return Err(Fallback::raised("TypeError", "no implicit conversion of Symbol into Integer".to_string()));
            }
            Param::Null => return Err(Fallback::nil_method("[]")),
            other => return Err(Fallback::no_method_on("[]", other)),
        }
    }
    Ok(Some(out))
}

struct ParsedEntry {
    user_id: i64,
    assignment_id: i64,
    raw: HashMap<String, Param>,
}

async fn handle_update_submission(
    call: Call,
    raw_course_id: String,
    is_json_ext: bool,
    wants_json: bool,
) -> Outcome {
    let want_html = !is_json_ext && !wants_json;

    let course = match load_course(&call, &raw_course_id).await? {
        Ok(c) => c,
        Err(res) => return Ok(res),
    };
    let Some(ref login) = call.ctx.login else {
        return Ok(unauthorized(&call));
    };
    let viewer = login.user.id;

    let mut perms = Perms::load(&call, &course).await?;
    if !perms
        .grants_course(course.id, Some(viewer), "manage_grades")
        .await?
    {
        return Ok(unauthorized(&call));
    }

    let Some(mut raw_entries) = extract_submission_maps(&call)? else {
        let mut res = axum::response::Response::new(axum::body::Body::from(" "));
        *res.status_mut() = StatusCode::BAD_REQUEST;
        return Ok(res);
    };

    let pool = call.ctx.app.db.default_pool();
    let now = call.ctx.clock.now_naive();
    let domain_root = call.ctx.domain_root_account.id;

    // `populate_user_ids` when any entry has blank `user_id`
    let missing_uid: Vec<HashMap<String, Param>> = raw_entries
        .iter()
        .filter(|m| param_non_blank_str(m.get("user_id")).is_none())
        .cloned()
        .collect();
    if !missing_uid.is_empty() {
        let mut anon_ids: Vec<String> = Vec::with_capacity(missing_uid.len());
        for m in &missing_uid {
            let Some(aid) = param_non_blank_str(m.get("anonymous_id")) else {
                return Err(Fallback::raised(
                    "KeyError",
                    "key not found: :anonymous_id".to_string(),
                ));
            };
            anon_ids.push(aid.to_string());
        }
        let rows =
            canvas_db::gradebook_rows::submission_user_ids_by_anonymous_ids(pool, course.id, &anon_ids)
                .await?;
        let by_anon: HashMap<String, i64> = rows.into_iter().map(|(u, a)| (a, u)).collect();
        let mut populated = Vec::with_capacity(missing_uid.len());
        for mut m in missing_uid {
            let aid = param_non_blank_str(m.get("anonymous_id")).unwrap();
            let Some(&uid) = by_anon.get(aid) else {
                return Err(Fallback::nil_method("user_id"));
            };
            m.insert("user_id".into(), Param::Str(uid.to_string()));
            populated.push(m);
        }
        raw_entries = populated;
    }

    // Load policy scope for visibility & account admin checks
    let scope = GroupScope {
        users: vec![UserId(viewer)],
        accounts: vec![AccountId(course.account_id), AccountId(course.root_account_id)],
        courses: vec![CourseId(course.id)],
        ..GroupScope::default()
    };
    let mut sgperm = sgc::SgPerm::load(&call, &scope).await?;
    let is_account_admin = sgperm
        .ask(|p| {
            let c = &p.facts.courses[&CourseId(course.id)];
            sgc::course_account_membership_allows(p, c, UserId(viewer), None)
        })
        .await?;
    let peer_review_enabled = sgperm
        .course_flag(course.id, "peer_review_allocation_and_grading")
        .await?;
    let discussion_checkpoints_enabled = sgperm
        .account_flag(course.account_id, "discussion_checkpoints")
        .await?;
    let use_body_wc = sgperm.site_admin_flag("use_body_word_count").await?;

    // `valid_user_ids = Set.new(@context.students_visible_to(@current_user, include: :inactive).pluck(:id))`
    let visible_enrolls = sgc::visible_student_enrollments(
        pool,
        is_account_admin,
        course.id,
        viewer,
        true,
        false,
    )
    .await?;
    let valid_user_ids: HashSet<i64> = visible_enrolls.into_iter().map(|e| e.user_id).collect();

    let mut entries: Vec<ParsedEntry> = Vec::with_capacity(raw_entries.len());
    for m in raw_entries {
        let uid = parse_i64(m.get("user_id")).unwrap_or(0);
        if !valid_user_ids.contains(&uid) {
            continue;
        }
        let Some(aid) = parse_i64(m.get("assignment_id")).filter(|&id| id > 0) else {
            return Ok(not_found(&call));
        };
        entries.push(ParsedEntry {
            user_id: uid,
            assignment_id: aid,
            raw: m,
        });
    }

    // No valid submissions -> `@submissions = nil`, 400 `{"errors": {"base": null}}`
    if entries.is_empty() {
        return Ok(call.error(ApiError::Json(
            StatusCode::BAD_REQUEST,
            json!({ "errors": { "base": Value::Null } }),
        )));
    }

    // Validate all users are in `admin_visible_students` and all assignments are active in course
    let unique_user_ids: Vec<i64> = sgc::unique_i64s(entries.iter().map(|e| e.user_id));
    let unique_asg_ids: Vec<i64> = sgc::unique_i64s(entries.iter().map(|e| e.assignment_id));

    for &uid in &unique_user_ids {
        if !sg::is_admin_visible_student(pool, course.id, uid).await? {
            return Ok(not_found(&call));
        }
    }

    let mut asg_map: HashMap<i64, sg::GradingAssignmentRow> = HashMap::new();
    let mut sga_map: HashMap<i64, sgdb::SgAssignment> = HashMap::new();
    for &aid in &unique_asg_ids {
        let Some(a) = sg::load_grading_assignment(pool, aid).await? else {
            return Ok(not_found(&call));
        };
        if a.context_id != course.id
            || a.workflow_state == "deleted"
            || (a.kind == "PeerReviewSubAssignment" && !peer_review_enabled)
        {
            return Ok(not_found(&call));
        }
        let Some(sga) = sgdb::assignment_by_id(pool, aid).await? else {
            return Ok(not_found(&call));
        };
        asg_map.insert(aid, a);
        sga_map.insert(aid, sga);
    }

    // Pre-load existing submissions for all (assignment_id, user_id) pairs
    let mut existing_map: HashMap<(i64, i64), Option<sg::SubmissionFullRow>> = HashMap::new();
    for e in &entries {
        if !existing_map.contains_key(&(e.assignment_id, e.user_id)) {
            let sub = sg::load_submission_any_state(pool, e.assignment_id, e.user_id).await?;
            existing_map.insert((e.assignment_id, e.user_id), sub);
        }
    }

    let _async_grade_group = param_bool(call.params.value("async_grade_group"));
    let dont_overwrite_grade = param_bool(call.params.value("dont_overwrite_grades"));
    let sub_assignment_tag = if discussion_checkpoints_enabled {
        param_non_blank_str(call.params.value("sub_assignment_tag"))
    } else {
        None
    };

    // `permits_moderation?(grader)` per moderated assignment graded provisionally
    let mut moderators: HashMap<i64, bool> = HashMap::new();
    for e in &entries {
        let asg = &asg_map[&e.assignment_id];
        if param_bool(e.raw.get("provisional")) && asg.moderated_grading {
            let sga = &sga_map[&e.assignment_id];
            let moderator = sgperm.ask(|p| sgc::permits_moderation(p, sga, viewer)).await?;
            moderators.insert(e.assignment_id, moderator);
            let graders = sgdb::moderation_graders_for_assignment(pool, sga.id).await?;
            let is_grader = graders.iter().any(|g| g.user_id == viewer);
            if !is_grader
                && sga.final_grader_id != Some(viewer)
                && graders
                    .iter()
                    .filter(|g| g.slot_taken && Some(g.user_id) != sga.final_grader_id)
                    .count() as i32
                    >= sga.grader_count
            {
                let msg = "The maximum number of graders has been reached for this assignment.";
                if want_html {
                    let loc = format!("{}/courses/{}/gradebook", call.origin, course.id);
                    return crate::routes::auth::session_cookie::flash_redirect(
                        &call.ctx, &loc, "error", msg, true,
                    );
                }
                return Ok(call.error(ApiError::Json(
                    StatusCode::FORBIDDEN,
                    json!({ "errors": { "base": msg, "error_code": "MAX_GRADERS_REACHED" } }),
                )));
            }
        }
    }

    // Load `post_manually` per assignment via `AssignmentView`
    let pre_need = AssignmentNeed {
        course: Some(course.id),
        assignments: unique_asg_ids.clone(),
        users: {
            let mut u = unique_user_ids.clone();
            if !u.contains(&viewer) {
                u.push(viewer);
            }
            u
        },
        viewer: Some(viewer),
        ..AssignmentNeed::default()
    };
    let pre_rows = AssignmentRows::load(pool, &pre_need, domain_root, now).await?;
    let (pre_gscope, pre_cw_scope) = pre_rows.policy_scopes(Some(viewer), domain_root);
    let mut pre_perm = crate::routes::submissions::SubPerm::load(
        &call,
        &pre_gscope,
        &pre_cw_scope,
        None,
    )
    .await?;
    let ek = crate::routes::submissions::sub_encryption_key(&call)?.to_string();
    let jk = crate::routes::submissions::sub_jwt_key()?;

    let post_manually_map: HashMap<i64, bool> = pre_perm
        .ask(|p| {
            let v = view(&call, p, &pre_rows.base);
            let av = AssignmentView {
                view: &v,
                rows: &pre_rows,
                encryption_key: &ek,
                jwt_key: jk,
            };
            unique_asg_ids
                .iter()
                .map(|&aid| (aid, assignment_post_manually(&av, &pre_rows.assignments[&aid])))
                .collect()
        })
        .await?;

    // `save_grade_to_submission` reads `submission.versions` (via
    // `are_previous_versions_graded`) before saving when the submission has no
    // grade and isn't excused; the save then updates the latest version row in
    // place, so Rails renders `submission_history` from those pre-save versions.
    let mut stale_ids: Vec<i64> = Vec::new();
    for e in &entries {
        let asg = &asg_map[&e.assignment_id];
        let has_grade_key = ["grade", "score", "excuse", "excused"].iter().any(|k| e.raw.contains_key(*k));
        if !has_grade_key || (asg.has_sub_assignments && discussion_checkpoints_enabled) {
            continue;
        }
        let excusing = param_bool(e.raw.get("excuse")) || param_bool(e.raw.get("excused"));
        let users = if asg.group_category_id.is_some() && !asg.grade_group_students_individually && !excusing {
            sg::group_students(pool, course.id, asg.group_category_id, e.user_id).await?.1
        } else {
            vec![e.user_id]
        };
        for uid in users {
            if let Some(cur) = sg::load_submission_any_state(pool, e.assignment_id, uid).await? {
                if cur.grade.as_deref().is_none_or(str::is_empty) && !cur.excused_bool() {
                    stale_ids.push(cur.id);
                }
            }
        }
    }
    let mut pre_save_versions: HashMap<i64, Vec<sgdb::SgVersionRow>> = HashMap::new();
    for v in sgdb::versions_for_submissions(pool, &stale_ids).await? {
        pre_save_versions.entry(v.versionable_id).or_default().push(v);
    }

    // Execute updates per entry
    let mut result_sub_ids: Vec<i64> = Vec::new();
    // an earlier entry already saved: a later fallback must not proxy
    let mut wrote = false;
    let mut provisional_by_sub: HashMap<i64, canvas_db::speedgrader_rows::ProvisionalGradeRow> = HashMap::new();
    let mut grade_err: Option<(StatusCode, String)> = None;

    for e in &entries {
        let asg = &asg_map[&e.assignment_id];
        let existing = existing_map
            .get(&(e.assignment_id, e.user_id))
            .and_then(|o| o.as_ref());

        let has_grade_key = e.raw.contains_key("grade")
            || e.raw.contains_key("score")
            || e.raw.contains_key("excuse")
            || e.raw.contains_key("excused");

        let mut graded_just_now = false;
        if has_grade_key {
            let mut skip_due_to_overwrite = false;
            if dont_overwrite_grade {
                // Checkpointed grading checks the checkpoint's own submission
                // (`checkpoint_assignment.grade_student`), not the parent's.
                let checkpoint_sub = match sub_assignment_tag {
                    Some(tag) if asg.has_sub_assignments => {
                        match sg::find_checkpoint_assignment(pool, asg.id, tag).await? {
                            Some(cid) => Some(sg::load_submission_any_state(pool, cid, e.user_id).await?),
                            None => None,
                        }
                    }
                    _ => None,
                };
                let existing = match &checkpoint_sub {
                    Some(cs) => cs.as_ref(),
                    None => existing,
                };
                if let Some(ex) = existing {
                    let prev_graded = ex.grade.as_deref().is_some_and(|g| !g.is_empty())
                        || ex.excused.unwrap_or(false)
                        || has_previous_graded_version(pool, ex.id).await?;
                    if prev_graded {
                        skip_due_to_overwrite = true;
                    }
                }
            }

            if !skip_due_to_overwrite {
                let raw_grade = e.raw.get("grade").and_then(Param::text);
                let percent_grade: Option<String> = if asg.grading_type_str() == "percent" {
                    raw_grade.map(|g| {
                        if g.ends_with('%') {
                            g.to_string()
                        } else {
                            format!("{g}%")
                        }
                    })
                } else {
                    raw_grade.map(str::to_string)
                };
                let score_opt = parse_f64(e.raw.get("score"));
                let excuse_bool = if e.raw.contains_key("excuse") {
                    param_bool(e.raw.get("excuse"))
                } else if e.raw.contains_key("excused") {
                    param_bool(e.raw.get("excused"))
                } else {
                    false
                };

                if param_bool(e.raw.get("provisional")) && asg.moderated_grading {
                    // `save_grade_to_submission` with `provisional`: the submission
                    // itself is unchanged; `find_or_create_provisional_grade!`
                    let gc = sg::load_grading_course(pool, course.id)
                        .await?
                        .ok_or(Fallback::NOT_FOUND)?;
                    let gs = sg::resolve_grading_standard_or_default(pool, asg, &gc, now).await?;
                    let from_score: Option<String> = if excuse_bool {
                        Some("EX".to_string())
                    } else if percent_grade.is_none() && score_opt.is_some() {
                        let (g, _) = sg::compute_grade_and_score(
                            None,
                            score_opt,
                            asg.points_possible,
                            asg.grading_type_str(),
                            &gs,
                            false,
                        );
                        g
                    } else {
                        None
                    };
                    let grade_str = from_score.as_deref().or(percent_grade.as_deref()).unwrap_or("");
                    let (_, score) = sg::compute_grade_and_score(
                        Some(grade_str),
                        None,
                        asg.points_possible,
                        asg.grading_type_str(),
                        &gs,
                        false,
                    );
                    if score.is_none() && !grade_str.is_empty() && !excuse_bool {
                        grade_err = Some((StatusCode::BAD_REQUEST, "Invalid grade".to_string()));
                        continue;
                    }
                    let sub = sg::find_or_create_submission_full(
                        pool,
                        course.id,
                        e.assignment_id,
                        e.user_id,
                        asg.root_account_id,
                        now,
                    )
                    .await?;
                    let sga = &sga_map[&e.assignment_id];
                    let moderator = moderators.get(&e.assignment_id).copied().unwrap_or(false);
                    let is_final = moderator && param_bool(e.raw.get("final"));
                    if is_final {
                        let existing_pgs = sgdb::provisional_grades_for_submission(pool, sub.id).await?;
                        if !existing_pgs.iter().any(|pg| !pg.r#final) {
                            grade_err = Some((
                                StatusCode::BAD_REQUEST,
                                "Cannot give a final mark for a student with no other provisional grades".into(),
                            ));
                            continue;
                        }
                    }
                    if moderator && is_final {
                        let graders = sgdb::moderation_graders_for_assignment(pool, sga.id).await?;
                        if !graders.iter().any(|g| g.user_id == viewer) {
                            let existing_ids: Vec<String> =
                                graders.iter().map(|g| g.anonymous_id.clone()).collect();
                            let anon = sgc::generate_anonymous_id(&existing_ids);
                            sgdb::create_moderation_grader(pool, sga.id, viewer, &anon, true, now)
                                .await?;
                        }
                    }
                    if let Err(err) = sg::save_provisional_grade_submission_as(
                        pool,
                        course.id,
                        e.assignment_id,
                        e.user_id,
                        moderator.then_some(viewer),
                        post_manually_map[&e.assignment_id],
                        &call.ctx.request_id(),
                        now,
                    )
                    .await
                    {
                        match err {
                            GradeError::NotFound => return Ok(not_found(&call)),
                            GradeError::Fallback(r) => {
                                return Err(if wrote { Fallback::AFTER_WRITE } else { Fallback(r) });
                            }
                            GradeError::NilMethod(method) => return Err(Fallback::nil_method(method)),
                            GradeError::Db(err) => return Err(Fallback::after_write(err)),
                            GradeError::BadRequest(msg) => {
                                grade_err = Some((StatusCode::BAD_REQUEST, msg));
                                continue;
                            }
                            GradeError::Forbidden(msg) => {
                                grade_err = Some((StatusCode::FORBIDDEN, msg));
                                continue;
                            }
                        }
                    }
                    // the submission saved above
                    wrote = true;
                    // write-safety: its GradeError::Fallback answers AFTER_WRITE (`wrote`)
                    match crate::routes::submissions::ensure_provisional_grade(
                        pool,
                        sga,
                        course.id,
                        sub.id,
                        viewer,
                        is_final,
                        Some((grade_str, false)),
                        now,
                    )
                    .await
                    {
                        Ok(mut pg) => {
                            if let Some(ga) = e.raw.get("graded_anonymously").filter(|p| !matches!(p, Param::Null)) {
                                let v = param_bool(Some(ga));
                                canvas_db::gradebook_rows::set_provisional_grade_graded_anonymously(pool, pg.id, v).await?;
                                pg.graded_anonymously = Some(v);
                            }
                            provisional_by_sub.insert(sub.id, pg);
                            result_sub_ids.push(sub.id);
                            wrote = true;
                        }
                        Err(GradeError::BadRequest(msg)) => grade_err = Some((StatusCode::BAD_REQUEST, msg)),
                        Err(GradeError::Forbidden(msg)) => grade_err = Some((StatusCode::FORBIDDEN, msg)),
                        Err(GradeError::NotFound) => return Ok(not_found(&call)),
                        Err(GradeError::Fallback(r)) => return Err(if wrote { Fallback::AFTER_WRITE } else { Fallback(r) }),
                        Err(GradeError::NilMethod(method)) => return Err(Fallback::nil_method(method)),
                        Err(GradeError::Db(err)) => return Err(Fallback::after_write(err)),
                    }
                    continue;
                }

                // `is_default_grade_for_missing`: grade with no grader
                let no_grader = param_bool(e.raw.get("set_by_default_grade"))
                    && existing.is_some_and(|ex| {
                        ex.late_policy_status.is_none() && ex.missing(asg, now, None)
                    });
                let opts = GradeStudentOpts {
                    grader_id: viewer,
                    grade: percent_grade.as_deref(),
                    score: score_opt,
                    excuse: Some(excuse_bool),
                    prefer_points_over_scheme: false,
                    sub_assignment_tag,
                    submission_type: None,
                    url: None,
                    body: None,
                    post_manually: post_manually_map[&e.assignment_id],
                    discussion_checkpoints_enabled,
                    grader_is_account_admin: is_account_admin,
                    request_id: &call.ctx.request_id(),
                };
                match crate::routes::modules::module_action::with_module_actions(&call.ctx, sg::grade_student_as(pool, e.assignment_id, e.user_id, &opts, (!no_grader).then_some(viewer), now)).await? {
                    Ok(ids) => {
                        if param_bool(e.raw.get("graded_anonymously")) {
                            sgdb::set_submissions_graded_anonymously(pool, &ids, true).await?;
                        }
                        graded_just_now = true;
                        wrote = true;
                        result_sub_ids.extend(ids);
                    }
                    Err(GradeError::BadRequest(msg)) => {
                        grade_err = Some((StatusCode::BAD_REQUEST, msg));
                    }
                    Err(GradeError::Forbidden(msg)) => {
                        grade_err = Some((StatusCode::FORBIDDEN, msg));
                    }
                    Err(GradeError::NotFound) => return Ok(not_found(&call)),
                    Err(GradeError::Fallback(r)) => return Err(if wrote { Fallback::AFTER_WRITE } else { Fallback(r) }),
                    Err(GradeError::NilMethod(method)) => return Err(Fallback::nil_method(method)),
                    Err(GradeError::Db(err)) => return Err(Fallback::after_write(err)),
                }
            }
        }

        // Optional comment / media_comment_id on this entry
        if e.raw.contains_key("comment") || e.raw.contains_key("media_comment_id") {
            let raw_cmt = e.raw.get("comment").and_then(Param::text).unwrap_or("").trim();
            let media_id = e
                .raw
                .get("media_comment_id")
                .and_then(Param::text)
                .map(str::trim)
                .filter(|s| !s.is_empty());
            let media_type = e
                .raw
                .get("media_comment_type")
                .and_then(Param::text)
                .map(str::trim)
                .filter(|s| !s.is_empty());
            if !raw_cmt.is_empty() || media_id.is_some() {
                let cmt_text = if raw_cmt.contains('<') {
                    crate::user_content::sanitize(raw_cmt).map_err(Fallback::after_write)?
                } else {
                    raw_cmt.to_string()
                };
                let is_group_cmt = param_bool(e.raw.get("group_comment"));
                let is_draft = param_bool(e.raw.get("draft_comment"));
                let post_manually = post_manually_map[&e.assignment_id];
                let (group_cmt_id, target_subs): (Option<String>, Vec<sg::SubmissionFullRow>) =
                    if is_group_cmt && asg.group_category_id.is_some() {
                        let (gid, members) = sg::group_students(
                            pool,
                            course.id,
                            asg.group_category_id,
                            e.user_id,
                        )
                        .await?;
                        let uuid = gid.map(|_| sg::generate_uuid_v4());
                        let mut v = Vec::with_capacity(members.len());
                        for m_uid in members {
                            let s = sg::find_or_create_submission_full(
                                pool,
                                course.id,
                                e.assignment_id,
                                m_uid,
                                asg.root_account_id,
                                now,
                            )
                            .await?;
                            v.push(s);
                        }
                        (uuid, v)
                    } else {
                        let s = sg::find_or_create_submission_full(
                            pool,
                            course.id,
                            e.assignment_id,
                            e.user_id,
                            asg.root_account_id,
                            now,
                        )
                        .await?;
                        (None, vec![s])
                    };
                let author_name =
                    canvas_db::submissions_rows::find_active_user_short_name(pool, viewer).await?;
                let is_instructor = is_account_admin
                    || sg::is_course_instructor(pool, course.id, viewer).await?;
                for tsub in target_subs {
                    let hidden = if post_manually {
                        tsub.posted_at.is_none() && tsub.posted_comments_at.is_none()
                    } else {
                        false
                    };
                    let cid = canvas_db::submissions_rows::insert_submission_comment(
                        pool,
                        tsub.id,
                        course.id,
                        asg.root_account_id,
                        viewer,
                        author_name.as_deref(),
                        &cmt_text,
                        hidden,
                        asg.anonymous_peer_reviews,
                        now,
                    )
                    .await?;
                    if let Some(ref gcid) = group_cmt_id {
                        sg::set_submission_comment_group_id(pool, cid, gcid).await?;
                    }
                    if is_draft {
                        canvas_db::submissions_rows::set_submission_comment_draft(pool, cid).await?;
                    }
                    if media_id.is_some() {
                        sg::update_submission_comment_extras(
                            pool, cid, None, media_id, media_type, None,
                        )
                        .await?;
                    }
                    if !hidden {
                        canvas_db::submissions_rows::refresh_submission_comments_count(pool, tsub.id)
                            .await?;
                    }
                    if !is_draft && viewer != tsub.user_id {
                        canvas_db::submissions_rows::participate_submission(
                            pool,
                            tsub.id,
                            course.id,
                            tsub.user_id,
                            asg.root_account_id,
                            "comment",
                            "unread",
                            !hidden,
                            now,
                        )
                        .await?;
                    }
                    if !is_draft {
                        let notif_users = sgdb::users_by_ids(pool, &[viewer, tsub.user_id])
                            .await
                            .unwrap_or_default();
                        let author_u = notif_users.iter().find(|u| u.id == viewer);
                        let student_u = notif_users.iter().find(|u| u.id == tsub.user_id);
                        let author_full = author_u
                            .and_then(|u| u.name.as_deref())
                            .or(author_name.as_deref())
                            .unwrap_or("");
                        let author_short = author_u
                            .and_then(|u| u.short_name.as_deref())
                            .or(author_name.as_deref())
                            .unwrap_or("");
                        let student_short = student_u
                            .and_then(|u| u.short_name.as_deref())
                            .or_else(|| student_u.and_then(|u| u.name.as_deref()))
                            .unwrap_or("");
                        let _ = crate::notifications::send_submission_comment_notifications(
                            &call.ctx.app,
                            call.ctx.domain_root_account.id,
                            &call.origin,
                            &crate::notifications::SubmissionCommentNotif {
                                comment_id: cid,
                                submission_id: tsub.id,
                                assignment_id: e.assignment_id,
                                assignment_title: sga_map[&e.assignment_id]
                                    .title
                                    .as_deref()
                                    .unwrap_or(""),
                                course_id: course.id,
                                course_name: course.name.as_deref().unwrap_or(""),
                                course_code: course.course_code.as_deref().unwrap_or(""),
                                root_account_id: asg.root_account_id,
                                student_id: tsub.user_id,
                                student_short_name: student_short,
                                anonymous_id: tsub.anonymous_id.as_deref(),
                                author_id: viewer,
                                author_name: author_full,
                                author_short_name: author_short,
                                author_email: "",
                                author_is_instructor: is_instructor,
                                author_anonymous_id: None,
                                anonymize_students: asg.anonymous_grading,
                                anonymize_author: asg.anonymous_peer_reviews,
                                comment_text: &cmt_text,
                                media_comment: media_id.is_some(),
                                assignment_published: asg.workflow_state == "published",
                                course_available: course.workflow_state == "available",
                                comments_posted: !hidden,
                                student_can_read_course: true,
                            },
                            now,
                        )
                        .await;
                    }
                    result_sub_ids.push(tsub.id);
                    wrote = true;
                }
            }
        }

        if e.raw.contains_key("late_policy_status") {
            if let Some(ex) = existing {
                let can_update_lps = !dont_overwrite_grade
                    || (ex.grade.as_deref().is_none_or(|g| g.trim().is_empty())
                        && !ex.excused.unwrap_or(false));
                if can_update_lps {
                    let lps_val = e.raw.get("late_policy_status").and_then(Param::text);
                    let cur = sg::load_submission_by_id(pool, ex.id).await?;
                    let old_lps = cur.as_ref().and_then(|s| s.late_policy_status.clone());
                    let ss_opts = StatusStickerOpts {
                        grader_id: viewer,
                        status_changed: true,
                        custom_grade_status_id: None,
                        has_late_policy_status: true,
                        late_policy_status: lps_val,
                        has_seconds_late_override: false,
                        seconds_late_override: None,
                        has_sticker: false,
                        sticker: None,
                        sub_assignment_tag,
                        graded_just_now,
                        post_manually: post_manually_map[&e.assignment_id],
                        discussion_checkpoints_enabled,
                        request_id: &call.ctx.request_id(),
                    };
                    match crate::routes::modules::module_action::with_module_actions(
                        &call.ctx,
                        sg::apply_status_and_sticker(pool, e.assignment_id, &[ex.id], &ss_opts, now),
                    )
                    .await?
                    {
                        Ok(sg::StatusSave::Invalid(_)) => {}
                        Ok(sg::StatusSave::Saved) => {
                            wrote = true;
                            let after = sg::load_submission_by_id(pool, ex.id).await?;
                            let new_lps = after.and_then(|s| s.late_policy_status);
                            if new_lps != old_lps {
                                result_sub_ids.push(ex.id);
                            }
                        }
                        Err(GradeError::BadRequest(msg)) => {
                            grade_err = Some((StatusCode::BAD_REQUEST, msg));
                        }
                        Err(GradeError::Forbidden(msg)) => {
                            grade_err = Some((StatusCode::FORBIDDEN, msg));
                        }
                        Err(GradeError::NotFound) => return Ok(not_found(&call)),
                        Err(GradeError::Fallback(r)) => return Err(if wrote { Fallback::AFTER_WRITE } else { Fallback(r) }),
                        Err(GradeError::NilMethod(method)) => return Err(Fallback::nil_method(method)),
                        Err(GradeError::Db(err)) => return Err(Fallback::after_write(err)),
                    }
                }
            }
        }
    }

    // Deduplicate keeping last occurrence (`@submissions = @submissions.reverse.uniq.reverse`)
    let mut seen_ids: HashSet<i64> = HashSet::new();
    let mut deduped_rev: Vec<i64> = Vec::with_capacity(result_sub_ids.len());
    for id in result_sub_ids.into_iter().rev() {
        if seen_ids.insert(id) {
            deduped_rev.push(id);
        }
    }
    deduped_rev.reverse();
    let final_sub_ids = deduped_rev;

    if let Some((status, msg)) = grade_err {
        if want_html {
            let loc = format!("{}/courses/{}/gradebook", call.origin, course.id);
            return crate::routes::auth::session_cookie::flash_redirect(
                &call.ctx, &loc, "error", &msg, true,
            )
            .map_err(Fallback::after_write);
        }
        let error_code = if status == StatusCode::FORBIDDEN
            && msg.contains("maximum number of graders")
        {
            json!("MAX_GRADERS_REACHED")
        } else {
            Value::Null
        };
        let mut err_res = call.error(ApiError::Json(
            status,
            json!({ "errors": { "base": msg, "error_code": error_code } }),
        ));
        err_res.headers_mut().insert(
            axum::http::header::CACHE_CONTROL,
            axum::http::HeaderValue::from_static("no-store"),
        );
        err_res.headers_mut().insert(
            axum::http::header::PRAGMA,
            axum::http::HeaderValue::from_static("no-cache"),
        );
        return Ok(err_res);
    }

    if want_html {
        let loc = format!("{}/courses/{}/gradebook", call.origin, course.id);
        return crate::routes::auth::session_cookie::flash_redirect(
            &call.ctx,
            &loc,
            "notice",
            "Assignment submission was successfully updated.",
            true,
        )
        .map_err(Fallback::after_write);
    }

    // Serialize response (`submissions_json`)
    let mut subs: Vec<sgdb::SgSubmission> = Vec::with_capacity(final_sub_ids.len());
    for &sid in &final_sub_ids {
        let Some(s) = sgdb::find_submission_by_id(pool, sid).await? else {
            return Err(crate::api::Fallback::AFTER_WRITE);
        };
        subs.push(s);
    }

    let all_comments = sgdb::all_comments_for_submissions(pool, &final_sub_ids).await?;
    let all_versions = sgdb::versions_for_submissions(pool, &final_sub_ids).await?;
    let avatars = sgc::account_service_enabled(pool, course.account_id, "avatars").await?;

    let mut versions_by_sub: HashMap<i64, Vec<sgdb::SgVersionRow>> = HashMap::new();
    for v in all_versions {
        versions_by_sub.entry(v.versionable_id).or_default().push(v);
    }
    // Versions the save created went through the loaded association, so Rails
    // has them too; an updated one stays as it was loaded.
    for id in &stale_ids {
        let before = pre_save_versions.remove(id).unwrap_or_default();
        let created: Vec<sgdb::SgVersionRow> = versions_by_sub
            .remove(id)
            .unwrap_or_default()
            .into_iter()
            .filter(|v| !before.iter().any(|b| b.id == v.id))
            .collect();
        let mut merged = before;
        merged.extend(created);
        versions_by_sub.insert(*id, merged);
    }
    let mut comments_by_sub: HashMap<i64, Vec<sgdb::SgCommentRow>> = HashMap::new();
    let mut comment_user_ids: Vec<i64> = vec![viewer];
    for s in &subs {
        comment_user_ids.push(s.user_id);
    }
    for c in all_comments {
        if let Some(aid) = c.author_id {
            comment_user_ids.push(aid);
        }
        if let Some(sid) = c.submission_id {
            comments_by_sub.entry(sid).or_default().push(c);
        }
    }
    let users_by_id = sgc::map_by_id(
        sgdb::users_by_ids(pool, &sgc::unique_i64s(comment_user_ids)).await?,
        |u| u.id,
    );

    // Build `assignment_visible` per submission
    let vis_need = AssignmentNeed {
        course: Some(course.id),
        assignments: unique_asg_ids.clone(),
        submissions: final_sub_ids.clone(),
        users: {
            let mut u: Vec<i64> = subs.iter().map(|s| s.user_id).collect();
            u.push(viewer);
            sgc::unique_i64s(u)
        },
        viewer: Some(viewer),
        ..AssignmentNeed::default()
    };
    let vis_rows = AssignmentRows::load(pool, &vis_need, domain_root, now).await?;
    let (vis_gscope, vis_cw_scope) = vis_rows.policy_scopes(Some(viewer), domain_root);
    let mut vis_perm = crate::routes::submissions::SubPerm::load(
        &call,
        &vis_gscope,
        &vis_cw_scope,
        None,
    )
    .await?;

    let asg_visible_map: HashMap<i64, bool> = vis_perm
        .ask(|p| {
            let v = view(&call, p, &vis_rows.base);
            let av = AssignmentView {
                view: &v,
                rows: &vis_rows,
                encryption_key: &ek,
                jwt_key: jk,
            };
            subs.iter()
                .map(|s| {
                    let vis = av.assignment_visible_to_user(
                        &vis_rows.assignments[&s.assignment_id],
                        Some(s.user_id),
                    );
                    (s.id, vis)
                })
                .collect()
        })
        .await?;

    // Resolve grading standards for `entered_grade` if `points_deducted > 0`
    let grading_course = sg::load_grading_course(pool, course.id)
        .await?
        .ok_or(crate::api::Fallback::AFTER_WRITE)?;
    let mut gs_map: HashMap<i64, sg::GradingStandardData> = HashMap::new();
    for &aid in &unique_asg_ids {
        let gs = sg::resolve_grading_standard_or_default(pool, &asg_map[&aid], &grading_course, now)
            .await?;
        gs_map.insert(aid, gs);
    }

    // Resolve `anonymize` per assignment
    let mut anon_map: HashMap<i64, bool> = HashMap::new();
    for (&aid, sga) in &sga_map {
        let anon = if sgc::is_quiz_lti(sga) {
            sgc::anonymous_participants(sga)
        } else {
            sgc::anonymize_students(pool, sga).await?
        };
        anon_map.insert(aid, anon);
    }

    let student_anon: HashMap<i64, Option<String>> = subs
        .iter()
        .map(|s| (s.user_id, s.anonymous_id.clone()))
        .collect();
    let grader_anon: HashMap<i64, String> = HashMap::new();

    let mut out: Vec<Value> = Vec::with_capacity(subs.len());
    for sub in &subs {
        let sga = &sga_map[&sub.assignment_id];
        let asg = &asg_map[&sub.assignment_id];
        let anonymize = anon_map[&sub.assignment_id];
        let omitted = if anonymize { "user_id" } else { "anonymous_id" };

        // `apply_provisional_grade_filter!`: render the grader's provisional grade
        let provisional = provisional_by_sub.get(&sub.id);
        let filtered;
        let shown = match provisional {
            Some(pg) => {
                let mut f = sub.clone();
                f.grade = pg.grade.clone();
                f.score = pg.score;
                f.graded_at = pg.graded_at;
                f.grade_matches_current_submission = Some(match (sub.submitted_at, pg.graded_at) {
                    (Some(s), Some(g)) => s <= g,
                    _ => true,
                });
                filtered = f;
                &filtered
            }
            None => sub,
        };
        let mut obj = submission_attrs_map(shown);
        obj.shift_remove(omitted);

        let versions = versions_by_sub
            .get(&sub.id)
            .map(Vec::as_slice)
            .unwrap_or(&[]);
        let history = build_update_submission_history(
            shown,
            versions,
            sga,
            omitted,
            use_body_wc,
            now,
        );
        obj.insert("submission_history".into(), Value::Array(history));
        obj.insert("attachments".into(), Value::Array(vec![]));

        let entered_score = match (shown.score, shown.points_deducted) {
            (Some(s), Some(d)) => Some(s + d),
            (s, _) => s,
        };
        let entered_grade = if shown.points_deducted.is_some_and(|d| d > 0.0) {
            entered_score.map(|sc| {
                sg::score_to_grade(
                    sc,
                    None,
                    asg.points_possible,
                    asg.grading_type_str(),
                    &gs_map[&sub.assignment_id],
                )
            })
        } else if shown.points_deducted.is_some_and(|d| d == 0.0) {
            shown.grade.clone().or_else(|| entered_score.map(format_points_grade))
        } else {
            shown.grade.clone()
        };
        obj.insert(
            "entered_score".into(),
            entered_score.map_or(Value::Null, sgc::json_f64),
        );
        obj.insert("entered_grade".into(), json!(entered_grade));
        obj.insert(
            "word_count".into(),
            json!(submission_word_count(sub, use_body_wc)),
        );

        let sub_comments = comments_by_sub
            .get(&sub.id)
            .map(Vec::as_slice)
            .unwrap_or(&[]);
        let comments_json = sgperm
            .ask(|p| {
                let visible = sgc::filter_visible_comments(p, sga, sub, sub_comments, viewer);
                sgc::anonymous_moderated_submission_comments_json(
                    p,
                    sga,
                    &visible,
                    viewer,
                    avatars,
                    anonymize,
                    &ek,
                    &student_anon,
                    &grader_anon,
                    &users_by_id,
                )
            })
            .await?;
        let wrapped_comments: Vec<Value> = comments_json
            .into_iter()
            .map(|c| json!({ "submission_comment": c }))
            .collect();
        obj.insert("submission_comments".into(), Value::Array(wrapped_comments));

        // `methods: %i[late missing grading_status]` run on the filtered submission
        let (late, missing) = submission_late_missing(shown, sga, now);
        let status = submission_grading_status(shown);
        obj.insert("late".into(), json!(late));
        obj.insert("missing".into(), json!(missing));
        obj.insert("grading_status".into(), json!(status));
        obj.insert("assignment_visible".into(), json!(asg_visible_map[&sub.id]));
        if let Some(pg) = provisional {
            obj.insert("provisional_grade_id".into(), json!(pg.id));
        }

        if discussion_checkpoints_enabled {
            let (has_active, list) = if asg.has_sub_assignments {
                sub_assignment_submissions_json(pool, course.id, asg.id, sub.user_id, now).await?
            } else {
                (false, vec![])
            };
            obj.insert("has_sub_assignment_submissions".into(), json!(has_active));
            obj.insert("sub_assignment_submissions".into(), Value::Array(list));
        }

        out.push(json!({ "submission": Value::Object(obj) }));
    }

    let mut res = call.enc.render(StatusCode::CREATED, Value::Array(out));
    let location = format!("{}/courses/{}/gradebook", call.origin, course.id);
    res.headers_mut().insert(
        axum::http::header::LOCATION,
        axum::http::HeaderValue::from_str(&location)
            .map_err(crate::api::Fallback::after_write)?,
    );
    res.headers_mut().insert(
        axum::http::header::CACHE_CONTROL,
        axum::http::HeaderValue::from_static("no-store"),
    );
    res.headers_mut().insert(
        axum::http::header::PRAGMA,
        axum::http::HeaderValue::from_static("no-cache"),
    );
    Ok(res)
}

/// `Checkpoints::SubAssignmentSubmissionSerializer.serialize` mapped through
/// `sub_assignment_submission_json`, for a grader who can read every field.
async fn sub_assignment_submissions_json(
    pool: &canvas_db::PgPool,
    course_id: i64,
    parent_id: i64,
    user_id: i64,
    now: NaiveDateTime,
) -> Result<(bool, Vec<Value>), Fallback> {
    let mut out = Vec::new();
    let root_topic = canvas_db::submissions_checkpoints::assignment_root_topic(pool, parent_id).await?;
    for sid in canvas_db::gradebook_rows::active_sub_assignment_ids(pool, parent_id).await? {
        let Some(sa) = sg::load_grading_assignment(pool, sid).await? else {
            continue;
        };
        let Some(ss) = sg::load_submission_any_state(pool, sid, user_id).await? else {
            return Err(Fallback::raised(
                "Checkpoints::SubAssignmentSubmissionSerializer::MissingSubAssignmentSubmissionError",
                format!("Missing sub-assignment submission for user {user_id} and assignment {sid}"),
            ));
        };
        if ss.workflow_state == "deleted" {
            continue;
        }
        let completion_time = if ss.submission_type.as_deref() == Some("discussion_topic")
            && sa.sub_assignment_tag.as_deref() == Some("reply_to_entry")
        {
            if let Some((topic_id, _, req_replies)) = root_topic {
                let n = req_replies.max(1);
                canvas_db::submissions_checkpoints::nth_reply_created_at(pool, topic_id, user_id, n)
                    .await?
                    .or(ss.submitted_at)
            } else {
                ss.submitted_at
            }
        } else {
            ss.submitted_at
        };
        let f = |v: Option<f64>| v.map_or(Value::Null, sgc::json_f64);
        let mut m = serde_json::Map::new();
        m.insert("seconds_late".into(), json!(ss.seconds_late(now, completion_time)));
        m.insert("custom_grade_status_id".into(), json!(ss.custom_grade_status_id));
        m.insert("late_policy_status".into(), json!(ss.late_policy_status));
        m.insert("late".into(), json!(ss.late(now, completion_time)));
        m.insert("missing".into(), json!(ss.missing(&sa, now, completion_time)));
        m.insert("excused".into(), json!(ss.excused));
        let entered_score = ss.entered_score();
        let entered_grade = if ss.points_deducted.is_some_and(|d| d > 0.0) {
            if let Some(es) = entered_score {
                if let Some(gc) = sg::load_grading_course(pool, course_id).await? {
                    let gs = sg::resolve_grading_standard_or_default(pool, &sa, &gc, now).await?;
                    Some(sg::score_to_grade(
                        es,
                        None,
                        sa.points_possible,
                        sa.grading_type_str(),
                        &gs,
                    ))
                } else {
                    ss.grade.clone()
                }
            } else {
                ss.grade.clone()
            }
        } else {
            ss.grade.clone()
        };
        m.insert("entered_grade".into(), json!(entered_grade));
        m.insert("entered_score".into(), f(entered_score));
        m.insert("grade".into(), json!(ss.grade));
        m.insert("score".into(), f(ss.score));
        m.insert("user_id".into(), json!(ss.user_id));
        m.insert(
            "grade_matches_current_submission".into(),
            json!(ss.grade_matches_current_submission != Some(false)),
        );
        m.insert(
            "submitted_at".into(),
            json!(completion_time.map(|t| t.format("%Y-%m-%dT%H:%M:%SZ").to_string())),
        );
        m.insert("points_deducted".into(), f(ss.points_deducted));
        m.insert("sub_assignment_tag".into(), json!(sa.sub_assignment_tag));
        m.insert("published_grade".into(), json!(ss.published_grade));
        m.insert("published_score".into(), f(ss.published_score));
        out.push(Value::Object(m));
    }
    Ok((!out.is_empty(), out))
}

async fn has_previous_graded_version(
    pool: &canvas_db::PgPool,
    submission_id: i64,
) -> Result<bool, Fallback> {
    let rows = canvas_db::gradebook_rows::submission_version_yamls(pool, submission_id).await?;
    for yaml_opt in rows {
        if let Some(raw) = yaml_opt {
            let parsed = sgc::parse_yaml_object(&raw);
            if parsed
                .get("grade")
                .and_then(Value::as_str)
                .is_some_and(|g| !g.is_empty())
            {
                return Ok(true);
            }
        }
    }
    Ok(false)
}

fn expects_submission(a: &sgdb::SgAssignment) -> bool {
    let Some(st) = a.submission_types.as_deref() else {
        return false;
    };
    if st.trim().is_empty() {
        return false;
    }
    !matches!(
        st,
        "none" | "not_graded" | "wiki_page" | "on_paper" | "external_tool"
    )
}

fn submission_late_missing(
    sub: &sgdb::SgSubmission,
    a: &sgdb::SgAssignment,
    now: NaiveDateTime,
) -> (bool, bool) {
    if sub.excused.unwrap_or(false) || sub.custom_grade_status_id.is_some() {
        return (false, false);
    }
    let lp = sub
        .late_policy_status
        .as_deref()
        .filter(|s| !s.is_empty());

    let seconds_late = if lp == Some("late") {
        sub.seconds_late_override.unwrap_or(0)
    } else if let Some(due) = sub.cached_due_date {
        let mut tos = sub.submitted_at.unwrap_or(now);
        if sub.submission_type.as_deref() == Some("online_quiz")
            || sub.cached_quiz_lti.unwrap_or(false)
        {
            tos -= chrono::Duration::seconds(60);
        }
        if tos <= due {
            0
        } else {
            (tos - due).num_seconds()
        }
    } else {
        0
    };
    let past_due = seconds_late > 0;

    let late = if let Some(status) = lp {
        status == "late"
    } else {
        sub.submitted_at.is_some() && past_due
    };

    let missing = if sub.grader_id.is_some() && lp.is_none() {
        false
    } else if let Some(status) = lp {
        status == "missing"
    } else if sub.submitted_at.is_some() || !past_due {
        false
    } else {
        sub.cached_quiz_lti.unwrap_or(false) || sgc::is_quiz_lti(a) || expects_submission(a)
    };

    (late, missing)
}

fn submission_grading_status(sub: &sgdb::SgSubmission) -> Option<&'static str> {
    if sub.excused.unwrap_or(false) {
        return Some("excused");
    }
    if sub.workflow_state == "pending_review" {
        return Some("needs_review");
    }
    let needs_grading = sub.submission_type.is_some()
        && (sub.workflow_state == "pending_review"
            || (matches!(sub.workflow_state.as_str(), "submitted" | "graded")
                && (sub.score.is_none()
                    || !sub.grade_matches_current_submission.unwrap_or(false))));
    if needs_grading {
        return Some("needs_grading");
    }
    let graded = sub.excused.unwrap_or(false)
        || (sub.score.is_some() && sub.workflow_state == "graded");
    if graded {
        return Some("graded");
    }
    None
}

fn build_update_submission_history(
    sub: &sgdb::SgSubmission,
    versions: &[sgdb::SgVersionRow],
    a: &sgdb::SgAssignment,
    omitted: &str,
    use_body_wc: bool,
    now: NaiveDateTime,
) -> Vec<Value> {
    let build_one = |vsub: &sgdb::SgSubmission| -> Value {
        let mut inner = submission_attrs_map(vsub);
        inner.shift_remove(omitted);
        let (late, missing) = submission_late_missing(vsub, a, now);
        inner.insert("late".into(), json!(late));
        inner.insert("missing".into(), json!(missing));
        inner.insert(
            "word_count".into(),
            json!(submission_word_count(vsub, use_body_wc)),
        );
        json!({ "submission": Value::Object(inner) })
    };

    if versions.is_empty() {
        return vec![build_one(sub)];
    }

    let parse_ver = |ver: &sgdb::SgVersionRow| -> sgdb::SgSubmission {
        let parsed = ver
            .yaml
            .as_deref()
            .map(sgc::parse_yaml_object)
            .unwrap_or_default();
        let mut vsub = sub.clone();
        vsub.submitted_at = parsed
            .get("submitted_at")
            .and_then(crate::routes::speedgrader::json::parse_version_time);
        vsub.workflow_state = parsed
            .get("workflow_state")
            .and_then(Value::as_str)
            .unwrap_or("unsubmitted")
            .to_string();
        vsub.grade = parsed.get("grade").and_then(Value::as_str).map(str::to_string);
        vsub.grade_matches_current_submission = parsed
            .get("grade_matches_current_submission")
            .and_then(Value::as_bool);
        vsub.graded_at = parsed
            .get("graded_at")
            .and_then(crate::routes::speedgrader::json::parse_version_time);
        vsub.submission_type = parsed
            .get("submission_type")
            .and_then(Value::as_str)
            .map(str::to_string);
        vsub.score = parsed.get("score").and_then(Value::as_f64);
        vsub.published_score = parsed.get("published_score").and_then(Value::as_f64);
        vsub.published_grade = parsed
            .get("published_grade")
            .and_then(Value::as_str)
            .map(str::to_string);
        vsub.points_deducted = parsed.get("points_deducted").and_then(Value::as_f64);
        vsub.excused = parsed.get("excused").and_then(Value::as_bool);
        if let Some(t) = parsed
            .get("updated_at")
            .and_then(crate::routes::speedgrader::json::parse_version_time)
        {
            vsub.updated_at = Some(t);
        }
        vsub.attempt = parsed.get("attempt").and_then(Value::as_i64).map(|n| n as i32);
        vsub.posted_at = parsed
            .get("posted_at")
            .and_then(crate::routes::speedgrader::json::parse_version_time);
        vsub.body = parsed.get("body").and_then(Value::as_str).map(str::to_string);
        vsub.url = parsed.get("url").and_then(Value::as_str).map(str::to_string);
        vsub.grader_id = parsed.get("grader_id").and_then(Value::as_i64);
        vsub.body_word_count = parsed
            .get("body_word_count")
            .and_then(Value::as_i64)
            .map(|n| n as i32);
        vsub.late_policy_status = parsed
            .get("late_policy_status")
            .and_then(Value::as_str)
            .map(str::to_string);
        vsub.seconds_late_override = parsed.get("seconds_late_override").and_then(Value::as_i64);
        vsub.custom_grade_status_id = parsed.get("custom_grade_status_id").and_then(Value::as_i64);
        vsub.sticker = parsed.get("sticker").and_then(Value::as_str).map(str::to_string);
        vsub.graded_anonymously = parsed.get("graded_anonymously").and_then(Value::as_bool);
        if let Some(t) = parsed
            .get("cached_due_date")
            .and_then(crate::routes::speedgrader::json::parse_version_time)
        {
            vsub.cached_due_date = Some(t);
        }
        vsub
    };

    let mut seen_ts: HashSet<i64> = HashSet::new();
    let mut selected: Vec<sgdb::SgSubmission> = Vec::new();
    for ver in versions.iter().rev() {
        let vsub = parse_ver(ver);
        if let Some(ts) = vsub.submitted_at.map(|t| t.and_utc().timestamp()) {
            if seen_ts.insert(ts) {
                selected.push(vsub);
            }
        }
    }
    if selected.is_empty() {
        // `versions.to_a[0, 1]`: the association is ordered `number DESC`
        selected.push(parse_ver(versions.last().expect("non-empty versions")));
    }
    selected.sort_by_key(|v| v.submitted_at);
    selected.into_iter().map(|vsub| build_one(&vsub)).collect()
}
