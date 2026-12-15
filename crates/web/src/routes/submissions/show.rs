//! `GET /courses/:course_id/assignments/:assignment_id/submissions/:id` (`SubmissionsController#show`)
//! `GET /courses/:course_id/assignments/:assignment_id/anonymous_submissions/:anonymous_id` (`AnonymousSubmissionsController#show`)
//! and `?download=...` (`Submissions::DownloadsController#show`, `Submissions::AnonymousDownloadsController#show`).

use std::collections::{BTreeMap, HashMap};
use std::sync::OnceLock;

use axum::extract::Request;
use axum::response::Response;
use canvas_core::yaml::{self, Value as Yaml};
use canvas_db::speedgrader_rows as sgdb;
use canvas_db::submissions_rows as sdb;
use canvas_flags::{Env, Target};
use canvas_policy::coursework_facts::{self, Submission as PolicySubmission};
use canvas_policy::enrollment_facts::load_groups;
use canvas_policy::facts::Settings;
use canvas_policy::ids::{AccountId, CourseId, UserId};
use canvas_policy::Policy;
use canvas_serializers::assignment::{AssignmentNeed, AssignmentRows, AssignmentView};
use canvas_serializers::attachment::mime_class;
use canvas_serializers::submissions_ext::{
    SubmissionExtrasNeed, SubmissionExtrasRows, assignment_anonymize_students,
    assignment_post_manually, compute_read_state,
};
use chrono::NaiveDateTime;
use minijinja::{Environment, Value as Tpl, context};
use serde_json::{Map, Value, json};

use crate::routes::auth::crypto::random_bytes;
use crate::routes::speedgrader::common::{
    course_grants, global_id, grade_as_group, grades_published, json_f64, opt_time,
    permits_moderation, yaml_to_json,
};
use crate::routes::speedgrader::json::rubric_association_as_json;
use crate::routes::speedgrader::page::{
    build_rubric_full_json, render_rubric_dialog, render_rubric_full_for_show,
    resolve_outcome_proficiency_json,
};
use super::{
    context_user_name_display, encode_query, escape_html, format_datetime_event,
};
use crate::AppState;
use crate::api::Fallback;
use crate::page::{self, CourseShell, Crumb, Owner, Page, Req, Shell, assets};
use crate::policy_flags::PolicyFlags;
use crate::routes::submissions::{parse_local_id, strip_json_suffix, sub_jwt_key};

fn templates() -> &'static Environment<'static> {
    static ENV: OnceLock<Environment<'static>> = OnceLock::new();
    ENV.get_or_init(|| {
        let mut e = Environment::new();
        e.set_formatter(|out, state, value| {
            if matches!(state.auto_escape(), minijinja::AutoEscape::Html) && !value.is_safe() {
                out.write_str(&escape_html(&value.to_string()))?;
            } else {
                minijinja::escape_formatter(out, state, value)?;
            }
            Ok(())
        });
        e.add_template(
            "show.html",
            include_str!("../../../templates/submissions/show.html"),
        )
        .expect("submissions show template");
        e
    })
}

pub(super) async fn download_show(
    app: AppState,
    course_id: String,
    assignment_id: String,
    user_id: Option<String>,
    anonymous_id: Option<String>,
    req: Request,
) -> Response {
    let headers = req.headers().clone();
    page::serve(app, req, move |r| {
        download_show_action(r, course_id, assignment_id, user_id, anonymous_id, headers)
    })
    .await
}

pub(super) async fn submission_show(
    app: AppState,
    course_id: String,
    assignment_id: String,
    user_id: Option<String>,
    anonymous_id: Option<String>,
    req: Request,
) -> Response {
    let headers = req.headers().clone();
    page::serve(app, req, move |r| {
        submission_show_action(r, course_id, assignment_id, user_id, anonymous_id, headers)
    })
    .await
}

// ============================================================================
// Submissions::DownloadsController#show & AnonymousDownloadsController#show
// ============================================================================

async fn download_show_action(
    req: Req,
    raw_course: String,
    raw_asg: String,
    raw_user: Option<String>,
    raw_anon: Option<String>,
    headers: axum::http::HeaderMap,
) -> Result<Response, Fallback> {
    let cid = parse_local_id(&raw_course)?;
    let asg_id = parse_local_id(&raw_asg)?;
    let wants_json = raw_user.as_deref().is_some_and(|s| s.ends_with(".json"))
        || raw_anon.as_deref().is_some_and(|s| s.ends_with(".json"))
        || headers
            .get(axum::http::header::ACCEPT)
            .and_then(|v| v.to_str().ok())
            .is_some_and(|s| s.contains("application/json") && !s.contains("text/html"));

    let shell = Shell::load(&req).await?;
    let viewer = shell.user.id;
    let pool = req.ctx.app.db.default_pool();
    let domain_root = shell.root.id;
    let site_admin = shell.site_admin;
    let now = req.ctx.clock.now_naive();

    let Some(asg) = sgdb::assignment_in_course(pool, cid, asg_id, true).await? else {
        return Err(Fallback::NOT_FOUND);
    };

    let sub = if let Some(ref anon_raw) = raw_anon {
        let clean = strip_json_suffix(anon_raw);
        match sgdb::find_submission_by_anonymous_id(pool, asg.id, clean).await? {
            Some(s) => s,
            None => unsaved_submission(asg.id, 0, cid),
        }
    } else if let Some(ref user_raw) = raw_user {
        let uid = parse_local_id(user_raw)?;
        let Some(_u) = sdb::find_course_student_user(pool, cid, uid).await? else {
            if !wants_json {
                return render_user_not_found(&req, &shell.base_url, cid, Some(asg.id), &raw_asg, true)
                    .await;
            }
            return Err(Fallback::NOT_FOUND);
        };
        match sgdb::find_submission_by_user(pool, asg.id, uid).await? {
            Some(s) => s,
            None => unsaved_submission(asg.id, uid, cid),
        }
    } else {
        unreachable!("both routes pass a user_id or an anonymous_id");
    };

    // Authorization: course `:read` + `authorized_action(@submission, @current_user, :read)`
    let need = AssignmentNeed {
        course: Some(cid),
        assignments: vec![asg.id],
        submissions: if sub.id > 0 { vec![sub.id] } else { vec![] },
        users: vec![viewer, sub.user_id],
        viewer: Some(viewer),
        ..AssignmentNeed::default()
    };
    let rows = AssignmentRows::load(pool, &need, domain_root, now).await?;
    let (mut gscope, cw_scope) = rows.policy_scopes(Some(viewer), domain_root);
    gscope.accounts.extend([AccountId(site_admin), AccountId(domain_root)]);
    let mut facts = load_groups(pool, &gscope).await?;
    coursework_facts::load(pool, &mut facts, &cw_scope).await?;

    let synth_sub = PolicySubmission {
        id: 0,
        assignment_id: asg.id,
        course_id: CourseId(cid),
        user_id: UserId(sub.user_id),
        workflow_state: "unsubmitted".into(),
        submission_type: None,
        score: None,
        submitted_at: None,
        graded_at: None,
        posted_at: None,
        excused: false,
        grade_matches_current_submission: None,
        grader_id: None,
        grading_period_id: None,
        turnitin_data: Settings::default(),
    };

    let env = Env {
        pool,
        registry: &req.ctx.app.flags,
        site_admin_id: Some(site_admin),
        domain_root_account_id: Some(domain_root),
        local: req.ctx.app.test_mode,
    };
    let mut flags = PolicyFlags::new(&req.ctx.app.flags);
    let can_read = flags
        .settle(&env, |features| {
            let p = Policy::new(&facts, features, now);
            let sub_ok = if sub.id > 0 {
                p.facts
                    .coursework
                    .submissions
                    .get(&sub.id)
                    .is_some_and(|sf| p.grants(sf, Some(UserId(viewer)), "read"))
            } else {
                p.grants(&synth_sub, Some(UserId(viewer)), "read")
            };
            course_grants(&p, cid, viewer, "read") && sub_ok
        })
        .await?;
    if !can_read {
        if wants_json {
            let body = json!({"status": "unauthorized", "errors": [{"message": "user not authorized to perform that action"}]}).to_string();
            return Ok(axum::http::Response::builder()
                .status(axum::http::StatusCode::UNAUTHORIZED)
                .header(axum::http::header::CONTENT_TYPE, "application/json; charset=utf-8")
                .body(axum::body::Body::from(body))
                .unwrap());
        }
        let course_shell = CourseShell::load(&req, &shell, cid, &["read"]).await?;
        return crate::routes::discussions::pages::render_course_unauthorized(
            &req,
            &shell,
            course_shell,
            &headers,
            crate::routes::discussions::pages::CourseUnauthOpts {
                js_env_from_view: true,
                ..Default::default()
            },
        )
        .await;
    }

    // `Submissions::AttachmentForSubmissionDownload#attachment`:
    // `raise ActiveRecord::RecordNotFound unless download_id.present?`
    // where `download_id = options[:download].nil? ? nil : options[:download].to_i`
    let Some(download_raw) = req.params.get("download") else {
        return Err(Fallback::NOT_FOUND);
    };
    let download_id = crate::api::paginate::ruby_to_i(download_raw);

    let mut matched = false;
    if let Some(cid_str) = req.params.get("comment_id").filter(|s| !s.is_empty()) {
        if let Ok(comment_id) = cid_str.parse::<i64>() {
            if let Some(cmt) =
                sgdb::submission_comment_by_id_for_submission(pool, sub.id, comment_id).await?
            {
                if parse_csv_ids(cmt.attachment_ids.as_deref()).contains(&download_id) {
                    matched = true;
                }
            } else {
                return Err(Fallback::NOT_FOUND);
            }
        }
    }
    if !matched && sub.attachment_id == Some(download_id) {
        matched = true;
    }
    if !matched && parse_csv_ids(sub.attachment_ids.as_deref()).contains(&download_id) {
        matched = true;
    }
    if !matched && sub.id > 0 && download_id > 0 {
        let versions = sdb::submission_versions_for_submissions(pool, &[sub.id]).await?;
        for v in versions {
            let Some(raw_yaml) = v.yaml.as_deref() else {
                continue;
            };
            let Ok(y) = yaml::decode(raw_yaml) else {
                continue;
            };
            let entries = match &y {
                Yaml::Hash(e) | Yaml::HashWithIndifferentAccess(e) => e.as_slice(),
                _ => continue,
            };
            for (k, v) in entries {
                if matches!(k, Yaml::Str(s) | Yaml::Symbol(s) if s == "attachment_id") {
                    if let Yaml::Int(aid) = v {
                        if *aid == download_id {
                            matched = true;
                            break;
                        }
                    }
                }
                if matches!(k, Yaml::Str(s) | Yaml::Symbol(s) if s == "attachment_ids") {
                    if let Yaml::Str(csv) = v {
                        if parse_csv_ids(Some(csv)).contains(&download_id) {
                            matched = true;
                            break;
                        }
                    }
                }
            }
            if matched {
                break;
            }
        }
    }

    let att = if matched && download_id > 0 {
        sgdb::attachments_for_download_by_ids(pool, &[download_id])
            .await?
            .into_iter()
            .next()
    } else {
        None
    };

    let Some(att) = att else {
        if wants_json {
            return Ok(axum::response::IntoResponse::into_response(axum::Json(Value::Null)));
        }
        return Err(Fallback::nil_method("context"));
    };

    if wants_json {
        return Ok(axum::response::IntoResponse::into_response(axum::Json(json!({
            "id": att.id,
            "uuid": att.uuid,
            "context_id": att.context_id,
            "context_type": att.context_type,
        }))));
    }

    let att_root = att.root_account_id.unwrap_or(domain_root);
    let att_root_target = Target::load(&env, canvas_db::feature_flags::ContextRef::Account(att_root))
        .await?
        .ok_or(Fallback::NOT_FOUND)?;
    let disable_verifier = env
        .feature_enabled(&att_root_target, "disable_file_verifier_access")
        .await?;
    let file_assoc_access = env
        .feature_enabled(&att_root_target, "file_association_access")
        .await?;

    let mut qp: BTreeMap<&str, String> = BTreeMap::new();
    if let Some(inline_val) = req.params.get("inline") {
        qp.insert("inline", inline_val.to_string());
    } else {
        qp.insert("download_frd", "true".into());
    }
    if !disable_verifier {
        if let Some(ref u) = att.uuid {
            qp.insert("verifier", u.clone());
        }
    }
    if file_assoc_access {
        if let Some(loc_param) = req.params.get("location").filter(|s| !s.is_empty()) {
            qp.insert("location", loc_param.to_string());
        }
    }

    let base = shell.base_url.as_str();
    let path = if (att.context_type == "Submission" && att.context_id == sub.id)
        || (att.context_type == "Assignment" && att.context_id == asg.id)
    {
        format!("{base}/files/{}/download", att.id)
    } else {
        match att.context_type.as_str() {
            "User" => format!("{base}/users/{}/files/{}/download", att.context_id, att.id),
            "Course" => format!("{base}/courses/{}/files/{}/download", att.context_id, att.id),
            "Group" => format!("{base}/groups/{}/files/{}/download", att.context_id, att.id),
            "Account" => format!("{base}/accounts/{}/files/{}/download", att.context_id, att.id),
            _ => format!("{base}/files/{}/download", att.id),
        }
    };
    let loc = if qp.is_empty() {
        path
    } else {
        format!("{path}?{}", encode_query(&qp))
    };
    Ok(crate::redirect::found(&loc))
}


/// `Submissions::ShowHelper#render_user_not_found` as HTML: with `@assignment`
/// set, the user wasn't a student; without, the assignment wasn't found (or
/// is a deleted discussion). Both flash and redirect. `after_actions` is false
/// from a `rescue_from` (the previews), which skips `cache_buster`.
pub(super) async fn render_user_not_found(
    req: &Req,
    base_url: &str,
    course_id: i64,
    assignment_id: Option<i64>,
    raw_assignment_id: &str,
    after_actions: bool,
) -> Result<Response, Fallback> {
    let (loc, kind, msg) = match assignment_id {
        Some(aid) => (
            format!("{base_url}/courses/{course_id}/assignments/{aid}"),
            "error",
            "The specified user is not a student in this course",
        ),
        None => {
            let pool = req.ctx.app.db.default_pool();
            // `Assignment.find_by(id: params.fetch(:assignment_id))` in any course
            let id = crate::api::paginate::ruby_to_i(strip_json_suffix(raw_assignment_id));
            let deleted_discussion = sdb::assignment_is_deleted_discussion(pool, id).await?;
            let (kind, msg) = if deleted_discussion {
                ("notice", "This Discussion has been deleted")
            } else {
                ("error", "The specified assignment could not be found")
            };
            (format!("{base_url}/courses/{course_id}"), kind, msg)
        }
    };
    crate::routes::auth::session_cookie::flash_redirect(&req.ctx, &loc, kind, msg, after_actions)
}

// ============================================================================
// SubmissionsController#show & AnonymousSubmissionsController#show
// ============================================================================

async fn submission_show_action(
    req: Req,
    raw_course: String,
    raw_asg: String,
    raw_user: Option<String>,
    raw_anon: Option<String>,
    headers: axum::http::HeaderMap,
) -> Result<Response, Fallback> {
    let is_anon = raw_anon.is_some();
    // `layout: (params[:embed] == "true") ? "mobile_embed" : true`
    let mobile_embed = req.params.get("embed") == Some("true");

    let cid = parse_local_id(&raw_course)?;
    let asg_id = parse_local_id(&raw_asg)?;

    if req.ctx.login.is_none() {
        return Err(Fallback::UNAUTHORIZED);
    }
    let shell = if mobile_embed { Shell::load_allow_embed(&req).await? } else { Shell::load_k5(&req).await? };
    let course_shell = CourseShell::load_k5(
        &req,
        &shell,
        cid,
        &[
            "manage_grades",
            "view_all_grades",
            "read_as_admin",
            "manage_rubrics",
            "read",
        ],
    )
    .await?;

    let pool = req.ctx.app.db.default_pool();
    let viewer = shell.user.id;
    let domain_root = shell.root.id;
    let now = req.ctx.clock.now_naive();

    let env = Env {
        pool,
        registry: &req.ctx.app.flags,
        site_admin_id: Some(shell.site_admin),
        domain_root_account_id: Some(domain_root),
        local: req.ctx.app.test_mode,
    };

    // Check Horizon / Canvas Career mode (`before_action :load_canvas_career`)
    let force_classic = req
        .params
        .get("force_classic")
        .is_some_and(|s| matches!(s.to_ascii_lowercase().as_str(), "true" | "1" | "t"));
    let has_invitation = req
        .params
        .get("invitation")
        .is_some_and(|s| !s.is_empty());
    let course_target = Target::existing(&env, canvas_db::feature_flags::ContextRef::Course(cid))
        .await?;
    let Some(course) = sgdb::course_by_id(pool, cid).await? else {
        return Err(Fallback::NOT_FOUND);
    };
    if !force_classic && !has_invitation {
        let is_horizon = sdb::course_horizon_course(pool, cid).await?
            && env
                .feature_enabled(
                    &Target::existing(
                        &env,
                        canvas_db::feature_flags::ContextRef::Account(course.root_account_id),
                    )
                    .await?,
                    "horizon_course_setting",
                )
                .await?;
        if is_horizon {
            return Ok(crate::redirect::found(&format!(
                "{}/career{}",
                shell.base_url, req.fullpath
            )));
        }
    }
    let Some(asg) = sgdb::assignment_in_course(pool, cid, asg_id, true).await? else {
        return render_user_not_found(&req, &shell.base_url, cid, None, &raw_asg, true).await;
    };

    // `Assignment#checkpoints_parent?`
    let checkpoints_parent = asg.has_sub_assignments.unwrap_or(false)
        && (shell.flag(Owner::SiteAdmin, "discussion_checkpoints")
            || env.feature_enabled(&course_target, "discussion_checkpoints").await?);

    // Resolve target user & submission matching `SubmissionForShow` / `AnonymousSubmissionForShow`
    let mut unsaved = false;
    let (target_user, mut sub) = if let Some(ref anon_raw) = raw_anon {
        let clean = strip_json_suffix(anon_raw);
        let Some(sub) = sgdb::find_submission_by_anonymous_id(pool, asg.id, clean).await? else {
            return render_user_not_found(&req, &shell.base_url, cid, Some(asg.id), &raw_asg, true)
                .await;
        };
        let users = sdb::find_preview_users_by_ids(pool, &[sub.user_id]).await?;
        let Some(u) = users.into_iter().next() else {
            return render_user_not_found(&req, &shell.base_url, cid, Some(asg.id), &raw_asg, true)
                .await;
        };
        (u, sub)
    } else if let Some(ref user_raw) = raw_user {
        let uid = parse_local_id(user_raw)?;
        let Some(u) = sdb::find_course_student_user(pool, cid, uid).await? else {
            return render_user_not_found(&req, &shell.base_url, cid, Some(asg.id), &raw_asg, true).await;
        };
        // `assignment.submissions.where(user_id:).first_or_initialize`
        let sub = match sgdb::find_submission_by_user(pool, asg.id, uid).await? {
            Some(sub) => sub,
            None => {
                unsaved = true;
                unsaved_submission(asg.id, uid, cid)
            }
        };
        (u, sub)
    } else {
        unreachable!("both routes pass a user_id or an anonymous_id");
    };

    let target_uid = target_user.id;

    // `find_checkpoint(REPLY_TO_TOPIC / REPLY_TO_ENTRY)` and each one's submission for the owner
    let mut checkpoints: Vec<(&'static str, sgdb::SgAssignment, sgdb::SgSubmission)> = Vec::new();
    if checkpoints_parent {
        let tags = sdb::checkpoint_tags_for_parent(pool, asg.id).await?;
        for tag in ["reply_to_topic", "reply_to_entry"] {
            let Some(cp_id) = tags
                .iter()
                .find(|(_, t)| t.as_deref() == Some(tag))
                .map(|(id, _)| *id)
            else {
                continue;
            };
            let Some(cp_asg) = sgdb::assignment_in_course(pool, cid, cp_id, false).await? else {
                continue;
            };
            let Some(cp_sub) = sgdb::find_submission_by_user(pool, cp_id, target_uid).await? else {
                continue;
            };
            checkpoints.push((tag, cp_asg, cp_sub));
        }
    }

    // Load assessment requests for this submission
    let sub_ars = sgdb::assessment_requests_for_submission(pool, sub.id).await?;
    let assessment_req = sub_ars.iter().find(|ar| ar.assessor_id == viewer);
    let is_peer_reviewer = assessment_req.is_some();

    // Load enrollments for observer check & peer-review/group checks
    let all_enrolls = sdb::course_enrollments(pool, cid).await?;
    let current_user_is_observer_of_owner = all_enrolls.iter().any(|e| {
        e.user_id == viewer
            && e.kind == "ObserverEnrollment"
            && e.workflow_state == "active"
            && e.associated_user_id == Some(target_uid)
    });

    // Load rubric association & rubric
    let rubric_assoc = sgdb::active_rubric_association_for_assignment(pool, asg.id).await?;
    let rubric = match rubric_assoc.as_ref() {
        Some(assoc) => sgdb::find_rubric(pool, assoc.rubric_id).await?,
        None => None,
    };

    // Load Policy & AssignmentRows
    let mut users_needed = vec![viewer, target_uid];
    if let Some(pid) = sub.proxy_submitter_id {
        users_needed.push(pid);
    }
    let need = AssignmentNeed {
        course: Some(cid),
        assignments: std::iter::once(asg.id).chain(checkpoints.iter().map(|c| c.1.id)).collect(),
        submissions: std::iter::once(sub.id).chain(checkpoints.iter().map(|c| c.2.id)).collect(),
        users: users_needed,
        viewer: Some(viewer),
        ..AssignmentNeed::default()
    };
    let rows = AssignmentRows::load(pool, &need, domain_root, now).await?;
    let asg_row = &rows.assignments[&asg.id];
    let (mut gscope, cw_scope) = rows.policy_scopes(Some(viewer), domain_root);
    gscope.accounts.extend([
        AccountId(shell.site_admin),
        AccountId(domain_root),
        AccountId(course.account_id),
        AccountId(course.root_account_id),
    ]);
    let mut facts = load_groups(pool, &gscope).await?;
    coursework_facts::load(pool, &mut facts, &cw_scope).await?;

    let ek = req
        .ctx
        .app
        .encryption_keys.current()
        .to_string();
    let jk = sub_jwt_key()?;
    let base_url = req.base_url();

    // Load submission comments & rubric assessments so we can evaluate their policies too
    let all_comments = {
        let raw = sgdb::all_comments_for_submissions(pool, &[sub.id]).await?;
        if grade_as_group(&asg) {
            let has_groups = match asg.group_category_id {
                Some(gcid) => sgdb::category_has_active_groups(pool, gcid).await?,
                None => false,
            };
            if has_groups {
                raw.into_iter().filter(|c| c.group_comment_id.is_some()).collect()
            } else {
                raw
            }
        } else {
            raw
        }
    };

    let raw_rubric_assessments = if rubric_assoc.is_some() {
        sgdb::rubric_assessments_for_submission(pool, sub.id).await?
    } else {
        vec![]
    };

    // Gather all user IDs whose `view_all_grades` / `manage_rubrics` we need to check
    let mut extra_user_ids: Vec<i64> = Vec::new();
    for c in &all_comments {
        if let Some(aid) = c.author_id {
            extra_user_ids.push(aid);
        }
    }
    for ra in &raw_rubric_assessments {
        extra_user_ids.push(ra.assessor_id);
    }
    extra_user_ids.sort_unstable();
    extra_user_ids.dedup();
    if !extra_user_ids.is_empty() {
        let mut extra_scope = gscope.clone();
        extra_scope.users.extend(extra_user_ids.iter().copied().map(UserId));
        facts = load_groups(pool, &extra_scope).await?;
        coursework_facts::load(pool, &mut facts, &cw_scope).await?;
    }

    let synth_sub = PolicySubmission {
        id: 0,
        assignment_id: asg.id,
        course_id: CourseId(cid),
        user_id: UserId(target_uid),
        workflow_state: "unsubmitted".into(),
        submission_type: None,
        score: None,
        submitted_at: None,
        graded_at: None,
        posted_at: None,
        excused: false,
        grade_matches_current_submission: None,
        grader_id: None,
        grading_period_id: None,
        turnitin_data: Settings::default(),
    };

    let mut flags = PolicyFlags::new(&req.ctx.app.flags);
    struct PermsOut {
        asg_anonymize: bool,
        can_read_sub: bool,
        is_site_admin_update: bool,
        can_read_course: bool,
        can_grade_asg: bool,
        can_grade_sub: bool,
        can_read_grade_sub: bool,
        asg_user_can_read_grades: bool,
        can_submit_asg: bool,
        can_comment_sub: bool,
        can_make_group_comment: bool,
        account_make_submission_comments: bool,
        can_update_asg: bool,
        post_manually: bool,
        permits_mod: bool,
        can_manage_grades: bool,
        can_view_all_grades: bool,
        can_manage_rubrics: bool,
        can_read_rubric: bool,
        author_can_view_all_grades: HashMap<i64, bool>,
        assessor_can_manage_rubrics: HashMap<i64, bool>,
        /// per checkpoint: `(post_manually, can_grade_asg, read_grade)`, `None` without facts
        checkpoint_perms: Vec<Option<(bool, bool, bool)>>,
        /// `course.account.grants_right?(user, :manage)`
        account_manage: bool,
    }

    let perms = flags
        .settle(&env, |features| {
            let p = Policy::new(&facts, features, now);
            let v = canvas_serializers::View {
                p: &p,
                rows: &rows.base,
                viewer: Some(viewer),
                origin: &base_url,
                domain_root,
            };
            let av = AssignmentView {
                view: &v,
                rows: &rows,
                encryption_key: &ek,
                jwt_key: jk,
            };
            let asg_anonymize = assignment_anonymize_students(&av, asg_row);
            let sub_fact = p
                .facts
                .coursework
                .submissions
                .get(&sub.id)
                .unwrap_or(&synth_sub);
            let asg_fact = p.facts.coursework.assignments.get(&asg.id);
            let can_read_sub = p.grants(sub_fact, Some(UserId(viewer)), "read");
            let is_site_admin_update = p
                .facts
                .accounts
                .get(&AccountId(shell.site_admin))
                .is_some_and(|a| p.grants(a, Some(UserId(viewer)), "update"));
            let can_read_course = course_grants(&p, cid, viewer, "read");
            let can_grade_asg =
                asg_fact.is_some_and(|af| p.grants(af, Some(UserId(viewer)), "grade"));
            let can_grade_sub = p.grants(sub_fact, Some(UserId(viewer)), "grade");
            let can_read_grade_sub = p.grants(sub_fact, Some(UserId(viewer)), "read_grade");
            let can_manage_grades = course_grants(&p, cid, viewer, "manage_grades");
            let can_view_all_grades = course_grants(&p, cid, viewer, "view_all_grades");
            let can_manage_rubrics = course_grants(&p, cid, viewer, "manage_rubrics");
            let asg_user_can_read_grades = can_grade_asg || can_view_all_grades || can_manage_grades;
            let can_submit_asg =
                asg_fact.is_some_and(|af| p.grants(af, Some(UserId(viewer)), "submit"));
            let can_comment_sub = p.grants(sub_fact, Some(UserId(viewer)), "comment");
            let can_make_group_comment =
                p.grants(sub_fact, Some(UserId(viewer)), "make_group_comment");
            let account_make_submission_comments = p
                .facts
                .accounts
                .get(&AccountId(course.account_id))
                .is_some_and(|a| p.grants(a, Some(UserId(viewer)), "make_submission_comments"));
            let can_update_asg =
                asg_fact.is_some_and(|af| p.grants(af, Some(UserId(viewer)), "update"));
            let post_manually = assignment_post_manually(&av, asg_row);
            let permits_mod = permits_moderation(&p, &asg, viewer);
            // `Rubric#grants_right?(user, :read)` — true for anyone who can read the course or manage rubrics
            let can_read_rubric = can_read_course || can_manage_rubrics;

            let mut author_can_view_all_grades = HashMap::new();
            for c in &all_comments {
                if let Some(aid) = c.author_id {
                    author_can_view_all_grades
                        .entry(aid)
                        .or_insert_with(|| course_grants(&p, cid, aid, "view_all_grades"));
                }
            }
            let mut assessor_can_manage_rubrics = HashMap::new();
            for ra in &raw_rubric_assessments {
                assessor_can_manage_rubrics
                    .entry(ra.assessor_id)
                    .or_insert_with(|| course_grants(&p, cid, ra.assessor_id, "manage_rubrics"));
            }

            let checkpoint_perms = checkpoints
                .iter()
                .map(|(_, cp_asg, cp_sub)| {
                    let row = rows.assignments.get(&cp_asg.id)?;
                    let sf = p.facts.coursework.submissions.get(&cp_sub.id)?;
                    let af = p.facts.coursework.assignments.get(&cp_asg.id)?;
                    Some((
                        assignment_post_manually(&av, row),
                        p.grants(af, Some(UserId(viewer)), "grade"),
                        p.grants(sf, Some(UserId(viewer)), "read_grade"),
                    ))
                })
                .collect();

            let account_manage = p
                .facts
                .accounts
                .get(&AccountId(course.account_id))
                .is_some_and(|a| p.grants(a, Some(UserId(viewer)), "manage"));
            PermsOut {
                account_manage,
                checkpoint_perms,
                asg_anonymize,
                can_read_sub,
                is_site_admin_update,
                can_read_course,
                can_grade_asg,
                can_grade_sub,
                can_read_grade_sub,
                asg_user_can_read_grades,
                can_submit_asg,
                can_comment_sub,
                can_make_group_comment,
                account_make_submission_comments,
                can_update_asg,
                post_manually,
                permits_mod,
                can_manage_grades,
                can_view_all_grades,
                can_manage_rubrics,
                can_read_rubric,
                author_can_view_all_grades,
                assessor_can_manage_rubrics,
            }
        })
        .await?;

    // --- Authorization gates matching SubmissionsController#show / AnonymousSubmissionsController#show ---
    let can_view_details = perms.can_read_sub
        && (!perms.asg_anonymize
            || viewer == target_uid
            || is_peer_reviewer
            || current_user_is_observer_of_owner
            || perms.is_site_admin_update);

    if !can_view_details {
        if is_anon {
            return render_user_not_found(&req, &shell.base_url, cid, Some(asg.id), &raw_asg, true)
                .await;
        }
        return crate::routes::discussions::pages::render_course_unauthorized(
            &req,
            &shell,
            course_shell,
            &headers,
            crate::routes::discussions::pages::CourseUnauthOpts {
                js_env_from_view: true,
                ..Default::default()
            },
        )
        .await;
    }
    let asg_anon_peer_reviews = asg.anonymous_peer_reviews.unwrap_or(false);
    if !is_anon && asg_anon_peer_reviews && is_peer_reviewer {
        return crate::routes::discussions::pages::render_course_unauthorized(
            &req,
            &shell,
            course_shell,
            &headers,
            crate::routes::discussions::pages::CourseUnauthOpts {
                js_env_from_view: true,
                ..Default::default()
            },
        )
        .await;
    }
    if !perms.can_read_course {
        return crate::routes::discussions::pages::render_course_unauthorized(
            &req,
            &shell,
            course_shell,
            &headers,
            crate::routes::discussions::pages::CourseUnauthOpts {
                js_env_from_view: true,
                ..Default::default()
            },
        )
        .await;
    }

    let course_root_target = Target::load(
        &env,
        canvas_db::feature_flags::ContextRef::Account(course.root_account_id),
    )
    .await?
    .ok_or(Fallback::NOT_FOUND)?;

    // Check `restrict_quantitative_data` (`applies_to: RootAccount` + course setting)
    let restrict_quant_course = course
        .settings
        .as_deref()
        .and_then(|s| yaml::decode(s).ok())
        .is_some_and(|y| yaml_bool_key(&y, "restrict_quantitative_data"));
    // `Course#restrict_quantitative_data?(user)`: only account admins are exempt
    let restrict_quant = restrict_quant_course
        && env.feature_enabled(&course_root_target, "restrict_quantitative_data").await?
        && !perms.account_manage;
    // `ShowPresenter#entered_grade` under restricted quantitative data: the score as a letter grade
    let rqd_letter_grade: Option<Option<String>> = if restrict_quant {
        let grading_type = asg.grading_type.as_deref().unwrap_or("points");
        match (sub.score, grading_type) {
            (None, _) => Some(Some("-".to_string())),
            (_, "pass_fail") => None,
            (Some(score), _) => {
                if let (Some(pp), Some(ga), Some(gc)) = (
                    asg.points_possible.filter(|p| *p > 0.0),
                    canvas_db::submissions_grading::load_grading_assignment(pool, asg.id).await?,
                    canvas_db::submissions_grading::load_grading_course(pool, cid).await?,
                ) {
                    let gs = canvas_db::submissions_grading::resolve_grading_standard_or_default(
                        pool, &ga, &gc, now,
                    )
                    .await?;
                    let g = canvas_db::submissions_grading::score_to_grade(
                        score,
                        None,
                        Some(pp),
                        "letter_grade",
                        &gs,
                    );
                    Some(Some(replace_dash_with_minus(&g)))
                } else {
                    Some(Some("-".to_string()))
                }
            }
        }
    } else {
        None
    };

    // Check outcome_proficiency (`SubmissionsBaseController#outcome_proficiency`)
    let non_scoring_rubrics = shell.flag(Owner::Root, "non_scoring_rubrics");
    let course_root_non_scoring = env
        .feature_enabled(&course_root_target, "non_scoring_rubrics")
        .await?;
    let outcome_proficiency_val = if course_root_non_scoring {
        let acct_mastery = env
            .feature_enabled(&course_root_target, "account_level_mastery_scales")
            .await?;
        let has_prof = sgdb::has_active_outcome_proficiency(
            pool,
            course.account_id,
            course.root_account_id,
        )
        .await?;
        if acct_mastery || has_prof {
            resolve_outcome_proficiency_json(pool, &course, acct_mastery, now).await?
        } else {
            Value::Null
        }
    } else {
        Value::Null
    };

    // Check Kaltura plugin setting
    let kaltura_enabled = sdb::plugin_setting_enabled(pool, "kaltura").await?;

    // Check `mark_read` side effect when student views their own submission
    // (an unsaved submission reads as "read": nothing to write)
    if sub.user_id == viewer && !unsaved {
        let extras_need = SubmissionExtrasNeed {
            submissions: vec![sub.id],
            assignments: vec![asg.id],
            include_comments: true,
            include_read_state: true,
            viewer: Some(viewer),
            ..SubmissionExtrasNeed::default()
        };
        let extras =
            SubmissionExtrasRows::load(pool, &extras_need, &rows.submissions, domain_root).await?;
        let current_rs = compute_read_state(&extras, &rows.submissions[&sub.id], asg_row, Some(viewer));
        if current_rs != "read" {
            let content_posted = if perms.post_manually {
                sub.posted_at.is_some()
            } else {
                true
            };
            // write-safety: Rails' rerun finds them read
            sdb::update_stream_item_instances_read_state(pool, sub.id, viewer, "read").await?;
            sdb::participate_submission(
                pool,
                sub.id,
                cid,
                viewer,
                asg.root_account_id.unwrap_or(course.root_account_id),
                "grade",
                "read",
                content_posted,
                now,
            )
            .await?;
        }
        // `sub_assignment_submissions.where(user: @current_user).find_each(&:mark_read)`
        for ((_, cp_asg, cp_sub), cp_perm) in checkpoints.iter().zip(&perms.checkpoint_perms) {
            let Some((cp_post_manually, _, _)) = *cp_perm else {
                continue;
            };
            let (Some(cp_row), Some(cp_sub_row)) =
                (rows.assignments.get(&cp_asg.id), rows.submissions.get(&cp_sub.id))
            else {
                continue;
            };
            let cp_need = SubmissionExtrasNeed {
                submissions: vec![cp_sub.id],
                assignments: vec![cp_asg.id],
                include_comments: true,
                include_read_state: true,
                viewer: Some(viewer),
                ..SubmissionExtrasNeed::default()
            };
            let cp_extras =
                SubmissionExtrasRows::load(pool, &cp_need, &rows.submissions, domain_root).await?;
            if compute_read_state(&cp_extras, cp_sub_row, cp_row, Some(viewer)) != "read" {
                let content_posted = !cp_post_manually || cp_sub.posted_at.is_some();
                // write-safety: Rails' rerun finds them read
                sdb::update_stream_item_instances_read_state(pool, cp_sub.id, viewer, "read").await?;
                sdb::participate_submission(
                    pool,
                    cp_sub.id,
                    cid,
                    viewer,
                    cp_asg.root_account_id.unwrap_or(course.root_account_id),
                    "grade",
                    "read",
                    content_posted,
                    now,
                )
                .await?;
            }
        }
    }

    // Feature flags for ENV / view
    let outcome_extra_credit = env
        .feature_enabled(&course_target, "outcome_extra_credit")
        .await?;
    let emojis_enabled = env
        .feature_enabled(&course_target, "submission_comment_emojis")
        .await?;
    let file_assoc_access = env
        .feature_enabled(&course_root_target, "file_association_access")
        .await?;
    let emoji_deny_list = shell
        .root
        .settings
        .as_deref()
        .and_then(|s| yaml::decode(s).ok())
        .and_then(|y| yaml_key_json(&y, "emoji_deny_list"))
        .unwrap_or(Value::Null);

    // Tardiness & grading helpers
    let is_excused = sub.excused.unwrap_or(false);
    let graded = is_excused || (sub.score.is_some() && sub.workflow_state == "graded");
    let resubmitted = sub.score.is_some()
        && sub.workflow_state == "submitted"
        && sub.grade_matches_current_submission == Some(false);
    let posted = sub.posted_at.is_some();
    let hide_grade_from_student = if perms.post_manually {
        !posted
    } else {
        (graded || resubmitted) && !posted
    };
    let user_can_read_grade = if perms.asg_user_can_read_grades {
        true
    } else if hide_grade_from_student {
        false
    } else if viewer == target_uid {
        true
    } else {
        perms.can_read_grade_sub
    };

    let updated_plagiarism_icons =
        env.feature_enabled(&course_root_target, "new_gradebook_plagiarism_indicator").await?;
    let current_submission_graded = sub.workflow_state == "graded"
        && (sub.submitted_at.is_none()
            || sub.graded_at.is_some_and(|g| sub.submitted_at.is_some_and(|s| g >= s)));
    let mut score_refresh = None;
    let plagiarism_html = crate::routes::submissions::show_vericite::header_html(
        pool,
        &crate::routes::submissions::show_vericite::Facts {
            turnitin_data: sub.turnitin_data.as_deref(),
            turnitin_settings: asg.turnitin_settings.as_deref(),
            submission_id: sub.id,
            submission_user_id: target_uid,
            assignment_id: asg.id,
            course_id: cid,
            course_account_id: course.account_id,
            posted,
            current_submission_graded,
            assignment_due_at: asg.due_at,
            now,
            viewer,
            read_grade_for_plagiarism: perms.asg_user_can_read_grades || viewer == target_uid || perms.can_read_grade_sub,
            manage_or_view_all_grades: perms.can_manage_grades || perms.can_view_all_grades,
            peer_reviews: asg.peer_reviews.unwrap_or(false),
            updated_icons: updated_plagiarism_icons,
        },
        &mut score_refresh,
    )
    .await?;
    // The in-memory score check timestamp reaches the page even if Rails
    // does not persist it until a score or status changes.
    if let Some((yaml, _)) = &score_refresh {
        sub.turnitin_data = Some(yaml.clone());
    }

    let grading_type = asg.grading_type.as_deref().unwrap_or("points");
    let points_deducted = sub.points_deducted.unwrap_or(0.0);
    let entered_score = sub.score.map(|sc| sc + points_deducted);
    // `Submission#entered_grade` (the grading box) and `ShowPresenter#entered_grade` (display)
    let submission_entered_grade = presenter_entered_grade(
        pool,
        cid,
        asg.id,
        sub.score,
        sub.points_deducted,
        sub.grade.as_deref(),
        grading_type,
        asg.points_possible,
        now,
    )
    .await?;
    let entered_grade = rqd_letter_grade.unwrap_or_else(|| submission_entered_grade.clone());

    // Presenter helpers
    let anonymize_owner = assessment_req.is_some() && asg_anon_peer_reviews;
    let currently_peer_reviewing =
        assessment_req.is_some_and(|ar| ar.workflow_state == "assigned");
    let viewing_as_grader = !currently_peer_reviewing && perms.can_manage_grades;

    let submission_data_url = if anonymize_owner {
        let anon_str = sub.anonymous_id.as_deref().unwrap_or("");
        format!("/courses/{cid}/assignments/{}/anonymous_submissions/{anon_str}", asg.id)
    } else {
        format!("/courses/{cid}/assignments/{}/submissions/{target_uid}", asg.id)
    };
    let (add_comment_method, add_comment_url) = if viewing_as_grader {
        ("POST", format!("/courses/{cid}/gradebook/update_submission"))
    } else {
        ("PUT", submission_data_url.clone())
    };
    let rand_num: u32 = {
        let b = random_bytes::<4>();
        u32::from_be_bytes([b[0], b[1], b[2], b[3]]) % 999_999
    };
    let preview_frame_url = format!("{submission_data_url}?preview=1&rand={rand_num}");
    let comment_attachment_template_url = format!(
        "{submission_data_url}?comment_id=%7B%7B+comment_id+%7D%7D&download=%7B%7B+id+%7D%7D"
    );

    // Author name (`submission_author_name_for(@assessment_request)`)
    let can_read_ar_user = match assessment_req {
        None => true,
        Some(_) => !asg_anon_peer_reviews || perms.can_view_all_grades || perms.can_manage_grades,
    };
    let submission_author_name = if can_read_ar_user {
        context_user_name_display(&target_user)
    } else {
        "Anonymous User".to_string()
    };

    // Visible rubric assessments (`Submission#visible_rubric_assessments_for(@current_user)`)
    let assoc_ars = if let Some(ref assoc) = rubric_assoc {
        sgdb::assessment_requests_for_rubric_assoc_and_user(pool, assoc.id, target_uid).await?
    } else {
        vec![]
    };
    let user_can_assess_for = if rubric_assoc.is_some() {
        perms.can_manage_grades
            || assoc_ars
                .iter()
                .any(|ar| ar.workflow_state == "assigned" && ar.assessor_id == viewer)
    } else {
        false
    };
    let user_did_assess_for = if rubric_assoc.is_some() {
        assoc_ars
            .iter()
            .any(|ar| ar.workflow_state == "completed" && ar.assessor_id == viewer)
    } else {
        false
    };

    let mut visible_ras: Vec<sgdb::SgRubricAssessment> = Vec::new();
    if let Some(ref assoc) = rubric_assoc {
        let mod_published = asg.moderated_grading && grades_published(&asg);
        if mod_published {
            if !posted && !perms.can_read_grade_sub {
                visible_ras = unposted_rubric_assessments(&raw_rubric_assessments, &sub, viewer);
            } else if let Some(sel) = raw_rubric_assessments.iter().find(|a| {
                a.assessment_type == "grading" && a.rubric_association_id == Some(assoc.id)
            }) {
                visible_ras.push(sel.clone());
            }
        } else if !posted && !perms.can_read_grade_sub {
            visible_ras = unposted_rubric_assessments(&raw_rubric_assessments, &sub, viewer);
        } else {
            for ra in &raw_rubric_assessments {
                if ra.rubric_association_id != Some(assoc.id) {
                    continue;
                }
                let can_read_ra = ra.assessor_id == viewer
                    || ra.user_id == Some(viewer)
                    || current_user_is_observer_of_owner
                    || perms.can_manage_rubrics
                    || perms.can_view_all_grades;
                if can_read_ra {
                    visible_ras.push(ra.clone());
                }
            }
        }
    }

    // Load full user rows for all rubric assessment assessors
    let assessor_ids: Vec<i64> = visible_ras.iter().map(|ra| ra.assessor_id).collect();
    let full_assessors: HashMap<i64, sgdb::FullUserRow> = sgdb::full_users_by_ids(pool, &assessor_ids)
        .await?
        .into_iter()
        .map(|u| (u.id, u))
        .collect();

    // Sort visible rubric assessments: grading first, then by assessor_name (case-insensitive)
    let hide_peer_assessor = asg_anon_peer_reviews && !perms.can_grade_sub;
    visible_ras.sort_by(|a, b| {
        let a_prio = if a.assessment_type == "grading" { 0 } else { 1 };
        let b_prio = if b.assessment_type == "grading" { 0 } else { 1 };
        let name_of = |ra: &sgdb::SgRubricAssessment| -> String {
            if hide_peer_assessor && ra.assessment_type == "peer_review" && ra.assessor_id != viewer
            {
                "Unknown User".to_string()
            } else {
                full_assessors
                    .get(&ra.assessor_id)
                    .and_then(|u| u.short_name.as_deref())
                    .unwrap_or("Unknown User")
                    .to_string()
            }
        };
        (a_prio, name_of(a).to_ascii_lowercase()).cmp(&(b_prio, name_of(b).to_ascii_lowercase()))
    });

    // Build `visible_rubric_assessments` template list and `rubricAssessments` ENV JSON
    let mut visible_ras_tpl: Vec<Tpl> = Vec::new();
    let mut rubric_assessments_env: Vec<Value> = Vec::new();
    let provisional_names_hidden = !asg.grader_names_visible_to_final_grader;
    let considered_anon = asg_anon_peer_reviews;

    for ra in &visible_ras {
        let hide_this_assessor =
            hide_peer_assessor && ra.assessment_type == "peer_review" && ra.assessor_id != viewer;
        let can_read_assessor = if ra.assessor_id == viewer {
            true
        } else if provisional_names_hidden {
            false
        } else if ra.assessment_type == "grading" {
            true
        } else if !considered_anon {
            true
        } else {
            perms.can_view_all_grades
        };
        let assessor_user = if hide_this_assessor {
            None
        } else {
            full_assessors.get(&ra.assessor_id)
        };
        let assessor_name = assessor_user
            .and_then(|u| u.short_name.as_deref())
            .unwrap_or("Unknown User");
        let label = if can_read_assessor {
            assessor_name
        } else {
            "Anonymous User"
        };
        visible_ras_tpl.push(context! {
            id => ra.id,
            label,
        });

        let can_create_ra = ra.assessor_id == viewer || perms.can_manage_rubrics;
        let can_read_ra = true; // already filtered
        let can_update_ra = ra.assessor_id == viewer
            || (perms.can_manage_rubrics
                && perms
                    .assessor_can_manage_rubrics
                    .get(&ra.assessor_id)
                    .copied()
                    .unwrap_or(false));
        let can_delete_ra = perms.can_manage_rubrics;

        let ra_json = build_rubric_assessment_env_json(
            ra,
            assessor_user,
            can_create_ra,
            can_read_ra,
            can_update_ra,
            can_delete_ra,
            can_read_assessor,
        );
        rubric_assessments_env.push(ra_json);
    }

    let show_new_rubric_assessment_option = perms.can_manage_grades
        && target_uid != viewer
        && !visible_ras.iter().any(|ra| ra.assessor_id == viewer);

    // Unread rubric comments preference
    let sub_global_id = global_id(pool, sub.id).await?;
    let unread_rubric_comments = if rubric_assoc.is_some() {
        sdb::user_preference_truthy(pool, viewer, "unread_rubric_comments", sub_global_id).await?
    } else {
        false
    };

    // Visible submission comments (`Submission#visible_submission_comments_for(@current_user)`)
    let mut visible_comments: Vec<&sgdb::SgCommentRow> = Vec::new();
    let sub_ars_by_id: HashMap<i64, &sgdb::ShowAssessmentRequestRow> =
        sub_ars.iter().map(|ar| (ar.id, ar)).collect();
    for c in &all_comments {
        if asg.moderated_grading
            && grades_published(&asg)
            && c.provisional_grade_id.is_some()
            && c.author_id == sub.grader_id
        {
            continue;
        }
        if can_view_comment_full(
            &asg,
            &sub,
            c,
            viewer,
            target_uid,
            current_user_is_observer_of_owner,
            user_can_read_grade,
            perms.can_update_asg,
            perms.permits_mod,
            &sub_ars_by_id,
        ) {
            visible_comments.push(c);
        }
    }

    // Load comment attachments
    let mut all_cmt_att_ids: Vec<i64> = Vec::new();
    for c in &visible_comments {
        all_cmt_att_ids.extend(parse_csv_ids(c.attachment_ids.as_deref()));
    }
    all_cmt_att_ids.sort_unstable();
    all_cmt_att_ids.dedup();
    let cmt_atts_by_id: HashMap<i64, sgdb::DownloadAttachmentRow> =
        sgdb::attachments_for_download_by_ids(pool, &all_cmt_att_ids)
            .await?
            .into_iter()
            .map(|a| (a.id, a))
            .collect();

    let comments_tpl: Vec<Tpl> = visible_comments
        .iter()
        .map(|c| {
            let can_read_author = can_read_comment_author(
                &asg,
                &sub,
                c,
                viewer,
                perms.asg_anonymize,
                perms.can_view_all_grades,
                &perms.author_can_view_all_grades,
            );
            let author_name = if can_read_author {
                c.author_name.as_deref().unwrap_or("")
            } else {
                "Anonymous User"
            };
            let created_at = c
                .created_at
                .map(|dt| format_datetime_event(dt, now))
                .unwrap_or_default();
            let atts: Vec<Tpl> = parse_csv_ids(c.attachment_ids.as_deref())
                .into_iter()
                .filter_map(|aid| cmt_atts_by_id.get(&aid))
                .map(|att| {
                    let mut qp: BTreeMap<&str, String> = BTreeMap::new();
                    qp.insert("comment_id", c.id.to_string());
                    qp.insert("download", att.id.to_string());
                    if file_assoc_access {
                        qp.insert("location", format!("submission_comment_{}", c.id));
                    }
                    let download_url = format!("{submission_data_url}?{}", encode_query(&qp));
                    let mc = mime_class(att.content_type.as_deref());
                    let display_name = att
                        .display_name
                        .as_deref()
                        .or(att.filename.as_deref())
                        .unwrap_or("");
                    context! {
                        download_url,
                        mime_class => mc,
                        display_name,
                    }
                })
                .collect();
            context! {
                id => c.id,
                draft => c.draft,
                comment => c.comment.as_deref().unwrap_or(""),
                media_comment_id => c.media_comment_id.as_deref().unwrap_or(""),
                author_name,
                author_name_stripped => strip_html_tags(author_name),
                created_at,
                attachments => atts,
            }
        })
        .collect();

    // Tardiness flags (`Submission::Tardiness`)
    let seconds_late = compute_seconds_late(&sub, now);
    let past_due = seconds_late > 0;
    let is_late = if is_excused || sub.custom_grade_status_id.is_some() {
        false
    } else if let Some(ref lps) = sub.late_policy_status {
        lps == "late"
    } else {
        sub.submitted_at.is_some() && past_due
    };
    let expects_submission = assignment_expects_submission(asg.submission_types.as_deref());
    let is_missing = if is_excused
        || sub.custom_grade_status_id.is_some()
        || (sub.grader_id.is_some() && sub.late_policy_status.is_none())
    {
        false
    } else if let Some(ref lps) = sub.late_policy_status {
        lps == "missing"
    } else {
        sub.submitted_at.is_none()
            && past_due
            && (sub.cached_quiz_lti.unwrap_or(false) || expects_submission)
    };
    let is_extended = if is_excused || sub.custom_grade_status_id.is_some() {
        false
    } else {
        sub.late_policy_status.as_deref() == Some("extended")
    };

    // Proxy submitter name
    let proxy_submitter_name = if let Some(pid) = sub.proxy_submitter_id {
        let pusers = sdb::find_preview_users_by_ids(pool, &[pid]).await?;
        pusers
            .into_iter()
            .next()
            .and_then(|u| u.short_name.or(u.name))
            .unwrap_or_default()
    } else {
        String::new()
    };

    // Attempts info
    let allowed_attempts = asg.allowed_attempts.unwrap_or(-1);
    let show_attempts_info = allowed_attempts > 0;
    let attempts_count = sub.attempt.unwrap_or(0);
    let allowed_attempts_total = allowed_attempts + sub.extra_attempts.unwrap_or(0);
    let attempts_left = if allowed_attempts < 0 {
        None
    } else {
        Some((allowed_attempts_total - attempts_count).max(0))
    };

    // Grade display values
    let points_possible_display = asg
        .points_possible
        .map(format_round_if_whole)
        .unwrap_or_default();
    let show_points_possible_suffix =
        !is_excused && grading_type == "points" && asg.points_possible.is_some() && !restrict_quant;

    let grading_box_value = match grading_type {
        "points" | "letter_grade" | "gpa_scale" => entered_score.map(format_i18n_n).unwrap_or_default(),
        "percent" => {
            let f = submission_entered_grade
                .as_deref()
                .and_then(|g| g.trim_end_matches('%').parse::<f64>().ok())
                .unwrap_or(0.0);
            format_i18n_percent(f)
        }
        _ => String::new(),
    };
    let pass_fail_complete = matches!(sub.grade.as_deref(), Some("pass" | "complete"));
    let pass_fail_incomplete = matches!(sub.grade.as_deref(), Some("fail" | "incomplete"));

    let show_late_penalty = points_deducted > 0.0 && !is_excused;
    let grade_breakdown_style = if show_late_penalty {
        ""
    } else {
        "display: none;"
    };
    let points_deducted_display = if points_deducted > 0.0 {
        format_i18n_n(-points_deducted)
    } else {
        String::new()
    };
    let final_grade_can_grade = sub
        .grade
        .as_deref()
        .map(|g| format_i18n_grade(g, grading_type))
        .unwrap_or_default();
    let final_grade_can_read = sub
        .published_grade
        .as_deref()
        .map(|g| format_i18n_grade(g, grading_type))
        .unwrap_or_default();
    let entered_grade_display = entered_grade
        .as_deref()
        .map(|g| format_i18n_grade(g, grading_type))
        .unwrap_or_default();

    // Asset report status container
    // `Submission#submission_type_for_asset_reports`
    let sub_type_for_asset_reports = sub.submission_type.as_deref().unwrap_or(
        if asg.submission_types.as_deref() == Some("discussion_topic") && asg.has_sub_assignments.unwrap_or(false) {
            "discussion_topic"
        } else {
            ""
        },
    );
    let show_asset_report_status =
        matches!(sub_type_for_asset_reports, "online_text_entry" | "discussion_topic");

    // Rubric HTML partials (reusing `speedgrader/page.rs`!)
    let assets_ref = assets::get().map_err(Fallback)?;
    let delete_circle_png = assets_ref
        .url_for("images/delete_circle.png")
        .ok_or(crate::api::Fallback::AFTER_WRITE)?;

    let (rubric_full_html, rubric_dialog_html) = if let Some(ref assoc) = rubric_assoc {
        let dialog = render_rubric_dialog()?;
        let full = if let Some(ref r) = rubric {
            let find_png = assets_ref
                .url_for("images/find.png")
                .ok_or(crate::api::Fallback::AFTER_WRITE)?;
            let rubric_comment_png = assets_ref
                .url_for("images/rubric_comment.png")
                .ok_or(crate::api::Fallback::AFTER_WRITE)?;
            let assessments_count =
                sgdb::rubric_assessment_count_for_association(pool, assoc.id).await?;
            let range_rating_enabled = shell.flag(Owner::Root, "rubric_criterion_range");
            let show_grading_checkbox = !matches!(
                asg.submission_types.as_deref(),
                Some("online_quiz") | Some("not_graded")
            );
            let assessing = perms.can_grade_sub || currently_peer_reviewing;
            let hide_points = assoc.hide_points.unwrap_or(false);
            render_rubric_full_for_show(
                cid,
                assoc,
                r,
                &shell.base_url,
                &find_png,
                &rubric_comment_png,
                assessing,
                perms.can_manage_rubrics,
                non_scoring_rubrics,
                range_rating_enabled,
                show_grading_checkbox,
                assessments_count,
                anonymize_owner,
                hide_points,
            )?
        } else {
            String::new()
        };
        (full, dialog)
    } else {
        (String::new(), String::new())
    };

    let show_rubric_button = rubric_assoc.is_some()
        && (user_can_read_grade
            || user_can_assess_for
            || user_did_assess_for
            || (rubric.is_some() && perms.can_read_rubric));

    // Build `js_env`
    let rubric_json_val = match rubric.as_ref() {
        Some(r) => build_rubric_full_json(r),
        None => Value::Null,
    };
    let rubric_assoc_val = match rubric_assoc.as_ref() {
        Some(assoc) => {
            let mut v = rubric_association_as_json(assoc);
            if let Some(m) = v.as_object_mut() {
                m.insert(
                    "hide_points".into(),
                    json!(assoc.hide_points.unwrap_or(false)),
                );
            }
            v
        }
        None => Value::Null,
    };

    let custom_grade_statuses: Vec<Value> =
        sgdb::active_custom_grade_statuses(pool, course.root_account_id)
            .await?
            .into_iter()
            .map(|s| {
                json!({
                    "id": s.id,
                    "color": s.color,
                    "name": s.name,
                    "workflow_state": s.workflow_state,
                    "root_account_id": s.root_account_id,
                    "created_by_id": s.created_by_id,
                    "deleted_by_id": s.deleted_by_id,
                    "created_at": opt_time(s.created_at),
                    "updated_at": opt_time(s.updated_at),
                    "applies_to_submissions": s.applies_to_submissions,
                    "applies_to_final_grade": s.applies_to_final_grade,
                    "allow_final_grade_value": s.allow_final_grade_value,
                    "icon": s.icon,
                })
            })
            .collect();

    let assessment_type_env = if !currently_peer_reviewing && perms.can_grade_sub {
        "grading"
    } else {
        "peer_review"
    };
    let mut ra_env = Map::new();
    ra_env.insert("assessment_type".into(), json!(assessment_type_env));
    ra_env.insert("assessor_id".into(), json!(viewer));
    if anonymize_owner {
        ra_env.insert("anonymous_id".into(), json!(sub.anonymous_id));
    } else {
        ra_env.insert("assessment_user_id".into(), json!(target_uid));
    }

    let mut sub_env = Map::new();
    sub_env.insert("assignment_id".into(), json!(asg.id));
    sub_env.insert(
        "points_possible".into(),
        asg.points_possible.map_or(Value::Null, json_f64),
    );
    if user_can_read_grade {
        sub_env.insert(
            "submission".into(),
            Value::Object({
                let mut m = submission_attributes_json(&sub, entered_grade.as_deref(), entered_score);
                if unsaved {
                    // `Submission.new`: no id, and no default workflow_state
                    m.insert("id".into(), Value::Null);
                    m.insert("workflow_state".into(), Value::Null);
                }
                m
            }),
        );
    } else {
        sub_env.insert("submission".into(), Value::Object(Map::new()));
    }
    if anonymize_owner {
        sub_env.insert("anonymous_id".into(), json!(sub.anonymous_id));
    } else {
        sub_env.insert("user_id".into(), json!(target_uid));
    }

    let mut page_env = Map::new();
    page_env.insert("nonScoringRubrics".into(), json!(non_scoring_rubrics));
    page_env.insert(
        "outcome_extra_credit_enabled".into(),
        json!(outcome_extra_credit),
    );
    page_env.insert("rubric".into(), rubric_json_val);
    page_env.insert("rubricAssociation".into(), rubric_assoc_val);
    page_env.insert("outcome_proficiency".into(), outcome_proficiency_val);
    page_env.insert(
        "media_comment_asset_string".into(),
        json!(format!("user_{viewer}")),
    );
    page_env.insert("EMOJIS_ENABLED".into(), json!(emojis_enabled));
    page_env.insert("EMOJI_DENY_LIST".into(), emoji_deny_list);
    page_env.insert("GRADING_TYPE".into(), json!(asg.grading_type));
    page_env.insert("RUBRIC_ASSESSMENT".into(), Value::Object(ra_env));
    page_env.insert("SUBMISSION".into(), Value::Object(sub_env));
    page_env.insert(
        "CURRENT_USER_CAN_GRADE_SUBMISSION".into(),
        json!(perms.can_grade_asg),
    );
    page_env.insert(
        "CUSTOM_GRADE_STATUSES".into(),
        Value::Array(custom_grade_statuses),
    );
    if checkpoints_parent {
        // `CHECKPOINT_SUBMISSIONS`: each checkpoint's `attributes` plus its submission's grade,
        // when `user_can_read_grade?`
        let mut cps = Map::new();
        for ((tag, cp_asg, cp_sub), cp_perm) in checkpoints.iter().zip(&perms.checkpoint_perms) {
            let Some((cp_post_manually, cp_can_grade, cp_read_grade)) = *cp_perm else {
                continue;
            };
            let cp_graded = cp_sub.excused.unwrap_or(false)
                || (cp_sub.score.is_some() && cp_sub.workflow_state == "graded");
            let cp_resubmitted = cp_sub.score.is_some()
                && cp_sub.workflow_state == "submitted"
                && cp_sub.grade_matches_current_submission == Some(false);
            let cp_hidden = if cp_post_manually {
                cp_sub.posted_at.is_none()
            } else {
                (cp_graded || cp_resubmitted) && cp_sub.posted_at.is_none()
            };
            let can_read = if cp_can_grade || perms.can_view_all_grades || perms.can_manage_grades {
                true
            } else if cp_hidden {
                false
            } else if viewer == target_uid {
                true
            } else {
                cp_read_grade
            };
            let mut entry = Map::new();
            if can_read {
                entry = assignment_attributes_json(pool, cp_asg.id).await?;
                let cp_grading_type = cp_asg.grading_type.as_deref().unwrap_or("points");
                let eg = if restrict_quant && cp_grading_type != "pass_fail" {
                    match cp_sub.score {
                        None => Some("-".to_string()),
                        Some(sc) => {
                            if let (Some(pp), Some(ga), Some(gc)) = (
                                cp_asg.points_possible.filter(|p| *p > 0.0),
                                canvas_db::submissions_grading::load_grading_assignment(pool, cp_asg.id).await?,
                                canvas_db::submissions_grading::load_grading_course(pool, cid).await?,
                            ) {
                                let gs = canvas_db::submissions_grading::resolve_grading_standard_or_default(
                                    pool, &ga, &gc, now,
                                )
                                .await?;
                                let g = canvas_db::submissions_grading::score_to_grade(
                                    sc,
                                    None,
                                    Some(pp),
                                    "letter_grade",
                                    &gs,
                                );
                                Some(replace_dash_with_minus(&g))
                            } else {
                                Some("-".to_string())
                            }
                        }
                    }
                } else {
                    presenter_entered_grade(
                        pool,
                        cid,
                        cp_asg.id,
                        cp_sub.score,
                        cp_sub.points_deducted,
                        cp_sub.grade.as_deref(),
                        cp_grading_type,
                        cp_asg.points_possible,
                        now,
                    )
                    .await?
                };
                let es = cp_sub.score.map(|sc| sc + cp_sub.points_deducted.unwrap_or(0.0));
                entry.insert("entered_grade".into(), json!(eg));
                entry.insert("entered_score".into(), es.map_or(Value::Null, json_f64));
                entry.insert("points_possible".into(), cp_asg.points_possible.map_or(Value::Null, json_f64));
                entry.insert("submission_id".into(), json!(cp_sub.id));
            }
            cps.insert((*tag).into(), Value::Object(entry));
        }
        page_env.insert("CHECKPOINT_SUBMISSIONS".into(), Value::Object(cps));
    }
    if show_rubric_button && unread_rubric_comments {
        page_env.insert(
            "mark_rubric_comments_read_url".into(),
            json!(format!(
                "{}/api/v1/courses/{cid}/assignments/{}/submissions/{target_uid}/rubric_assessments/read",
                shell.base_url, asg.id
            )),
        );
    }
    page_env.insert(
        "rubricAssessments".into(),
        Value::Array(rubric_assessments_env),
    );

    // Render template
    let assignment_title = asg.title.as_deref().unwrap_or("");
    let submitted_at_display = sub
        .submitted_at
        .map(|dt| format_datetime_event(dt, now))
        .unwrap_or_default();
    let ar_completed = assessment_req.is_some_and(|ar| ar.workflow_state == "completed");
    let ar_has_active_rubric = rubric_assoc.is_some()
        && assessment_req.is_some_and(|ar| ar.rubric_association_id.is_some());
    let ar_hide_incomplete = ar_completed || ar_has_active_rubric;
    let hide_rubric_assessments_list = assessment_req.is_some() || visible_ras_tpl.is_empty();

    let content = templates()
        .get_template("show.html")
        .and_then(|t| {
            t.render(context! {
                course_id => cid,
                assignment_id => asg.id,
                submission_id => sub.id,
                submission_user_id => target_uid,
                omit_from_final_grade => asg.omit_from_final_grade,
                has_assessment_request => assessment_req.is_some(),
                user_can_read_grade,
                can_grade_assignment => perms.can_grade_asg,
                can_grade_submission => perms.can_grade_sub,
                checkpoints_parent => checkpoints_parent,
                grading_type,
                grading_box_value,
                pass_fail_complete,
                pass_fail_incomplete,
                show_points_possible_suffix,
                points_possible_display,
                grade_breakdown_style,
                points_deducted_display,
                final_grade_can_grade,
                final_grade_can_read,
                is_excused,
                entered_grade_display,
                hide_grade_from_student,
                plagiarism_html,
                show_rubric_button,
                unread_rubric_comments,
                assignment_title,
                is_late,
                is_missing,
                is_extended,
                has_submitted_at => sub.submitted_at.is_some(),
                submission_author_name => submission_author_name.as_str(),
                submitted_at_display,
                proxy_submitter_name,
                custom_grade_status_id => sub.custom_grade_status_id,
                show_attempts_info,
                attempts_count,
                allowed_attempts_total,
                show_speedgrader_link => perms.can_manage_grades || perms.can_view_all_grades,
                show_submit_button => expects_submission && perms.can_submit_asg && viewer == target_uid,
                submit_button_disabled => attempts_left == Some(0),
                has_submission => sub.submission_type.is_some(),
                show_asset_report_status,
                asset_report_attempt => sub.attempt.map(|a| a.to_string()).unwrap_or_default(),
                asset_report_submission_type => sub_type_for_asset_reports,
                ar_completed,
                ar_hide_incomplete,
                has_active_rubric_association => rubric_assoc.is_some(),
                hide_rubric_assessments_list,
                visible_rubric_assessments => visible_ras_tpl,
                show_new_rubric_assessment_option,
                has_rubric => rubric.is_some(),
                rubric_full_html => Tpl::from_safe_string(rubric_full_html),
                rubric_dialog_html => Tpl::from_safe_string(rubric_dialog_html),
                user_can_assess_for,
                rubric_association_id => rubric_assoc.as_ref().map(|a| a.id).unwrap_or(0),
                add_comment_method,
                add_comment_url,
                submission_data_url,
                preview_frame_url,
                comments_count => comments_tpl.len(),
                comments => comments_tpl,
                delete_circle_png,
                is_peer_reviewer,
                comment_attachment_template_url,
                show_add_comment_form => !perms.account_make_submission_comments,
                can_comment => perms.can_comment_sub,
                kaltura_enabled,
                show_group_comment_options => asg.group_category_id.is_some() && perms.can_make_group_comment,
                grade_as_group => grade_as_group(&asg),
            })
        })
        .map_err(|e| Fallback::template_error("submissions#show", &e))?;

    // Breadcrumbs: Assignments -> Assignment Title -> user_crumb_name
    // Note: in Rails `SubmissionsController#show`, `@user` is nil so `user_crumb_name`
    // is `submission_author_name` when `@assessment_request` is present, else `""`.
    let user_crumb = if assessment_req.is_some() {
        submission_author_name.clone()
    } else {
        String::new()
    };
    let page_title = format!("{assignment_title}: {submission_author_name}");

    let page = course_shell.page_k5_mode(
        &shell,
        Page {
            title: Some(page_title),
            js_bundles: vec!["submissions"],
            css_bundles: vec!["submission"],
            env: page_env,
            crumbs: vec![
                Crumb::link("Assignments", format!("/courses/{cid}/assignments")),
                Crumb::link(
                    assignment_title.to_string(),
                    format!("/courses/{cid}/assignments/{}", asg.id),
                ),
                Crumb::text(user_crumb),
            ],
            active_tab: Some("assignments".into()),
            context_in_env: true,
            content,
            right_side: None,
            mobile_embed,
            ..Default::default()
        },
    );

    let response = page::render(&req, &shell, page).await?;
    if let Some((yaml, true)) = score_refresh {
        crate::routes::submissions::show_vericite::save_refresh(pool, sub.id, asg.id, cid, &yaml, now).await?;
    }
    Ok(response)
}

// ============================================================================
// Helpers
// ============================================================================

fn parse_csv_ids(raw: Option<&str>) -> Vec<i64> {
    raw.unwrap_or("")
        .split(',')
        .filter_map(|s| s.trim().parse::<i64>().ok())
        .collect()
}

fn yaml_bool_key(y: &Yaml, key: &str) -> bool {
    let entries = match y {
        Yaml::Hash(e) | Yaml::HashWithIndifferentAccess(e) => e,
        _ => return false,
    };
    entries.iter().any(|(k, v)| {
        matches!(k, Yaml::Symbol(s) | Yaml::Str(s) if s == key) && matches!(v, Yaml::Bool(true))
    })
}

fn yaml_key_json(y: &Yaml, key: &str) -> Option<Value> {
    let entries = match y {
        Yaml::Hash(e) | Yaml::HashWithIndifferentAccess(e) => e,
        _ => return None,
    };
    entries.iter().find_map(|(k, v)| match k {
        Yaml::Symbol(s) | Yaml::Str(s) if s == key => Some(yaml_to_json(v)),
        _ => None,
    })
}

fn format_round_if_whole(v: f64) -> String {
    if (v - v.round()).abs() < 1e-9 {
        format!("{}", v.round() as i64)
    } else {
        format!("{v}")
    }
}

fn format_i18n_percent(v: f64) -> String {
    let s = format!("{:.5}", v);
    let trimmed = s.trim_end_matches('0').trim_end_matches('.');
    format!("{trimmed}%")
}

fn format_i18n_n(v: f64) -> String {
    if (v - v.round()).abs() < 1e-9 {
        format!("{:.1}", v)
    } else {
        let s = format!("{:.2}", v);
        if s.ends_with('0') {
            s[..s.len() - 1].to_string()
        } else {
            s
        }
    }
}

fn replace_dash_with_minus(s: &str) -> String {
    s.replace('-', "\u{2212}")
}

fn format_i18n_grade(grade: &str, grading_type: &str) -> String {
    if grading_type == "pass_fail" {
        match grade {
            "complete" => return "Complete".to_string(),
            "incomplete" => return "Incomplete".to_string(),
            _ => {}
        }
    }
    let stripped = grade.strip_suffix('%').unwrap_or(grade);
    if let Ok(num) = stripped.parse::<f64>() {
        if grading_type == "points" || grading_type == "percent" {
            let rounded = if (num - num.round()).abs() < 1e-9 {
                format!("{}", num.round() as i64)
            } else {
                format_i18n_n(num)
            };
            return if grading_type == "percent" {
                format!("{rounded}%")
            } else {
                rounded
            };
        }
    }
    if grading_type == "letter_grade" {
        return replace_dash_with_minus(grade);
    }
    grade.to_string()
}

fn assignment_expects_submission(submission_types: Option<&str>) -> bool {
    let raw = submission_types.unwrap_or("");
    raw.split(',').any(|t| {
        matches!(
            t.trim(),
            "online_text_entry"
                | "online_url"
                | "online_upload"
                | "media_recording"
                | "basic_lti_launch"
                | "student_annotation"
                | "external_tool"
                | "online_quiz"
                | "discussion_topic"
        )
    })
}

fn compute_seconds_late(sub: &sgdb::SgSubmission, now: NaiveDateTime) -> i64 {
    if sub.late_policy_status.as_deref() == Some("late") {
        return sub.seconds_late_override.unwrap_or(0);
    }
    let Some(due) = sub.cached_due_date else {
        return 0;
    };
    let mut t = sub.submitted_at.unwrap_or(now);
    if sub.submission_type.as_deref() == Some("online_quiz") || sub.cached_quiz_lti.unwrap_or(false)
    {
        t -= chrono::Duration::seconds(60);
    }
    if t <= due {
        0
    } else {
        (t - due).num_seconds()
    }
}

fn strip_html_tags(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut in_tag = false;
    for ch in s.chars() {
        match ch {
            '<' => in_tag = true,
            '>' => in_tag = false,
            _ if !in_tag => out.push(ch),
            _ => {}
        }
    }
    out
}

fn unposted_rubric_assessments(
    raw: &[sgdb::SgRubricAssessment],
    sub: &sgdb::SgSubmission,
    viewer: i64,
) -> Vec<sgdb::SgRubricAssessment> {
    if sub.posted_comments_at.is_some() {
        raw.iter()
            .map(|a| {
                let mut cloned = a.clone();
                cloned.score = None;
                // Strip `:points` from each rating in YAML data
                if let Some(ref d) = cloned.data {
                    if let Ok(Yaml::Array(items)) = yaml::decode(d) {
                        let stripped: Vec<Yaml> = items
                            .into_iter()
                            .map(|item| match item {
                                Yaml::Hash(entries) => Yaml::Hash(
                                    entries
                                        .into_iter()
                                        .filter(|(k, _)| {
                                            !matches!(k, Yaml::Symbol(s) | Yaml::Str(s) if s == "points")
                                        })
                                        .collect(),
                                ),
                                Yaml::HashWithIndifferentAccess(entries) => {
                                    Yaml::HashWithIndifferentAccess(
                                        entries
                                            .into_iter()
                                            .filter(|(k, _)| {
                                                !matches!(k, Yaml::Symbol(s) | Yaml::Str(s) if s == "points")
                                            })
                                            .collect(),
                                    )
                                }
                                other => other,
                            })
                            .collect();
                        cloned.data = Some(yaml::encode(&Yaml::Array(stripped)));
                    }
                }
                cloned
            })
            .collect()
    } else {
        raw.iter()
            .filter(|a| a.assessor_id == viewer)
            .cloned()
            .collect()
    }
}

#[allow(clippy::too_many_arguments)]
fn can_view_comment_full(
    asg: &sgdb::SgAssignment,
    sub: &sgdb::SgSubmission,
    c: &sgdb::SgCommentRow,
    viewer: i64,
    target_uid: i64,
    viewer_is_observer: bool,
    user_can_read_grade: bool,
    can_update_asg: bool,
    permits_mod: bool,
    sub_ars_by_id: &HashMap<i64, &sgdb::ShowAssessmentRequestRow>,
) -> bool {
    if c.author_id == Some(viewer) {
        return true;
    }
    if asg.moderated_grading {
        if permits_mod {
            return true;
        }
    } else if can_update_asg {
        return true;
    }
    if let Some(arid) = c.assessment_request_id {
        if let Some(ar) = sub_ars_by_id.get(&arid) {
            if ar.user_id == viewer {
                return true;
            }
        }
    }
    if target_uid == viewer
        && sub.workflow_state == "pending_review"
        && sub.submitted_at.is_some()
        && asg.submission_types.as_deref() == Some("external_tool")
    {
        return true;
    }
    if target_uid == viewer || viewer_is_observer {
        if sub.posted_comments_at.is_some() {
            return true;
        }
        if c.draft || c.hidden || sub.posted_at.is_none() {
            return false;
        }
        let is_provisional = c.provisional_grade_id.is_some();
        return !is_provisional
            || (grades_published(asg) && c.author_id == asg.final_grader_id);
    }
    if !asg.moderated_grading {
        return user_can_read_grade;
    }
    if asg.grader_comments_visible_to_graders {
        return true;
    }
    if grades_published(asg) {
        c.author_id == Some(sub.user_id)
            || c.author_id == asg.final_grader_id
            || c.author_id == sub.grader_id
    } else {
        c.author_id == Some(sub.user_id)
    }
}

fn can_read_comment_author(
    asg: &sgdb::SgAssignment,
    sub: &sgdb::SgSubmission,
    c: &sgdb::SgCommentRow,
    viewer: i64,
    asg_anonymize: bool,
    viewer_can_view_all_grades: bool,
    author_can_view_all_grades: &HashMap<i64, bool>,
) -> bool {
    let aid = c.author_id;
    if aid != Some(viewer) && aid == Some(sub.user_id) && asg_anonymize {
        return false;
    }
    if aid == Some(viewer) {
        return true;
    }
    if !c.anonymous.unwrap_or(false) && !asg.anonymous_peer_reviews.unwrap_or(false) {
        return true;
    }
    if viewer_can_view_all_grades {
        return true;
    }
    aid.and_then(|id| author_can_view_all_grades.get(&id).copied())
        .unwrap_or(false)
}

/// `Submission::ShowPresenter#entered_grade`
#[allow(clippy::too_many_arguments)]
async fn presenter_entered_grade(
    pool: &canvas_db::PgPool,
    cid: i64,
    asg_id: i64,
    score: Option<f64>,
    points_deducted: Option<f64>,
    grade: Option<&str>,
    grading_type: &str,
    points_possible: Option<f64>,
    now: NaiveDateTime,
) -> Result<Option<String>, Fallback> {
    let points_deducted = points_deducted.unwrap_or(0.0);
    Ok(match score {
        None => Some("-".to_string()),
        Some(sc) => {
            if points_deducted.abs() < 1e-9 {
                let g = grade.map(str::to_string);
                if grading_type == "letter_grade" {
                    g.map(|s| replace_dash_with_minus(&s))
                } else {
                    g
                }
            } else {
                let es = sc + points_deducted;
                match grading_type {
                    "points" => Some(format_round_if_whole(es)),
                    "percent" => {
                        if let Some(pp) = points_possible.filter(|&p| p > 0.0) {
                            Some(format!("{}%", format_round_if_whole((es / pp) * 100.0)))
                        } else {
                            Some("0%".to_string())
                        }
                    }
                    "pass_fail" => Some(if es > 0.0 { "complete" } else { "incomplete" }.to_string()),
                    "not_graded" => None,
                    _ => {
                        if let (Some(ga), Some(gc)) = (
                            canvas_db::submissions_grading::load_grading_assignment(pool, asg_id).await?,
                            canvas_db::submissions_grading::load_grading_course(pool, cid).await?,
                        ) {
                            let gs =
                                canvas_db::submissions_grading::resolve_grading_standard_or_default(
                                    pool, &ga, &gc, now,
                                )
                                .await?;
                            let g = canvas_db::submissions_grading::score_to_grade(
                                es,
                                None,
                                points_possible,
                                grading_type,
                                &gs,
                            );
                            Some(if grading_type == "letter_grade" {
                                replace_dash_with_minus(&g)
                            } else {
                                g
                            })
                        } else {
                            Some(format_round_if_whole(es))
                        }
                    }
                }
            }
        }
    })
}

/// `Assignment#attributes` as `to_json` writes it: table columns in order, times at second
/// precision in UTC, the YAML-serialized columns decoded, then the model's virtual attributes.
pub(crate) async fn assignment_attributes_json(pool: &canvas_db::PgPool, id: i64) -> Result<Map<String, Value>, Fallback> {
    let (row, types) = sdb::assignment_row_json(pool, id).await?.ok_or(Fallback::NOT_FOUND)?;
    let Value::Object(row) = serde_json::from_str::<Value>(&row).unwrap_or(Value::Object(Map::new())) else {
        return Ok(Map::new());
    };
    let mut out = Map::new();
    for (col, ty) in types {
        let v = row.get(&col).cloned().unwrap_or(Value::Null);
        let v = match (col.as_str(), ty.as_str(), v) {
            (_, "timestamp without time zone", Value::String(t)) => {
                if let Some(prefix) = t.get(..19) {
                    Value::String(format!("{prefix}Z"))
                } else {
                    Value::String(t)
                }
            }
            (_, "double precision", Value::Number(n)) => n.as_f64().map_or(Value::Null, json_f64),
            ("allowed_extensions", _, v) | ("turnitin_settings", _, v) | ("integration_data", _, v) => {
                let empty = if col == "allowed_extensions" { json!([]) } else { json!({}) };
                match v {
                    Value::Null => empty,
                    Value::String(raw) if raw.trim().is_empty() => empty,
                    Value::String(raw) => yaml::decode(&raw).map(|y| yaml_to_json(&y)).unwrap_or(empty),
                    other => other,
                }
            }
            (_, "numeric", Value::Number(n)) => n.as_f64().map_or(Value::Null, json_f64),
            (_, _, v) => v,
        };
        out.insert(col, v);
    }
    // `attribute :lti_resource_link_custom_params` and the other virtual attributes
    for virt in [
        "lti_resource_link_custom_params",
        "lti_resource_link_lookup_uuid",
        "lti_resource_link_url",
        "lti_resource_link_title",
        "line_item_resource_id",
        "line_item_tag",
    ] {
        out.insert(virt.into(), Value::Null);
    }
    Ok(out)
}

/// `Submission.new(assignment:, user:)` with the column defaults Rails gives it.
fn unsaved_submission(assignment_id: i64, user_id: i64, course_id: i64) -> sgdb::SgSubmission {
    sgdb::SgSubmission {
        id: 0,
        assignment_id,
        user_id,
        course_id: Some(course_id),
        body: None,
        url: None,
        attachment_id: None,
        attachment_ids: None,
        grade: None,
        score: None,
        submitted_at: None,
        submission_type: None,
        workflow_state: String::new(),
        created_at: None,
        updated_at: None,
        group_id: None,
        processed: None,
        grade_matches_current_submission: None,
        published_score: None,
        published_grade: None,
        graded_at: None,
        student_entered_score: None,
        grader_id: None,
        media_comment_id: None,
        media_comment_type: None,
        quiz_submission_id: None,
        submission_comments_count: None,
        attempt: None,
        media_object_id: None,
        turnitin_data: None,
        cached_due_date: None,
        excused: None,
        graded_anonymously: None,
        late_policy_status: None,
        points_deducted: None,
        grading_period_id: None,
        seconds_late_override: None,
        anonymous_id: None,
        posted_at: None,
        posted_comments_at: None,
        cached_quiz_lti: Some(false),
        cached_tardiness: None,
        redo_request: Some(false),
        resource_link_lookup_uuid: None,
        proxy_submitter_id: None,
        custom_grade_status_id: None,
        sticker: None,
        body_word_count: None,
        extra_attempts: None,
        lti_user_id: None,
        last_comment_at: None,
        root_account_id: None,
        lti_id: None,
        real_submitter_id: None,
    }
}

fn submission_attributes_json(
    sub: &sgdb::SgSubmission,
    entered_grade: Option<&str>,
    entered_score: Option<f64>,
) -> Map<String, Value> {
    let turnitin = sub
        .turnitin_data
        .as_deref()
        .filter(|s| !s.trim().is_empty())
        .and_then(|s| yaml::decode(s).ok())
        .map(|y| yaml_to_json(&y))
        .unwrap_or_else(|| json!({}));

    let mut m = Map::new();
    m.insert("id".into(), json!(sub.id));
    m.insert("body".into(), json!(sub.body));
    m.insert("url".into(), json!(sub.url));
    m.insert("attachment_id".into(), json!(sub.attachment_id));
    m.insert("grade".into(), json!(sub.grade));
    m.insert("score".into(), sub.score.map_or(Value::Null, json_f64));
    m.insert("submitted_at".into(), opt_time(sub.submitted_at));
    m.insert("assignment_id".into(), json!(sub.assignment_id));
    m.insert("user_id".into(), json!(sub.user_id));
    m.insert("submission_type".into(), json!(sub.submission_type));
    m.insert("workflow_state".into(), json!(sub.workflow_state));
    m.insert("created_at".into(), opt_time(sub.created_at));
    m.insert("updated_at".into(), opt_time(sub.updated_at));
    m.insert("group_id".into(), json!(sub.group_id));
    m.insert("attachment_ids".into(), json!(sub.attachment_ids));
    m.insert("processed".into(), json!(sub.processed));
    m.insert(
        "grade_matches_current_submission".into(),
        json!(sub.grade_matches_current_submission),
    );
    m.insert(
        "published_score".into(),
        sub.published_score.map_or(Value::Null, json_f64),
    );
    m.insert("published_grade".into(), json!(sub.published_grade));
    m.insert("graded_at".into(), opt_time(sub.graded_at));
    m.insert(
        "student_entered_score".into(),
        sub.student_entered_score.map_or(Value::Null, json_f64),
    );
    m.insert("grader_id".into(), json!(sub.grader_id));
    m.insert("media_comment_id".into(), json!(sub.media_comment_id));
    m.insert("media_comment_type".into(), json!(sub.media_comment_type));
    m.insert("quiz_submission_id".into(), json!(sub.quiz_submission_id));
    m.insert(
        "submission_comments_count".into(),
        json!(sub.submission_comments_count),
    );
    m.insert("attempt".into(), json!(sub.attempt));
    m.insert("media_object_id".into(), json!(sub.media_object_id));
    m.insert("turnitin_data".into(), turnitin);
    m.insert("cached_due_date".into(), opt_time(sub.cached_due_date));
    m.insert("excused".into(), json!(sub.excused));
    m.insert("graded_anonymously".into(), json!(sub.graded_anonymously));
    m.insert("late_policy_status".into(), json!(sub.late_policy_status));
    m.insert(
        "points_deducted".into(),
        sub.points_deducted.map_or(Value::Null, json_f64),
    );
    m.insert("grading_period_id".into(), json!(sub.grading_period_id));
    m.insert(
        "seconds_late_override".into(),
        json!(sub.seconds_late_override),
    );
    m.insert("lti_user_id".into(), json!(sub.lti_user_id));
    m.insert("anonymous_id".into(), json!(sub.anonymous_id));
    m.insert("last_comment_at".into(), opt_time(sub.last_comment_at));
    m.insert("extra_attempts".into(), json!(sub.extra_attempts));
    m.insert("posted_at".into(), opt_time(sub.posted_at));
    m.insert(
        "cached_quiz_lti".into(),
        json!(sub.cached_quiz_lti.unwrap_or(false)),
    );
    m.insert("cached_tardiness".into(), json!(sub.cached_tardiness));
    m.insert("course_id".into(), json!(sub.course_id));
    m.insert("root_account_id".into(), json!(sub.root_account_id));
    m.insert(
        "redo_request".into(),
        json!(sub.redo_request.unwrap_or(false)),
    );
    m.insert(
        "resource_link_lookup_uuid".into(),
        json!(sub.resource_link_lookup_uuid),
    );
    m.insert("proxy_submitter_id".into(), json!(sub.proxy_submitter_id));
    m.insert(
        "custom_grade_status_id".into(),
        json!(sub.custom_grade_status_id),
    );
    m.insert("sticker".into(), json!(sub.sticker));
    m.insert("body_word_count".into(), json!(sub.body_word_count));
    m.insert("lti_id".into(), json!(sub.lti_id));
    m.insert("real_submitter_id".into(), json!(sub.real_submitter_id));
    m.insert(
        "posted_comments_at".into(),
        opt_time(sub.posted_comments_at),
    );
    m.insert("entered_grade".into(), json!(entered_grade));
    m.insert(
        "entered_score".into(),
        entered_score.map_or(Value::Null, json_f64),
    );
    m
}

pub(in crate::routes) fn full_user_json(u: &sgdb::FullUserRow) -> Value {
    let preferences = u
        .preferences
        .as_deref()
        .filter(|s| !s.trim().is_empty())
        .and_then(|s| yaml::decode(s).ok())
        .map(|y| yaml_to_json(&y))
        .unwrap_or_else(|| json!({}));
    let stuck_sis = match u.stuck_sis_fields.as_deref().map(str::trim) {
        Some(s) if !s.is_empty() => Value::Array(
            s.split(',')
                .map(|part| Value::String(part.trim().to_string()))
                .collect(),
        ),
        _ => json!([]),
    };
    let features_used = u
        .features_used
        .as_deref()
        .filter(|s| !s.trim().is_empty())
        .and_then(|s| yaml::decode(s).ok())
        .map(|y| yaml_to_json(&y))
        .unwrap_or(Value::Null);
    let mut m = Map::new();
    m.insert("id".into(), json!(u.id));
    m.insert("name".into(), json!(u.name));
    m.insert("sortable_name".into(), json!(u.sortable_name));
    m.insert("workflow_state".into(), json!(u.workflow_state));
    m.insert("time_zone".into(), json!(u.time_zone));
    m.insert("uuid".into(), json!(u.uuid));
    m.insert("created_at".into(), opt_time(Some(u.created_at)));
    m.insert("updated_at".into(), opt_time(Some(u.updated_at)));
    m.insert("avatar_image_url".into(), json!(u.avatar_image_url));
    m.insert("avatar_image_source".into(), json!(u.avatar_image_source));
    m.insert("avatar_image_updated_at".into(), opt_time(u.avatar_image_updated_at));
    m.insert("phone".into(), json!(u.phone));
    m.insert("school_name".into(), json!(u.school_name));
    m.insert("school_position".into(), json!(u.school_position));
    m.insert("short_name".into(), json!(u.short_name));
    m.insert("deleted_at".into(), opt_time(u.deleted_at));
    m.insert("show_user_services".into(), json!(u.show_user_services));
    m.insert("reminder_time_for_due_dates".into(), json!(u.reminder_time_for_due_dates));
    m.insert("reminder_time_for_grading".into(), json!(u.reminder_time_for_grading));
    m.insert("storage_quota".into(), json!(u.storage_quota));
    m.insert("visible_inbox_types".into(), json!(u.visible_inbox_types));
    m.insert("subscribe_to_emails".into(), json!(u.subscribe_to_emails));
    m.insert("features_used".into(), features_used);
    m.insert("preferences".into(), preferences);
    m.insert("avatar_state".into(), json!(u.avatar_state.as_deref().unwrap_or("none")));
    m.insert("locale".into(), json!(u.locale));
    m.insert("browser_locale".into(), json!(u.browser_locale));
    m.insert("unread_conversations_count".into(), json!(u.unread_conversations_count));
    m.insert("stuck_sis_fields".into(), stuck_sis);
    m.insert("public".into(), json!(u.public));
    m.insert("otp_secret_key_enc".into(), json!(u.otp_secret_key_enc));
    m.insert("otp_secret_key_salt".into(), json!(u.otp_secret_key_salt));
    m.insert("otp_communication_channel_id".into(), json!(u.otp_communication_channel_id));
    m.insert("initial_enrollment_type".into(), json!(u.initial_enrollment_type));
    m.insert("crocodoc_id".into(), json!(u.crocodoc_id));
    m.insert("last_logged_out".into(), opt_time(u.last_logged_out));
    m.insert("lti_context_id".into(), json!(u.lti_context_id));
    m.insert("turnitin_id".into(), json!(u.turnitin_id));
    m.insert("lti_id".into(), json!(u.lti_id));
    m.insert("pronouns".into(), json!(u.pronouns));
    m.insert("root_account_ids".into(), json!(u.root_account_ids));
    m.insert("merged_into_user_id".into(), json!(u.merged_into_user_id));
    m.insert("instructure_identity_id".into(), json!(u.instructure_identity_id));
    json!({ "user": Value::Object(m) })
}

fn build_rubric_assessment_env_json(
    ra: &sgdb::SgRubricAssessment,
    assessor: Option<&sgdb::FullUserRow>,
    can_create: bool,
    can_read: bool,
    can_update: bool,
    can_delete: bool,
    can_read_assessor: bool,
) -> Value {
    let data_json = ra
        .data
        .as_deref()
        .and_then(|s| yaml::decode(s).ok())
        .map(|y| yaml_to_json(&y))
        .unwrap_or(Value::Null);
    let score = ra.score.map(|s| (s * 10000.0).round() / 10000.0);

    let mut obj = Map::new();
    obj.insert("id".into(), json!(ra.id));
    obj.insert("user_id".into(), json!(ra.user_id));
    obj.insert("rubric_id".into(), json!(ra.rubric_id));
    obj.insert(
        "rubric_association_id".into(),
        json!(ra.rubric_association_id),
    );
    obj.insert("score".into(), score.map_or(Value::Null, json_f64));
    obj.insert("data".into(), data_json);
    obj.insert("created_at".into(), opt_time(ra.created_at));
    obj.insert("updated_at".into(), opt_time(ra.updated_at));
    obj.insert("artifact_id".into(), json!(ra.artifact_id));
    obj.insert("artifact_type".into(), json!(ra.artifact_type));
    obj.insert("assessment_type".into(), json!(ra.assessment_type));
    obj.insert("assessor_id".into(), json!(ra.assessor_id));
    obj.insert("artifact_attempt".into(), json!(ra.artifact_attempt));
    obj.insert("hide_points".into(), json!(ra.hide_points));
    obj.insert("root_account_id".into(), json!(ra.root_account_id));
    obj.insert("rubric_assessment_imports_id".into(), Value::Null);
    obj.insert(
        "assessor".into(),
        assessor.map_or(Value::Null, full_user_json),
    );
    obj.insert(
        "permissions".into(),
        json!({
            "create": can_create,
            "read": can_read,
            "update": can_update,
            "delete": can_delete,
            "read_assessor": can_read_assessor,
        }),
    );
    json!({ "rubric_assessment": Value::Object(obj) })
}
