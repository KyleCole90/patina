//! `GET /courses/:course_id/assignments/:assignment_id/submissions/:id?preview=...`
//! (`Submissions::PreviewsController#show`)
//! and `GET /courses/:course_id/assignments/:assignment_id/anonymous_submissions/:anonymous_id?preview=...`
//! (`Submissions::AnonymousPreviewsController#show`).

pub use canvas_web_core::routes::submissions::previews::*;
#[path = "show.rs"]
mod show;

use std::collections::{BTreeMap, HashMap};
use std::sync::OnceLock;

use axum::extract::{Path, Request, State};
use axum::response::Response;
use canvas_core::csrf;
use canvas_core::yaml::{self, Value as Yaml};
use canvas_db::submissions_rows as sdb;
use canvas_flags::{Env, Target};
use canvas_policy::coursework_facts::{self, Submission as PolicySubmission};
use canvas_policy::enrollment_facts::load_groups;
use canvas_policy::facts::Settings;
use canvas_policy::ids::{AccountId, CourseId, UserId};
use canvas_policy::Policy;
use canvas_serializers::assignment::{AssignmentNeed, AssignmentRows, AssignmentView};
use canvas_serializers::attachment::mime_class;
use canvas_serializers::submissions_ext::assignment_anonymize_students;
use chrono::{Datelike, NaiveDateTime, Timelike};
use minijinja::{Environment, Value as Tpl, context};
use serde_json::{Map, Value, json};

use super::super::auth::crypto::random_bytes;
use super::super::speedgrader::common::yaml_to_json;
use super::{parse_local_id, strip_json_suffix, sub_jwt_key};
use crate::AppState;
use crate::api::Fallback;
use crate::page::{self, CourseShell, Owner, Page, Req, Shell, assets};
use crate::policy_flags::PolicyFlags;

fn templates() -> &'static Environment<'static> {
    static ENV: OnceLock<Environment<'static>> = OnceLock::new();
    ENV.get_or_init(|| {
        let mut e = Environment::new();
        // Match Rails ERB::Util.html_escape: escape & < > " ' (as &#39;), never `/`
        e.set_formatter(|out, state, value| {
            if matches!(state.auto_escape(), minijinja::AutoEscape::Html) && !value.is_safe() {
                out.write_str(&escape_html(&value.to_string()))?;
            } else {
                minijinja::escape_formatter(out, state, value)?;
            }
            Ok(())
        });
        e.add_template(
            "show_preview.html",
            include_str!("../../../../web/templates/submissions/show_preview.html"),
        )
        .expect("show_preview template");
        e
    })
}

fn escape_html(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            _ => out.push(ch),
        }
    }
    out
}

/// Rails routes these GETs to:
/// - `submissions/previews#show` when `?preview` is present (HTML)
/// - `submissions/downloads#show` when `?download` is present
/// - `submissions#show` / `anonymous_submissions#show` otherwise.
fn has_query_key(req: &Request, key: &str) -> bool {
    form_urlencoded::parse(req.uri().query().unwrap_or("").as_bytes()).any(|(k, _)| k == key)
}

pub(super) async fn preview_show(
    State(app): State<AppState>,
    Path((course_id, assignment_id, user_id)): Path<(String, String, String)>,
    req: Request,
) -> Response {
    if has_query_key(&req, "preview") {
        let headers = req.headers().clone();
        page::serve(app, req, move |r| {
            preview_show_action(r, course_id, assignment_id, Some(user_id), None, headers)
        })
        .await
    } else if has_query_key(&req, "download") {
        show::download_show(app, course_id, assignment_id, Some(user_id), None, req).await
    } else {
        show::submission_show(app, course_id, assignment_id, Some(user_id), None, req).await
    }
}

pub(super) async fn anonymous_preview_show(
    State(app): State<AppState>,
    Path((course_id, assignment_id, anonymous_id)): Path<(String, String, String)>,
    req: Request,
) -> Response {
    if has_query_key(&req, "preview") {
        let headers = req.headers().clone();
        page::serve(app, req, move |r| {
            preview_show_action(r, course_id, assignment_id, None, Some(anonymous_id), headers)
        })
        .await
    } else if has_query_key(&req, "download") {
        show::download_show(app, course_id, assignment_id, None, Some(anonymous_id), req).await
    } else {
        show::submission_show(app, course_id, assignment_id, None, Some(anonymous_id), req).await
    }
}

async fn preview_show_action(
    req: Req,
    raw_course: String,
    raw_asg: String,
    raw_user: Option<String>,
    raw_anon: Option<String>,
    headers: axum::http::HeaderMap,
) -> Result<Response, Fallback> {
    let is_anon = raw_anon.is_some();
    let cid = parse_local_id(&raw_course)?;
    let asg_id = parse_local_id(&raw_asg)?;

    // PreviewsBaseController has no K5Mode, and the frame renders without
    // headers: a K-5 user or course only changes the layout's ENV.
    let shell = Shell::load_k5(&req).await?;
    let course_shell = CourseShell::load_k5(
        &req,
        &shell,
        cid,
        &["manage_grades", "view_all_grades", "read_as_admin"],
    )
    .await?;

    let pool = req.ctx.app.db.default_pool();

    let Some(asg) = sdb::find_preview_assignment(pool, cid, asg_id).await? else {
        return show::render_user_not_found(&req, &shell.base_url, cid, None, &raw_asg, false).await;
    };

    // Resolve target user & root submission matching SubmissionForShow / AnonymousSubmissionForShow
    let (target_user, root_sub) = if let Some(ref anon_raw) = raw_anon {
        let clean = strip_json_suffix(anon_raw);
        match sdb::find_preview_submission_by_anon_id(pool, asg.id, clean).await? {
            Some(sub) => {
                let users = sdb::find_preview_users_by_ids(pool, &[sub.user_id]).await?;
                let u = users.into_iter().next().unwrap_or(sdb::PreviewUserRow {
                    id: sub.user_id,
                    name: None,
                    short_name: None,
                    pronouns: None,
                });
                (u, Some(sub))
            }
            None => (
                sdb::PreviewUserRow {
                    id: 0,
                    name: None,
                    short_name: None,
                    pronouns: None,
                },
                None,
            ),
        }
    } else if let Some(ref user_raw) = raw_user {
        let uid = parse_local_id(user_raw)?;
        let Some(u) = sdb::find_course_student_user(pool, cid, uid).await? else {
            return show::render_user_not_found(&req, &shell.base_url, cid, Some(asg.id), &raw_asg, false).await;
        };
        let sub = sdb::find_preview_submission_by_user(pool, asg.id, uid).await?;
        (u, sub)
    } else {
        unreachable!("both routes pass a user_id or an anonymous_id");
    };

    // Match `AbstractSubmissionForShow#submission`: when `version` param is supplied
    // for a non-quiz assignment, select `root_submission.submission_history[version.to_i] || root_submission`.
    let root_sub = if let Some(ver_raw) = req.params.get("version") {
        if asg.quiz_id.is_none() {
            if let Some(sub) = root_sub {
                let versions = sdb::submission_versions_for_submissions(pool, &[sub.id]).await?;
                let selected = select_versioned_preview_submission(&sub, &versions, ver_raw);
                Some(selected)
            } else {
                None
            }
        } else {
            root_sub
        }
    } else {
        root_sub
    };

    render_preview(req, shell, course_shell, asg, target_user, root_sub,
        PreviewContext::Course { is_anon, headers }).await
}

enum PreviewContext {
    Course { is_anon: bool, headers: axum::http::HeaderMap },
    Portfolio,
}

/// The portfolio controller has already checked the portfolio's read right,
/// entry and submission owner. Rails renders the current submission directly,
/// without the course controller's version selector or quiz redirects.
pub(in crate::routes) async fn portfolio_preview(
    req: Req,
    asg: sdb::PreviewAssignmentRow,
    sub: sdb::PreviewSubmissionRow,
) -> Result<Response, Fallback> {
    let shell = Shell::load(&req).await?;
    let course_shell = CourseShell::load(
        &req, &shell, asg.context_id, &["manage_grades", "view_all_grades", "read_as_admin"],
    ).await?;
    let users = sdb::find_preview_users_by_ids(req.ctx.app.db.default_pool(), &[sub.user_id]).await?;
    let user = users.into_iter().next().ok_or(Fallback::NOT_FOUND)?;
    render_preview(req, shell, course_shell, asg, user, Some(sub), PreviewContext::Portfolio).await
}

async fn render_preview(
    req: Req,
    shell: Shell,
    course_shell: CourseShell,
    asg: sdb::PreviewAssignmentRow,
    target_user: sdb::PreviewUserRow,
    root_sub: Option<sdb::PreviewSubmissionRow>,
    context: PreviewContext,
) -> Result<Response, Fallback> {
    let cid = asg.context_id;
    let pool = req.ctx.app.db.default_pool();
    let viewer = shell.user.id;
    let domain_root = shell.root.id;
    let now = req.ctx.clock.now_naive();
    let target_uid = target_user.id;
    let portfolio = matches!(context, PreviewContext::Portfolio);
    let is_anon = matches!(context, PreviewContext::Course { is_anon: true, .. });

    // Load assessment request for viewer (for peer review checks & author name)
    let assessment_req = if !portfolio && let Some(ref sub) = root_sub {
        sdb::find_assessment_request_for_assessor(pool, sub.id, viewer).await?
    } else {
        None
    };

    // Load policy & AssignmentView for authorization, anonymize_students?, visible_to_user?
    let need = AssignmentNeed {
        course: Some(cid),
        assignments: vec![asg.id],
        submissions: root_sub.as_ref().map(|s| vec![s.id]).unwrap_or_default(),
        users: vec![viewer, target_uid],
        viewer: Some(viewer),
        ..AssignmentNeed::default()
    };
    let rows = AssignmentRows::load(pool, &need, domain_root, now).await?;
    let asg_row = &rows.assignments[&asg.id];
    let (mut gscope, cw_scope) = rows.policy_scopes(Some(viewer), domain_root);
    gscope.accounts.extend([AccountId(shell.site_admin), AccountId(domain_root)]);
    let mut facts = load_groups(pool, &gscope).await?;
    coursework_facts::load(pool, &mut facts, &cw_scope).await?;

    let env = Env {
        pool,
        registry: &req.ctx.app.flags,
        site_admin_id: Some(shell.site_admin),
        domain_root_account_id: Some(domain_root),
        local: req.ctx.app.test_mode,
    };
    let mut flags = PolicyFlags::new(&req.ctx.app.flags);

    let ek = req
        .ctx
        .app
        .encryption_keys.current()
        .to_string();
    let jk = sub_jwt_key()?;

    // Course enrollment checks matching `Course#user_is_student?`, `Course#user_is_instructor?`,
    // and `current_user_is_observing_submission_owner?`
    let all_enrolls = sdb::course_enrollments(pool, cid).await?;
    let user_is_student = all_enrolls.iter().any(|e| {
        e.user_id == viewer
            && e.kind == "StudentEnrollment"
            && e.workflow_state == "active"
    });
    let user_is_instructor = all_enrolls.iter().any(|e| {
        e.user_id == viewer
            && matches!(
                e.kind.as_str(),
                "TeacherEnrollment" | "TaEnrollment" | "DesignerEnrollment"
            )
            && e.workflow_state == "active"
    });
    let current_user_is_student = user_is_student && !user_is_instructor;
    let current_user_is_observer_of_owner = all_enrolls.iter().any(|e| {
        e.user_id == viewer
            && e.kind == "ObserverEnrollment"
            && e.workflow_state == "active"
            && e.associated_user_id == Some(target_uid)
    });
    let is_peer_reviewer = assessment_req.is_some();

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
    let root_sub_id = root_sub.as_ref().map(|s| s.id);
    let base_url = req.base_url();

    let (asg_anonymize, can_read_sub, visible_to_viewer, can_read_assessment_user, can_view_turnitin) =
        flags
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
                let anon = assignment_anonymize_students(&av, asg_row);
                let sub_fact = root_sub_id
                    .and_then(|id| p.facts.coursework.submissions.get(&id))
                    .unwrap_or(&synth_sub);
                let can_read = p.grants(sub_fact, Some(UserId(viewer)), "read");
                let can_tii = p.grants(sub_fact, Some(UserId(viewer)), "view_turnitin_report");
                let vis = av.assignment_visible_to_user(asg_row, Some(viewer));
                let can_read_ar_user = match assessment_req.as_ref() {
                    None => true,
                    Some(_) => {
                        // `AssessmentRequest#grants_right?(user, :read_assessment_user)`:
                        // `!assignment.anonymous_peer_reviews? || course.grants_right?(user, :view_all_grades)`
                        !asg.anonymous_peer_reviews
                            || course_shell.can("view_all_grades")
                            || course_shell.can("manage_grades")
                    }
                };
                (anon, can_read, vis, can_read_ar_user, can_tii)
            })
            .await?;

    // `PreviewsBaseController#anonymize_students?`
    let anonymize_students = if portfolio {
        asg_anonymize
    } else if current_user_is_student {
        asg.anonymous_peer_reviews && is_peer_reviewer
    } else if current_user_is_observer_of_owner {
        false
    } else {
        asg_anonymize
    };

    // `PreviewsController#show`: `return render_unauthorized_action if anonymize_students?`
    if let PreviewContext::Course { headers, .. } = context
        && ((!is_anon && anonymize_students) || !can_read_sub)
    {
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

    let flash_notice = (!visible_to_viewer)
        .then(|| "This assignment will no longer count towards your grade.".to_string());

    let sub_type = root_sub
        .as_ref()
        .and_then(|s| s.submission_type.as_deref())
        .unwrap_or("");

    // Quiz redirects (`PreviewsBaseController#redirect?`)
    let quiz_sub_version = if let Some(qsid) = root_sub.as_ref().and_then(|s| s.quiz_submission_id) {
        find_quiz_submission_finished_version(pool, qsid).await?
    } else {
        None
    };

    let redirect_to_quiz = asg.quiz_id.is_some() && current_user_is_student;
    let redirect_to_quiz_history =
        !redirect_to_quiz && sub_type == "online_quiz" && quiz_sub_version.is_some();

    if !portfolio && (redirect_to_quiz || redirect_to_quiz_history) && asg.quiz_id.is_some() {
        let quiz_id = asg.quiz_id.unwrap();
        let loc = if redirect_to_quiz {
            format!("{}/courses/{cid}/quizzes/{quiz_id}?headless=1", shell.base_url)
        } else {
            let mut qp: BTreeMap<&str, String> = BTreeMap::new();
            qp.insert("headless", "1".into());
            if let Some(hsn) = req.params.get("hide_student_name") {
                qp.insert("hide_student_name", hsn.to_string());
            }
            qp.insert("user_id", target_uid.to_string());
            let ver = req
                .params
                .get("version")
                .map(str::to_string)
                .or_else(|| quiz_sub_version.map(|v| v.to_string()));
            if let Some(v) = ver {
                qp.insert("version", v);
            }
            format!(
                "{}/courses/{cid}/quizzes/{quiz_id}/history?{}",
                shell.base_url,
                encode_query(&qp)
            )
        };
        if let Some(msg) = flash_notice {
            return crate::routes::auth::session_cookie::flash_redirect(
                &req.ctx, &loc, "notice", &msg, true,
            );
        }
        return Ok(crate::redirect::found(&loc));
    }

    // Originality / plagiarism score data for text/upload views
    let root_target = Target::existing(&env, canvas_db::feature_flags::ContextRef::Account(domain_root))
        .await?;
    let show_updated_plagiarism_icons = env
        .feature_enabled(&root_target, "new_gradebook_plagiarism_indicator")
        .await?;
    let originality_ctx = if matches!(sub_type, "online_text_entry" | "online_upload") {
        if let Some(ref sub) = root_sub {
            let cpf_migrated = sdb::assignment_has_cpf_migrated_processor(pool, asg.id).await?;
            let reports = sdb::originality_reports_for_submission(pool, sub.id).await?;
            Some(build_originality_ctx(sub, &reports, cpf_migrated))
        } else {
            None
        }
    } else {
        None
    };

    // Course feature flags for ENV and view
    let course_target = Target::existing(&env, canvas_db::feature_flags::ContextRef::Course(cid))
        .await?;
    let emojis_enabled = env
        .feature_enabled(&course_target, "submission_comment_emojis")
        .await?;
    let discussion_checkpoints_enabled = shell.flag(Owner::SiteAdmin, "discussion_checkpoints")
        || env
            .feature_enabled(&course_target, "discussion_checkpoints")
            .await?;

    let emoji_deny_list = shell
        .root
        .settings
        .as_deref()
        .and_then(|s| yaml::decode(s).ok())
        .and_then(|y| match y {
            Yaml::Hash(entries) | Yaml::HashWithIndifferentAccess(entries) => {
                entries.into_iter().find_map(|(k, v)| match k {
                    Yaml::Symbol(s) | Yaml::Str(s) if s == "emoji_deny_list" => {
                        Some(yaml_to_json(&v))
                    }
                    _ => None,
                })
            }
            _ => None,
        })
        .unwrap_or(Value::Null);

    let mut portfolio_env = Map::new();
    if portfolio {
        use crate::page::rce::{RceContext, RceInputs, insert_rce_js_env};
        insert_rce_js_env(&mut portfolio_env, &RceInputs {
            pool,
            test_mode: req.ctx.app.test_mode,
            domain: &shell.host,
            has_user: true,
            context: RceContext::None,
            account_chain: None,
        }).await?;
    }

    let mut page_env = Map::new();
    page_env.insert("CONTEXT_ACTION_SOURCE".into(), json!("submissions"));
    page_env.insert("EMOJIS_ENABLED".into(), json!(emojis_enabled));
    page_env.insert("EMOJI_DENY_LIST".into(), emoji_deny_list);

    let mut js_bundles: Vec<&'static str> = vec!["submissions_show_preview_asset_report_status"];

    let hide_student_name_raw = req.params.get("hide_student_name").map(str::to_string);
    let hide_student_name = hide_student_name_raw.is_some();
    let show_full_discussion_immediately = req
        .params
        .get("show_full_discussion_immediately")
        .is_some();
    let use_discussion_toggle_link = req.params.get("use_discussion_toggle_link").is_some();

    let user_name = if hide_student_name {
        "This Student".to_string()
    } else if can_read_assessment_user {
        context_user_name_display(&target_user)
    } else {
        "Anonymous User".to_string()
    };

    let sub_id_str = root_sub
        .as_ref()
        .map(|s| s.id.to_string())
        .unwrap_or_default();

    // Branch selection matching `app/views/submissions/show_preview.html.erb`
    let mode;
    let mut discussion_iframe_src = String::new();
    let mut discussion_intro_html = String::new();
    let mut show_entire_discussion_url = String::new();
    let mut entries_ctx: Vec<Tpl> = Vec::new();
    let mut delete_png_url = String::new();
    let mut authenticity_token = String::new();

    let mut submission_url = String::new();
    let mut url_has_image = false;
    let mut url_image_preview_url = String::new();

    let mut body_html = String::new();
    let mut text_originality_html = String::new();
    let mut attachments_ctx: Vec<Tpl> = Vec::new();
    let mut quiz_history_url = String::new();
    let mut media_comment_id = String::new();
    let mut media_comment_type = String::new();
    let mut lti_launch_url = String::new();
    let mut student_annotation_src = String::new();
    let mut extra_body_classes: Vec<&'static str> = Vec::new();

    let is_discussion_asg = asg.submission_types.as_deref() == Some("discussion_topic");
    let discussion_topic = if is_discussion_asg {
        sdb::find_discussion_topic_for_assignment(pool, asg.id).await?
    } else {
        None
    };

    if let Some(ref topic) = discussion_topic {
        js_bundles.push("submissions_show_preview_media");
        let for_group = topic.group_category_id.is_some();
        let entries = if for_group {
            sdb::find_child_discussion_entries_for_user(pool, topic.id, target_uid).await?
        } else {
            sdb::find_discussion_entries_for_topic_and_user(pool, topic.id, target_uid).await?
        };

        let group_id = if let Some(gcid) = topic.group_category_id {
            sdb::find_user_group_in_category(pool, gcid, target_uid).await?
        } else {
            None
        };

        let topic_to_show = if for_group {
            if let Some(gid) = group_id {
                sdb::find_child_discussion_topic(pool, topic.id, gid)
                    .await?
                    .unwrap_or_else(|| topic.clone())
            } else {
                topic.clone()
            }
        } else {
            topic.clone()
        };

        if show_full_discussion_immediately {
            mode = "discussion_iframe";
            let mut qp: BTreeMap<&str, String> = BTreeMap::new();
            qp.insert("embed", "true".into());
            if hide_student_name {
                qp.insert("hidden_user_id", target_uid.to_string());
            }
            qp.insert("persist", "1".into());
            qp.insert("student_id", target_uid.to_string());
            if let Some(eid) = req.params.get("entry_id") {
                qp.insert("entry_id", eid.to_string());
            } else if let Some(first) = entries.first() {
                qp.insert("entry_id", first.id.to_string());
            }
            let ctx_prefix = if topic_to_show.context_type == "Group" {
                format!("groups/{}", topic_to_show.context_id)
            } else {
                format!("courses/{}", topic_to_show.context_id)
            };
            discussion_iframe_src = format!(
                "/{ctx_prefix}/discussion_topics/{}?{}",
                topic_to_show.id,
                encode_query(&qp)
            );
        } else {
            mode = "discussion_entries";
            let esc_user = escape_html(&user_name);
            discussion_intro_html = if !visible_to_viewer {
                if for_group && group_id.is_some() {
                    format!(
                        "The submissions for this assignment are posts in the assignment&#39;s discussion for this group. Below are the discussion posts for {esc_user}."
                    )
                } else {
                    format!(
                        "The submissions for this assignment are posts in the assignment&#39;s discussion. Below are the discussion posts for {esc_user}."
                    )
                }
            } else if for_group && group_id.is_some() {
                let gid = group_id.unwrap();
                if discussion_checkpoints_enabled && use_discussion_toggle_link {
                    format!(
                        "The submissions for the assignment are posts in the assignment&#39;s discussion for this group. You can view the discussion posts for {esc_user} below, or you can <button id='discussion_temporary_toggle' <b>switch to viewing the full group discussion context.</b></button>"
                    )
                } else {
                    let mut qp: BTreeMap<&str, String> = BTreeMap::new();
                    qp.insert("embed", "true".into());
                    if hide_student_name {
                        qp.insert("hidden_user_id", target_uid.to_string());
                    }
                    if let Some(ref hsn) = hide_student_name_raw {
                        qp.insert("hide_student_names", hsn.clone());
                    }
                    qp.insert("headless", "1".into());
                    qp.insert("root_discussion_topic_id", topic.id.to_string());
                    let href = format!(
                        "/groups/{gid}/discussion_topics?{}",
                        encode_query(&qp)
                    );
                    format!(
                        "The submissions for this assignment are posts in the assignment&#39;s discussion for this group. Below are the discussion posts for {esc_user}, or you can <a role='button' id='discussion_view_link'  href=\"{href}\"><b>view the full group discussion</b></a>."
                    )
                }
            } else if discussion_checkpoints_enabled && use_discussion_toggle_link {
                format!(
                    "The submissions for the assignment are posts in the assignment&#39;s discussion. You can view the discussion posts for {esc_user} below, or you can <button id='discussion_temporary_toggle'><b>switch to viewing the full discussion context.</b></button>"
                )
            } else {
                let mut qp: BTreeMap<&str, String> = BTreeMap::new();
                qp.insert("embed", "true".into());
                if hide_student_name {
                    qp.insert("hidden_user_id", target_uid.to_string());
                }
                if let Some(ref hsn) = hide_student_name_raw {
                    qp.insert("hide_student_names", hsn.clone());
                }
                qp.insert("headless", "1".into());
                let href = format!(
                    "/courses/{cid}/discussion_topics/{}?{}",
                    topic.id,
                    encode_query(&qp)
                );
                format!(
                    "The submissions for this assignment are posts in the assignment&#39;s discussion. Below are the discussion posts for {esc_user}, or you can <a role='button' id='discussion_view_link'  href=\"{href}\"><b>view the full discussion</b></a>."
                )
            };

            show_entire_discussion_url = format!(
                "/courses/{cid}/discussion_topics/{}?combined=1&embed=true&headless=1",
                topic.id
            );

            if !entries.is_empty() {
                delete_png_url = assets::get()
                    .ok()
                    .and_then(|a| a.url_for_tag(&req.scheme, "images/delete.png"))
                    .unwrap_or_else(|| "/images/delete.png".to_string());

                let pad = random_bytes::<32>();
                authenticity_token = csrf::mask(&req.ctx.csrf.token, pad);

                let eids: Vec<i64> = entries.iter().map(|e| e.id).collect();
                let read_states = sdb::discussion_entry_read_states(pool, &eids, viewer).await?;

                let att_ids: Vec<i64> = entries.iter().filter_map(|e| e.attachment_id).collect();
                let atts: HashMap<i64, sdb::PreviewAttachmentRow> =
                    sdb::find_preview_attachments(pool, &att_ids)
                        .await?
                        .into_iter()
                        .map(|a| (a.id, a))
                        .collect();

                let editor_ids: Vec<i64> = entries
                    .iter()
                    .filter_map(|e| {
                        let ed = e.editor_id?;
                        (Some(ed) != e.user_id).then_some(ed)
                    })
                    .collect();
                let editors: HashMap<i64, sdb::PreviewUserRow> =
                    sdb::find_preview_users_by_ids(pool, &editor_ids)
                        .await?
                        .into_iter()
                        .map(|u| (u.id, u))
                        .collect();

                for e in &entries {
                    let e_ctx_prefix = if e.context_type == "Group" {
                        format!("groups/{}", e.context_id)
                    } else {
                        format!("courses/{}", e.context_id)
                    };
                    let read_state = read_states
                        .get(&e.id)
                        .map(String::as_str)
                        .unwrap_or("unread");
                    let mark_read_url = format!(
                        "/api/v1/{e_ctx_prefix}/discussion_topics/{}/entries/{}/read",
                        e.discussion_topic_id, e.id
                    );
                    let mut hqp: BTreeMap<&str, String> = BTreeMap::new();
                    hqp.insert("embed", "true".into());
                    hqp.insert("headless", "1".into());
                    if let Some(ref hsn) = hide_student_name_raw {
                        hqp.insert("hide_student_names", hsn.clone());
                    }
                    if let Some(uid) = e.user_id {
                        hqp.insert("student_id", uid.to_string());
                    } else {
                        hqp.insert("student_id", "{{ user_id }}".into());
                    }
                    let topic_url = format!(
                        "/{e_ctx_prefix}/discussion_topics/{}?{}",
                        e.discussion_topic_id,
                        encode_query(&hqp)
                    );
                    let created_at_iso = e
                        .created_at
                        .map(|dt| dt.format("%Y-%m-%dT%H:%M:%SZ").to_string())
                        .unwrap_or_default();
                    let created_at_display = match e.created_at {
                        Some(dt) => Tpl::from(format_datetime_event(dt, now)),
                        None => Tpl::from_safe_string("&nbsp;".to_string()),
                    };
                    let msg_raw = e.message.as_deref().unwrap_or("");
                    let message_html = if msg_raw.is_empty() {
                        Tpl::from_safe_string("&nbsp;".to_string())
                    } else {
                        let rewritten =
                            rewrite_preview_user_content(&req, &shell.base_url, cid, viewer, msg_raw)
                                .await?;
                        Tpl::from_safe_string(rewritten)
                    };
                    let (has_attachment, attachment_url, attachment_name) =
                        if let Some(att) = e.attachment_id.and_then(|aid| atts.get(&aid)) {
                            let verifier = att.uuid.as_deref().unwrap_or("");
                            let url = format!(
                                "{}/files/{}/download?verifier={}",
                                shell.base_url,
                                att.id,
                                cgi_escape(verifier)
                            );
                            (
                                true,
                                url,
                                att.display_name.clone().unwrap_or_default(),
                            )
                        } else {
                            (false, String::new(), String::new())
                        };
                    let edited_by_html = if let Some(ed_id) = e.editor_id.filter(|id| Some(*id) != e.user_id) {
                        let ed_name = editors
                            .get(&ed_id)
                            .map(context_user_name_display)
                            .unwrap_or_default();
                        let ed_url = format!("/{e_ctx_prefix}/users/{ed_id}");
                        Some(Tpl::from_safe_string(format!(
                            "This comment was edited by <a href=\"{}\">{}</a>.",
                            escape_html(&ed_url),
                            escape_html(&ed_name)
                        )))
                    } else {
                        None
                    };
                    let course_id_text = if e.context_type == "Course" {
                        e.context_id.to_string()
                    } else {
                        String::new()
                    };
                    let parent_id_html = match e.parent_id {
                        Some(pid) => Tpl::from(pid.to_string()),
                        None => Tpl::from_safe_string(String::new()),
                    };
                    entries_ctx.push(context! {
                        id => e.id,
                        discussion_topic_id => e.discussion_topic_id,
                        topic_title => e.topic_title.as_deref().unwrap_or(""),
                        read_state,
                        mark_read_url,
                        topic_url,
                        created_at_iso,
                        created_at_display,
                        course_id_text,
                        message_html,
                        message_raw => msg_raw,
                        has_attachment,
                        attachment_url,
                        attachment_name,
                        edited_by_html,
                        blank_user_url => format!("/{e_ctx_prefix}/users/"),
                        blank_delete_url => format!("/{e_ctx_prefix}/discussion_entries/%7B%7B%20id%20%7D%7D"),
                        entries_form_url => format!("/{e_ctx_prefix}/discussion_entries"),
                        edit_entry_url => format!("/{e_ctx_prefix}/discussion_entries/{}", e.id),
                        parent_id_html,
                    });
                }
            }
        }
    } else if sub_type == "online_url" {
        mode = "online_url";
        let sub = root_sub.as_ref().unwrap();
        submission_url = sub.url.clone().unwrap_or_else(|| req.path.clone());
        if sub.processed.unwrap_or(false) {
            if let Some(att_id) = sub.attachment_id {
                let atts = sdb::find_preview_attachments(pool, &[att_id]).await?;
                if let Some(att) = atts.first().filter(|a| a.content_type.as_deref().is_some_and(|ct| ct.contains("image"))) {
                    url_has_image = true;
                    url_image_preview_url = if anonymize_students {
                        let anon = sub.anonymous_id.as_deref().unwrap_or("");
                        format!(
                            "/courses/{cid}/assignments/{}/anonymous_submissions/{}?download={}",
                            asg.id,
                            cgi_escape(anon),
                            att.id
                        )
                    } else {
                        format!(
                            "/courses/{cid}/assignments/{}/submissions/{}?download={}",
                            asg.id, target_uid, att.id
                        )
                    };
                }
            }
            // Submission#processed? checks the screenshot's MIME type,
            // but the template tests the raw processed column for image.id.
            if !url_has_image {
                if portfolio {
                    // The rescue page keeps the portfolio controller's
                    // `rce_js_env` and `@headers = false`; nothing is written yet.
                    crate::after_write::note_page(Page { env: portfolio_env.clone(), no_headers: true, ..Page::default() });
                }
                crate::after_write::note_context("Course", cid);
                crate::after_write::note_error_at(crate::page::error_pages::ErrorAt::new("Course", cid, None));
                let cause = "undefined method 'id' for nil";
                return Err(Fallback::raised("ActionView::Template::Error", format!("{cause} caused by {cause}")));
            }
        }
    } else if sub_type == "online_text_entry" {
        mode = "online_text_entry";
        js_bundles.push("submissions_show_preview_text");
        let sub = root_sub.as_ref().unwrap();
        let raw_body = sub.body.as_deref().unwrap_or("");
        body_html = if raw_body.trim().is_empty() {
            raw_body.to_string()
        } else {
            rewrite_preview_user_content(&req, &shell.base_url, cid, viewer, raw_body).await?
        };
        if let Some(ref octx) = originality_ctx {
            text_originality_html = render_originality_score_html(
                octx,
                can_view_turnitin,
                show_updated_plagiarism_icons,
                &shell.base_url,
                cid,
                asg.id,
                sub,
                is_anon,
                None,
            )?;
        }
    } else if sub_type == "online_upload" {
        mode = "online_upload";
        js_bundles.push("submissions_show_preview_upload");
        let sub = root_sub.as_ref().unwrap();
        let mut att_ids: Vec<i64> = Vec::new();
        if let Some(raw) = sub.attachment_ids.as_deref() {
            for part in raw.split(',') {
                if let Ok(id) = part.trim().parse::<i64>() {
                    if !att_ids.contains(&id) {
                        att_ids.push(id);
                    }
                }
            }
        }
        if let Some(aid) = sub.attachment_id {
            if !att_ids.contains(&aid) {
                att_ids.push(aid);
            }
        }
        if !att_ids.is_empty() {
            // `Canvadocs.enabled?`: each canvadocable file gets its preview link
            let canvadocs = match canvas_db::canvadoc_rows::canvadocs_settings(pool).await? {
                None => None,
                Some(settings) => {
                    // `user_type(@context, @current_user)`: no enrollment asks the account
                    let enrollment_type = match canvas_db::canvadoc_rows::first_enrollment_type(pool, cid, viewer).await? {
                        Some(t) => {
                            let t = t.trim_end_matches("Enrollment").to_ascii_lowercase();
                            if matches!(t.as_str(), "studentview" | "observer") { "student".to_string() } else { t }
                        }
                        None => {
                            if course_shell.can("read_as_admin") {
                                "admin".to_string()
                            } else {
                                String::new()
                            }
                        }
                    };
                    let anon = if course_shell.can("manage_grades") {
                        json!(canvas_db::canvadoc_rows::anonymous_instructor_annotations(pool, asg.id).await?)
                    } else {
                        json!(false)
                    };
                    let annotations_supported = super::canvadoc_links::annotations_supported(settings.as_deref());
                    Some(super::canvadoc_links::Canvadocs {
                        annotations_supported,
                        iwork: super::super::groups_collab::collab_conf_html::account_flag_enabled(
                            &req,
                            &shell,
                            shell.root.id,
                            "docviewer_enable_iwork_files",
                        )
                        .await?,
                        anonymous_instructor_annotations: anon,
                        submission_id: sub.id,
                        enrollment_type: (!enrollment_type.is_empty()).then_some(enrollment_type),
                        user_global_id: shell.global_id(viewer),
                        unread: sdb::user_preference_truthy(pool, viewer, "unread_submission_annotations", shell.global_id(sub.id))
                            .await?,
                        access_token: req.params.get("access_token").map(str::to_string),
                        hmac_key: req.ctx.app.encryption_keys.current().clone(),
                        base_url: shell.base_url.clone(),
                    })
                }
            };
            let canvadoc_rows: HashMap<i64, canvas_db::canvadoc_rows::CanvadocAttachment> = match &canvadocs {
                Some(_) => canvas_db::canvadoc_rows::canvadoc_attachments(pool, &att_ids).await?.into_iter().map(|a| (a.id, a)).collect(),
                None => HashMap::new(),
            };
            let att_map: HashMap<i64, sdb::PreviewAttachmentRow> =
                sdb::find_preview_attachments(pool, &att_ids)
                    .await?
                    .into_iter()
                    .map(|a| (a.id, a))
                    .collect();
            for aid in &att_ids {
                if let Some(att) = att_map.get(aid) {
                    let preview_url = if anonymize_students {
                        let anon = sub.anonymous_id.as_deref().unwrap_or("");
                        format!(
                            "/courses/{cid}/assignments/{}/anonymous_submissions/{}?download={}",
                            asg.id,
                            cgi_escape(anon),
                            att.id
                        )
                    } else {
                        format!(
                            "/courses/{cid}/assignments/{}/submissions/{}?download={}",
                            asg.id, target_uid, att.id
                        )
                    };
                    let originality_html = if let Some(ref octx) = originality_ctx {
                        render_originality_score_html(
                            octx,
                            can_view_turnitin,
                            show_updated_plagiarism_icons,
                            &shell.base_url,
                            cid,
                            asg.id,
                            sub,
                            is_anon,
                            Some(att.id),
                        )?
                    } else {
                        String::new()
                    };
                    let canvadoc = match (&canvadocs, canvadoc_rows.get(&att.id)) {
                        (Some(c), Some(row)) => c.link(row, att.display_name.as_deref().unwrap_or(""))?,
                        _ => None,
                    };
                    attachments_ctx.push(context! {
                        id => att.id,
                        canvadoc,
                        preview_url,
                        mime_class => mime_class(att.content_type.as_deref()),
                        display_name => att.display_name.as_deref().unwrap_or(""),
                        human_size => att.size.map(number_to_human_size).unwrap_or_default(),
                        originality_html => Tpl::from_safe_string(originality_html),
                    });
                }
            }
        }
    } else if sub_type == "online_quiz" && asg.quiz_id.is_some() {
        mode = "online_quiz_meta";
        let quiz_id = asg.quiz_id.unwrap();
        let mut qp: BTreeMap<&str, String> = BTreeMap::new();
        qp.insert("headless", "1".into());
        if let Some(ref hsn) = hide_student_name_raw {
            qp.insert("hide_student_name", hsn.clone());
        }
        qp.insert("user_id", target_uid.to_string());
        if let Some(v) = quiz_sub_version {
            qp.insert("version", v.to_string());
        }
        quiz_history_url = format!(
            "/courses/{cid}/quizzes/{quiz_id}/history?{}",
            encode_query(&qp)
        );
    } else if sub_type == "basic_lti_launch" {
        mode = "basic_lti_launch";
        let sub_url = root_sub
            .as_ref()
            .and_then(|s| s.url.as_deref())
            .unwrap_or("");
        let mut qp: BTreeMap<&str, String> = BTreeMap::new();
        qp.insert("assignment_id", asg.id.to_string());
        qp.insert("display", "borderless".into());
        if !sub_url.is_empty() {
            qp.insert("url", sub_url.to_string());
        }
        let origin = if portfolio {
            let host = crate::routes::modules::default_host(&req.ctx).unwrap_or_else(|| shell.host.clone());
            format!("{}://{host}", req.scheme)
        } else {
            shell.base_url.clone()
        };
        lti_launch_url = format!(
            "{}/courses/{cid}/external_tools/retrieve?{}",
            origin,
            encode_query(&qp)
        );
    } else if sub_type == "student_annotation" {
        mode = "student_annotation";
        extra_body_classes.push("full-width");
        extra_body_classes.push("student-annotation-container");
        if let Some(ref sub) = root_sub {
            if let Some((launch_id, att_id)) =
                sdb::canvadocs_annotation_context(pool, sub.id, sub.attempt).await?
            {
                let enrollment_type = match canvas_db::canvadoc_rows::first_enrollment_type(pool, cid, viewer).await? {
                    Some(t) => {
                        let t = t.trim_end_matches("Enrollment").to_ascii_lowercase();
                        if matches!(t.as_str(), "studentview" | "observer") { "student".to_string() } else { t }
                    }
                    None => if course_shell.can("read_as_admin") { "admin".to_string() } else { String::new() },
                };
                let anon = if course_shell.can("manage_grades") {
                    json!(canvas_db::canvadoc_rows::anonymous_instructor_annotations(pool, asg.id).await?)
                } else {
                    json!(false)
                };
                let cd = super::canvadoc_links::Canvadocs {
                    annotations_supported: true,
                    iwork: false,
                    anonymous_instructor_annotations: anon,
                    submission_id: sub.id,
                    enrollment_type: (!enrollment_type.is_empty()).then_some(enrollment_type),
                    user_global_id: shell.global_id(viewer),
                    unread: false,
                    access_token: req.params.get("access_token").map(str::to_string),
                    hmac_key: req.ctx.app.encryption_keys.current().clone(),
                    base_url: shell.base_url.clone(),
                };
                student_annotation_src = cd.annotation_iframe_url(att_id, &launch_id);
            }
        }
    } else if sub_type == "media_recording"
        && root_sub
            .as_ref()
            .and_then(|s| s.media_comment_id.as_deref())
            .is_some_and(|m| !m.is_empty())
    {
        mode = "media_recording";
        js_bundles.push("submissions_show_preview_media");
        let sub = root_sub.as_ref().unwrap();
        media_comment_id = sub.media_comment_id.clone().unwrap_or_default();
        media_comment_type = sub.media_comment_type.clone().unwrap_or_default();
    } else if !sub_type.is_empty()
        || matches!(
            asg.submission_types.as_deref(),
            Some("on_paper") | Some("external_tool")
        )
    {
        mode = "no_preview_available";
    } else {
        mode = "no_submission";
    }

    let locale = shell.locale.as_str();
    let t_external_url = crate::i18n::t(locale, "submissions.show_preview.external_url_submission", "This submission was a URL to an external page.", &[]);
    let t_entry_with_image = crate::i18n::t(locale, "submissions.show_preview.entry_with_image", "We've included a snapshot of what the page looked like when it was submitted.", &[]);
    let t_entry_no_image = crate::i18n::t(locale, "submissions.show_preview.entry_no_image", "Keep in mind that this page may have changed since the submission originally occurred.", &[]);
    let t_view_new_tab = crate::i18n::t(locale, "submissions.show_preview.view_in_a_new_tab", "(View in a new tab)", &[]);
    let t_external_link_title = crate::i18n::t(locale, "submissions.show_preview.titles.external_link", "Links to an external site.", &[]);
    let t_no_preview = crate::i18n::t(locale, "submissions.show_preview.no_preview_available", "No Preview Available", &[]);
    let t_no_submission = crate::i18n::t(locale, "submissions.show_preview.no_submission", "No Submission", &[]);
    let content = templates()
        .get_template("show_preview.html")
        .and_then(|t| {
            t.render(context! {
                mode,
                discussion_iframe_src,
                discussion_intro_html => Tpl::from_safe_string(discussion_intro_html),
                entries => entries_ctx,
                assignment_visible_to_user => visible_to_viewer,
                discussion_checkpoints_enabled,
                use_discussion_toggle_link,
                hide_student_names => hide_student_name,
                delete_png_url,
                include_authenticity_token => req.ctx.csrf.protect,
                authenticity_token,
                show_entire_discussion_url,
                submission_url,
                url_has_image,
                url_image_preview_url,
                t_external_url,
                t_entry_with_image,
                t_entry_no_image,
                t_view_new_tab,
                t_external_link_title,
                t_no_preview,
                t_no_submission,
                submission_id => sub_id_str,
                submission_type => sub_type,
                body_html => Tpl::from_safe_string(body_html),
                text_originality_html => Tpl::from_safe_string(text_originality_html),
                attachments => attachments_ctx,
                quiz_history_url,
                media_comment_id,
                media_comment_type,
                lti_launch_url,
                student_annotation_src,
            })
        })
        .map_err(|e| Fallback::template_error("submissions/previews#show", &e))?;

    let asg_title = asg.title.as_deref().unwrap_or("");
    if portfolio {
        let preview = crate::i18n::t_inferred(locale, "Submission Preview", &[]);
        let page = Page {
            legacy_math: true,
            title: Some(crate::i18n::join_title(locale, &[asg_title, &preview])),
            js_bundles,
            css_bundles: vec!["submission"],
            env: portfolio_env,
            context_asset: Some(format!("course_{cid}")),
            body_classes: extra_body_classes,
            content,
            no_headers: true,
            ..Page::default()
        };
        return page::render(&req, &shell, page).await;
    }
    let mut body_classes = vec!["is-inside-submission-frame"];
    body_classes.extend(extra_body_classes);
    let mut page = course_shell.page(Page {
        title: Some(format!("{asg_title}: Submission Preview")),
        js_bundles,
        css_bundles: vec!["submission"],
        env: page_env,
        body_classes,
        context_in_env: true,
        content,
        no_headers: true,
        ..Default::default()
    });
    page.tabs = None;
    // `flash.now[:notice] = flash_message`
    if let Some(msg) = flash_notice {
        page.flash_now.push(("notice", msg));
    }
    page::render(&req, &shell, page).await
}

struct OriginalityScoreEntry {
    similarity_score: Option<f64>,
    state: String,
    status: Option<String>,
    error_message: Option<String>,
}

struct OriginalityCtx {
    data: HashMap<String, OriginalityScoreEntry>,
    has_provider: bool,
    has_any_reports: bool,
    has_versioned_reports: bool,
}

fn turnitin_state_from_score(score: f64) -> &'static str {
    if score == 0.0 {
        "none"
    } else if score < 25.0 {
        "acceptable"
    } else if score < 50.0 {
        "warning"
    } else if score < 75.0 {
        "problem"
    } else {
        "failure"
    }
}

fn originality_report_matches_version(
    sub: &sdb::PreviewSubmissionRow,
    rep: &sdb::OriginalityReportRow,
    att_id_strs: &[String],
) -> bool {
    let Some(sub_at) = sub.submitted_at else {
        return false;
    };
    if let Some(st) = rep.submission_time {
        if st.format("%Y-%m-%dT%H:%M:%S%.6fZ").to_string()
            == sub_at.format("%Y-%m-%dT%H:%M:%S%.6fZ").to_string()
        {
            return true;
        }
    }
    if let Some(aid) = rep.attachment_id {
        if att_id_strs.iter().any(|s| s == &aid.to_string()) {
            return true;
        }
    }
    if rep.submission_time.is_none() && rep.created_at > sub_at {
        let aid_s = rep.attachment_id.map(|a| a.to_string()).unwrap_or_default();
        if att_id_strs.is_empty() {
            return aid_s.is_empty();
        }
        return att_id_strs.iter().any(|s| s == &aid_s);
    }
    false
}

fn build_originality_ctx(
    sub: &sdb::PreviewSubmissionRow,
    reports: &[sdb::OriginalityReportRow],
    cpf_migrated: bool,
) -> OriginalityCtx {
    let att_id_strs: Vec<String> = sub
        .attachment_ids
        .as_deref()
        .map(|s| s.split(',').map(|p| p.trim().to_string()).filter(|p| !p.is_empty()).collect())
        .unwrap_or_default();
    let mut versioned: Vec<&sdb::OriginalityReportRow> = if sub.submitted_at.is_none() {
        vec![]
    } else {
        reports
            .iter()
            .filter(|r| originality_report_matches_version(sub, r, &att_id_strs))
            .collect()
    };
    let has_versioned_reports = !versioned.is_empty();
    let has_any_reports = !reports.is_empty();
    if cpf_migrated {
        return OriginalityCtx {
            data: HashMap::new(),
            has_provider: false,
            has_any_reports,
            has_versioned_reports,
        };
    }

    let mut data: HashMap<String, OriginalityScoreEntry> = HashMap::new();
    let mut has_provider = false;
    if let Some(raw) = sub.turnitin_data.as_deref().filter(|s| !s.trim().is_empty()) {
        if let Ok(y) = yaml::decode(raw) {
            if let Value::Object(map) = yaml_to_json(&y) {
                if map.get("provider").is_some_and(|v| !v.is_null()) {
                    has_provider = true;
                }
                for (k, v) in map {
                    if matches!(k.as_str(), "webhook_info" | "provider" | "last_processed_attempt") {
                        continue;
                    }
                    if let Value::Object(em) = v {
                        let similarity_score = em.get("similarity_score").and_then(Value::as_f64);
                        let state = em
                            .get("state")
                            .and_then(Value::as_str)
                            .unwrap_or("")
                            .to_string();
                        let status = em.get("status").and_then(Value::as_str).map(str::to_string);
                        let error_message = em
                            .get("error_message")
                            .and_then(Value::as_str)
                            .map(str::to_string);
                        data.insert(
                            k,
                            OriginalityScoreEntry {
                                similarity_score,
                                state,
                                status,
                                error_message,
                            },
                        );
                    }
                }
            }
        }
    }

    versioned.sort_by(|a, b| {
        let rank = |s: &str| match s {
            "pending" => 0,
            "error" => 1,
            "scored" => 2,
            _ => -1,
        };
        rank(&a.workflow_state)
            .cmp(&rank(&b.workflow_state))
            .then_with(|| a.updated_at.cmp(&b.updated_at))
    });
    for r in versioned {
        let asset_key = if let Some(aid) = r.attachment_id {
            format!("attachment_{aid}")
        } else if let Some(st) = r.submission_time {
            format!("submission_{}_{}", r.submission_id, st.format("%Y-%m-%dT%H:%M:%SZ"))
        } else {
            format!("submission_{}", r.submission_id)
        };
        let sim = r
            .originality_score
            .map(|s| canvas_db::grade_calculator::ruby_round(s, 2));
        let state = if r.workflow_state != "scored" {
            r.workflow_state.clone()
        } else {
            turnitin_state_from_score(r.originality_score.unwrap_or(0.0)).to_string()
        };
        data.insert(
            asset_key,
            OriginalityScoreEntry {
                similarity_score: sim,
                state,
                status: Some(r.workflow_state.clone()),
                error_message: r.error_message.clone(),
            },
        );
    }

    OriginalityCtx {
        data,
        has_provider,
        has_any_reports,
        has_versioned_reports,
    }
}

fn format_similarity_score(score: f64) -> String {
    if (score - score.trunc()).abs() < 1e-9 {
        format!("{}", score.trunc() as i64)
    } else {
        format!("{score}")
    }
}

#[allow(clippy::too_many_arguments)]
fn render_originality_score_html(
    octx: &OriginalityCtx,
    can_view_turnitin: bool,
    show_updated_icons: bool,
    base_url: &str,
    cid: i64,
    asg_id: i64,
    sub: &sdb::PreviewSubmissionRow,
    is_anon: bool,
    attachment_id: Option<i64>,
) -> Result<String, Fallback> {
    if !can_view_turnitin {
        return Ok(String::new());
    }
    if octx.has_provider && !octx.has_any_reports {
        return Ok(String::new());
    }
    let att_key = attachment_id.map(|aid| format!("attachment_{aid}"));
    let sub_key = sub
        .submitted_at
        .map(|st| format!("submission_{}_{}", sub.id, st.format("%Y-%m-%dT%H:%M:%SZ")));
    let entry = att_key
        .as_deref()
        .and_then(|k| octx.data.get(k))
        .or_else(|| sub_key.as_deref().and_then(|k| octx.data.get(k)));
    let Some(entry) = entry else {
        return Ok(String::new());
    };
    if entry.similarity_score.is_none() && entry.state != "pending" {
        return Ok(String::new());
    }
    let asset_string = attachment_id
        .map(|aid| format!("attachment_{aid}"))
        .unwrap_or_else(|| format!("submission_{}", sub.id));
    let sub_path = if is_anon {
        format!(
            "anonymous_submissions/{}",
            cgi_escape(sub.anonymous_id.as_deref().unwrap_or(""))
        )
    } else {
        format!("submissions/{}", sub.user_id)
    };
    let attempt_qs = sub.attempt.map(|a| format!("?attempt={a}")).unwrap_or_default();
    let orig_report_url = format!(
        "{base_url}/courses/{cid}/assignments/{asg_id}/{sub_path}/originality_report/{asset_string}{attempt_qs}"
    );
    let orig_report_url_no_attempt = format!(
        "{base_url}/courses/{cid}/assignments/{asg_id}/{sub_path}/originality_report/{asset_string}"
    );

    if show_updated_icons {
        let (report_url, report_title) = if !octx.has_versioned_reports {
            let legacy_asset = attachment_id
                .map(|aid| format!("attachment_{aid}"))
                .unwrap_or_else(|| format!("submission_{}", sub.id));
            (
                format!(
                    "{base_url}/courses/{cid}/assignments/{asg_id}/submissions/{}/vericite/{legacy_asset}",
                    sub.user_id
                ),
                "Similarity score".to_string(),
            )
        } else if let Some(ref em) = entry.error_message.as_deref().filter(|s| !s.is_empty()) {
            (orig_report_url_no_attempt, (*em).to_string())
        } else {
            (orig_report_url, "Similarity score".to_string())
        };
        let status = entry.status.as_deref().unwrap_or("");
        let score = if status == "scored" {
            entry.similarity_score
        } else {
            None
        };
        let icon_class = match status {
            "error" => Some("icon-warning"),
            "pending" => Some("icon-clock"),
            "scored" => score.map(|sc| {
                if sc > 60.0 {
                    "icon-empty icon-Solid"
                } else if sc > 20.0 {
                    "icon-oval-half icon-Solid"
                } else {
                    "icon-certified icon-Solid"
                }
            }),
            _ => None,
        };
        let Some(ic) = icon_class else {
            return Ok(String::new());
        };
        let mut out = format!(
            "<a class=\"turnitin_score_container tooltip\" href=\"{}\" title=\"{}\">\n    <i class=\"{ic}\"></i>",
            escape_html(&report_url),
            escape_html(&report_title),
        );
        if let Some(sc) = score {
            // `I18n.n(score, precision: 1)`
            out.push_str(&format!(
                "\n      <span class=\"turnitin_similarity_score\">{sc:.1}%</span>"
            ));
        }
        out.push_str("\n</a>");
        Ok(out)
    } else {
        let st_esc = escape_html(&entry.state);
        if !octx.has_versioned_reports {
            let legacy_asset = attachment_id
                .map(|aid| format!("attachment_{aid}"))
                .unwrap_or_else(|| format!("submission_{}", sub.id));
            let tii_url = format!(
                "{base_url}/courses/{cid}/assignments/{asg_id}/submissions/{}/turnitin/{legacy_asset}",
                sub.user_id
            );
            let score_str = entry
                .similarity_score
                .map(|s| format!("{}%", format_similarity_score(s)))
                .unwrap_or_else(|| "%".to_string());
            Ok(format!(
                "<span class=\"turnitin_score_container\">\n        <span class=\"turnitin_score_container_caret {st_esc}_score\"></span>\n          <a href=\"{}\"\n            title=\"Similarity score -- more information\"\n            target=\"_blank\"\n            class=\"not_external turnitin_similarity_score {st_esc}_score\">\n            {score_str}</a>\n      </span>",
                escape_html(&tii_url)
            ))
        } else if let Some(em) = entry.error_message.as_deref().filter(|s| !s.is_empty()) {
            let img_name = format!("images/turnitin_{}_score.png", entry.state);
            let img_url = assets::get()
                .ok()
                .and_then(|a| a.url_for_tag(crate::cdn::scheme_of(base_url), &img_name))
                .unwrap_or_else(|| format!("/{img_name}"));
            Ok(format!(
                "<span class=\"turnitin_score_container\">\n        <span class=\"turnitin_score_container_caret {st_esc}_score\"></span>\n            <a title=\"{}\"\n               href=\"{}\"\n               data-tooltip=\"left\"\n               target=\"_blank\" >\n              <img alt=\"{}\" src=\"{}\" />\n            </a>\n      </span>",
                escape_html(em),
                escape_html(&orig_report_url),
                escape_html(em),
                escape_html(&img_url),
            ))
        } else {
            let score_str = entry
                .similarity_score
                .map(|s| format!("{}%", format_similarity_score(s)))
                .unwrap_or_else(|| " ".to_string());
            Ok(format!(
                "<span class=\"turnitin_score_container\">\n        <span class=\"turnitin_score_container_caret {st_esc}_score\"></span>\n            <a href=\"{}\"\n              target=\"_blank\"\n              title=\"Similarity score\"\n              class=\"not_external turnitin_similarity_score {st_esc}_score\"\n              data-tooltip=\"left\">\n              {score_str}\n            </a>\n      </span>",
                escape_html(&orig_report_url)
            ))
        }
    }
}

fn select_versioned_preview_submission(
    root: &sdb::PreviewSubmissionRow,
    versions: &[sdb::SubmissionVersionRow],
    ver_raw: &str,
) -> sdb::PreviewSubmissionRow {
    if versions.is_empty() {
        return root.clone();
    }
    let parse_ver = |v: &sdb::SubmissionVersionRow| -> sdb::PreviewSubmissionRow {
        let parsed = v
            .yaml
            .as_deref()
            .map(super::super::speedgrader::common::parse_yaml_object)
            .unwrap_or_default();
        let mut s = root.clone();
        s.submitted_at = parsed
            .get("submitted_at")
            .and_then(super::super::speedgrader::json::parse_version_time);
        s.workflow_state = parsed
            .get("workflow_state")
            .and_then(Value::as_str)
            .unwrap_or("unsubmitted")
            .to_string();
        s.submission_type = parsed
            .get("submission_type")
            .and_then(Value::as_str)
            .map(str::to_string);
        s.body = parsed.get("body").and_then(Value::as_str).map(str::to_string);
        s.url = parsed.get("url").and_then(Value::as_str).map(str::to_string);
        s.attachment_id = parsed.get("attachment_id").and_then(Value::as_i64);
        s.attachment_ids = parsed
            .get("attachment_ids")
            .and_then(Value::as_str)
            .map(str::to_string);
        s.processed = parsed.get("processed").and_then(Value::as_bool);
        s.attempt = parsed.get("attempt").and_then(Value::as_i64).map(|n| n as i32);
        s.media_comment_id = parsed
            .get("media_comment_id")
            .and_then(Value::as_str)
            .map(str::to_string);
        s.media_comment_type = parsed
            .get("media_comment_type")
            .and_then(Value::as_str)
            .map(str::to_string);
        s.grade = parsed.get("grade").and_then(Value::as_str).map(str::to_string);
        s.score = parsed.get("score").and_then(Value::as_f64);
        s.graded_at = parsed
            .get("graded_at")
            .and_then(super::super::speedgrader::json::parse_version_time);
        s.posted_at = parsed
            .get("posted_at")
            .and_then(super::super::speedgrader::json::parse_version_time);
        s.excused = parsed.get("excused").and_then(Value::as_bool);
        s.grade_matches_current_submission = parsed
            .get("grade_matches_current_submission")
            .and_then(Value::as_bool);
        s.grader_id = parsed.get("grader_id").and_then(Value::as_i64);
        s.grading_period_id = parsed.get("grading_period_id").and_then(Value::as_i64);
        s.cached_due_date = parsed
            .get("cached_due_date")
            .and_then(super::super::speedgrader::json::parse_version_time);
        s.group_id = parsed.get("group_id").and_then(Value::as_i64);
        s
    };

    let mut seen_ts = std::collections::HashSet::new();
    let mut history: Vec<sdb::PreviewSubmissionRow> = Vec::new();
    for v in versions.iter().rev() {
        let vs = parse_ver(v);
        if let Some(ts) = vs.submitted_at.map(|t| t.and_utc().timestamp()) {
            if seen_ts.insert(ts) {
                history.push(vs);
            }
        }
    }
    if history.is_empty() {
        history.push(parse_ver(&versions[0]));
    }
    history.sort_by_key(|v| v.submitted_at);

    // Ruby `String#to_i`: parse leading optional sign + digits, else 0
    let ver_idx: isize = parse_ruby_to_i(ver_raw);
    let picked = if ver_idx >= 0 {
        history.get(ver_idx as usize)
    } else {
        history
            .len()
            .checked_sub((-ver_idx) as usize)
            .and_then(|i| history.get(i))
    };
    picked.cloned().unwrap_or_else(|| root.clone())
}

fn parse_ruby_to_i(s: &str) -> isize {
    let trimmed = s.trim_start();
    let mut chars = trimmed.chars().peekable();
    let neg = match chars.peek() {
        Some('-') => {
            chars.next();
            true
        }
        Some('+') => {
            chars.next();
            false
        }
        _ => false,
    };
    let digits: String = chars.take_while(|c| c.is_ascii_digit()).collect();
    if digits.is_empty() {
        return 0;
    }
    let val = digits.parse::<isize>().unwrap_or(0);
    if neg { -val } else { val }
}

fn context_user_name_display(u: &sdb::PreviewUserRow) -> String {
    let base = u
        .short_name
        .as_deref()
        .filter(|s| !s.is_empty())
        .or(u.name.as_deref())
        .unwrap_or("");
    match u.pronouns.as_deref().filter(|s| !s.is_empty()) {
        Some(p) => format!("{base} ({p})"),
        None => base.to_string(),
    }
}

fn encode_query(qp: &BTreeMap<&str, String>) -> String {
    let mut parts = Vec::with_capacity(qp.len());
    for (k, v) in qp {
        parts.push(format!("{}={}", cgi_escape(k), cgi_escape(v)));
    }
    parts.join("&")
}

fn format_datetime_event(dt: NaiveDateTime, now: NaiveDateTime) -> String {
    const MONTHS: [&str; 12] = [
        "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
    ];
    let mon = MONTHS[(dt.month().saturating_sub(1)) as usize];
    let day = dt.day();
    let date_str = if dt.year() == now.year() {
        format!("{mon} {day}")
    } else {
        format!("{mon} {day}, {}", dt.year())
    };
    let (is_pm, hour12) = dt.hour12();
    let ampm = if is_pm { "pm" } else { "am" };
    let min = dt.minute();
    let time_str = if min == 0 {
        format!("{hour12}{ampm}")
    } else {
        format!("{hour12}:{min:02}{ampm}")
    };
    format!("{date_str} at {time_str}")
}

pub(super) fn number_to_human_size(size: i64) -> String {
    if size < 0 {
        return format!("{size} Bytes");
    }
    let sz = size as f64;
    if size == 1 {
        return "1 Byte".to_string();
    }
    if size < 1024 {
        return format!("{size} Bytes");
    }
    const UNITS: [&str; 4] = ["KB", "MB", "GB", "TB"];
    let mut val = sz / 1024.0;
    let mut idx = 0;
    while val >= 1024.0 && idx + 1 < UNITS.len() {
        val /= 1024.0;
        idx += 1;
    }
    // Rails `number_to_human_size` default precision: 3 significant digits, strip_insignificant_zeros: true
    let formatted = if val >= 100.0 {
        format!("{:.0}", val)
    } else if val >= 10.0 {
        format_trimmed(val, 1)
    } else {
        format_trimmed(val, 2)
    };
    format!("{formatted} {}", UNITS[idx])
}

fn format_trimmed(val: f64, decimals: usize) -> String {
    let s = format!("{:.prec$}", val, prec = decimals);
    if s.contains('.') {
        let trimmed = s.trim_end_matches('0').trim_end_matches('.');
        trimmed.to_string()
    } else {
        s
    }
}

fn cgi_escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' => out.push(b as char),
            b' ' => out.push('+'),
            _ => {
                use std::fmt::Write as _;
                let _ = write!(out, "%{b:02X}");
            }
        }
    }
    out
}

async fn rewrite_preview_user_content(
    req: &Req,
    base_url: &str,
    cid: i64,
    viewer: i64,
    html: &str,
) -> Result<String, Fallback> {
    let uc_req = crate::user_content::Req {
        ctx: &req.ctx,
        origin: base_url,
        no_verifiers: req.params.get("no_verifiers").is_some(),
    };
    let uc_content = crate::user_content::Content {
        ctx_type: "Course",
        ctx_id: cid,
        media_ctx: Some(("Course", cid)),
        location: None,
        viewer: Some(viewer),
        is_public: false,
    };
    crate::user_content::rewrite_html(&uc_req, html, &uc_content).await
}

async fn find_quiz_submission_finished_version(
    pool: &canvas_db::PgPool,
    quiz_submission_id: i64,
) -> Result<Option<i32>, canvas_db::Error> {
    let versions = sdb::quiz_submission_versions(pool, quiz_submission_id).await?;
    for v in versions {
        let Some(ref raw) = v.yaml else { continue };
        let Ok(y) = yaml::decode(raw) else { continue };
        let entries = match y {
            Yaml::Hash(e) | Yaml::HashWithIndifferentAccess(e) => e,
            _ => continue,
        };
        let has_finished = entries.iter().any(|(k, val)| {
            matches!(k, Yaml::Str(s) | Yaml::Symbol(s) if s == "finished_at")
                && !matches!(val, Yaml::Nil)
        });
        if has_finished {
            return Ok(v.number);
        }
    }
    Ok(None)
}
