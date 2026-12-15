//! Route group `submissions`:
//! - `submissions_api`: `for_students`, `index`, `show`, `show_anonymous`,
//!   `gradeable_students`, `multiple_gradeable_students`, `submission_summary`,
//!   `create_file`, read-state endpoints (`mark_submission_read`,
//!   `mark_submission_unread`, `mark_submission_item_read`,
//!   `mark_bulk_submissions_as_read`, `submissions_clear_unread`,
//!   `document_annotations_read_state`, `mark_document_annotations_read`,
//!   `rubric_assessments_read_state`, `mark_rubric_assessments_read`),
//!   plus named-reason fallbacks for grading writes (`update`, `update_anonymous`,
//!   `bulk_update`) until Ruby job enqueueing for score recomputation lands.
//! - `peer_reviews_api`: `index`, `create`, `destroy`, `allocate`.
//! - `submission_comments_api` & `submission_comments`: `create_file`, `update`,
//!   `destroy`, plus named-reason fallback for `annotation_notification`.
//! - `submissions#create`: named-reason fallback for `submit_homework`.

mod audit_and_aliases;
pub(crate) mod canvadoc_links;
mod checkpoints;
mod comments_pdf;
mod docviewer_audit;
mod files_and_comments;
mod peer_reviews;
mod pending;
mod plagiarism;
mod show_vericite;
mod support_helpers;
mod turnitin_repair;
mod what_if;
pub(crate) mod previews;
pub(crate) mod read_state;
mod reads;
pub(crate) mod turnitin_resubmit;
pub(crate) use previews::assignment_attributes_json;
pub(crate) use reads::{render_submissions_batch, render_submissions_batch_as};
mod updates;
pub(crate) use updates::ensure_provisional_grade;
pub(crate) use files_and_comments::{ZipSource, submission_zip, zip_attachment_json};

pub(crate) use pending::{Pending, PendingContext, create_pending_intent, find_assignment as pending_assignment};
pub(crate) use updates::enqueue_submission_save_jobs;
use std::collections::{BTreeSet, HashSet};

use axum::Router;
use axum::routing::{get, patch, post, put};
use canvas_core::id::GlobalId;
use canvas_db::serializer_rows as db;
use canvas_db::submissions_rows::{self as sdb, CourseEnrollmentRow};
use canvas_flags::Env;
use canvas_policy::Policy;
use canvas_policy::coursework_facts::{self, CourseworkScope};
use canvas_policy::enrollment_facts::{GroupScope, load_groups};
use canvas_policy::facts::Facts;
use canvas_policy::files_facts::{FilesScope, load_files};
use canvas_policy::ids::{AccountId, CourseId, UserId};

use super::courses::{find_course, ruby_array};
use super::ported;
use crate::AppState;
use crate::api::{ApiError, Call, Fallback, Params};
use crate::policy_flags::PolicyFlags;

/// Rails routes a `POST` here only through Rack::MethodOverride; anything
/// else is Rails' routing 404, which Rails keeps answering.
fn require_put_override(call: &Call) -> Result<(), Fallback> {
    match call.params.get("_method").map(str::to_ascii_lowercase).as_deref() {
        Some("put") => Ok(()),
        _ => Err(Fallback::method_override_or_no_route(call.params.get("_method"))),
    }
}

/// Notice parameter naming:
/// - `/api/v1/sections/{id}/...` matches `enrollments.rs` (`{id}`).
/// - `/submissions/{user_id}/...` is shared across `show`, `update`, `files`,
///   `read`, `comments`, and `peer_reviews` (where the segment is `submission_id`)
///   so axum/matchit never sees conflicting parameter names at the same depth.
pub fn routes() -> Router<AppState> {
    Router::new()
        // --- submissions_api: for_students (999 reqs) ---
        .route(
            "/api/v1/courses/{course_id}/students/submissions",
            ported(get(reads::course_for_students)),
        )
        .route(
            "/api/v1/courses/{course_id}/students/submissions.json",
            ported(get(reads::course_for_students)),
        )
        .route(
            "/api/v1/sections/{id}/students/submissions",
            ported(get(reads::section_for_students)),
        )
        .route(
            "/api/v1/sections/{id}/students/submissions.json",
            ported(get(reads::section_for_students)),
        )
        // --- submissions_api: gradeable_students (66 reqs) ---
        .route(
            "/api/v1/courses/{course_id}/assignments/gradeable_students",
            ported(get(reads::multiple_gradeable_students)),
        )
        .route(
            "/api/v1/courses/{course_id}/assignments/gradeable_students.json",
            ported(get(reads::multiple_gradeable_students)),
        )
        .route(
            "/api/v1/courses/{course_id}/assignments/{assignment_id}/gradeable_students",
            ported(get(reads::gradeable_students)),
        )
        .route(
            "/api/v1/courses/{course_id}/assignments/{assignment_id}/gradeable_students.json",
            ported(get(reads::gradeable_students)),
        )
        // --- submissions_api: submission_summary (24 reqs) ---
        .route(
            "/api/v1/courses/{course_id}/assignments/{assignment_id}/submission_summary",
            ported(get(reads::course_submission_summary)),
        )
        .route(
            "/api/v1/courses/{course_id}/assignments/{assignment_id}/submission_summary.json",
            ported(get(reads::course_submission_summary)),
        )
        .route(
            "/api/v1/sections/{id}/assignments/{assignment_id}/submission_summary",
            ported(get(reads::section_submission_summary)),
        )
        .route(
            "/api/v1/sections/{id}/assignments/{assignment_id}/submission_summary.json",
            ported(get(reads::section_submission_summary)),
        )
        // --- submissions_api: index & submissions#create ---
        .route(
            "/api/v1/courses/{course_id}/assignments/{assignment_id}/submissions",
            ported(get(reads::course_index).post(updates::course_api_create)),
        )
        .route(
            "/api/v1/courses/{course_id}/assignments/{assignment_id}/submissions.json",
            ported(get(reads::course_index).post(updates::course_api_create)),
        )
        .route(
            "/api/v1/sections/{id}/assignments/{assignment_id}/submissions",
            ported(get(reads::section_index).post(updates::section_api_create)),
        )
        .route(
            "/api/v1/sections/{id}/assignments/{assignment_id}/submissions.json",
            ported(get(reads::section_index).post(updates::section_api_create)),
        )
        // --- submissions_api: bulk_update ---
        .route(
            "/api/v1/courses/{course_id}/submissions/update_grades",
            ported(post(files_and_comments::course_bulk_update)),
        )
        .route(
            "/api/v1/courses/{course_id}/submissions/update_grades.json",
            ported(post(files_and_comments::course_bulk_update)),
        )
        .route(
            "/api/v1/sections/{id}/submissions/update_grades",
            ported(post(files_and_comments::section_bulk_update)),
        )
        .route(
            "/api/v1/sections/{id}/submissions/update_grades.json",
            ported(post(files_and_comments::section_bulk_update)),
        )
        .route(
            "/api/v1/courses/{course_id}/assignments/{assignment_id}/submissions/update_grades",
            ported(post(files_and_comments::course_asg_bulk_update)),
        )
        .route(
            "/api/v1/courses/{course_id}/assignments/{assignment_id}/submissions/update_grades.json",
            ported(post(files_and_comments::course_asg_bulk_update)),
        )
        .route(
            "/api/v1/sections/{id}/assignments/{assignment_id}/submissions/update_grades",
            ported(post(files_and_comments::section_asg_bulk_update)),
        )
        .route(
            "/api/v1/sections/{id}/assignments/{assignment_id}/submissions/update_grades.json",
            ported(post(files_and_comments::section_asg_bulk_update)),
        )
        // --- submissions_api: show & update ---
        .route(
            "/api/v1/courses/{course_id}/assignments/{assignment_id}/submissions/{user_id}",
            ported(get(reads::course_show).put(updates::course_api_update)),
        )
        .route(
            "/api/v1/courses/{course_id}/assignments/{assignment_id}/submissions/{user_id}/",
            ported(get(reads::course_show).put(updates::course_api_update)),
        )
        .route(
            "/api/v1/sections/{id}/assignments/{assignment_id}/submissions/{user_id}",
            ported(get(reads::section_show).put(updates::section_api_update)),
        )
        .route(
            "/api/v1/sections/{id}/assignments/{assignment_id}/submissions/{user_id}/",
            ported(get(reads::section_show).put(updates::section_api_update)),
        )
        // --- submissions_api: anonymous show & update ---
        .route(
            "/api/v1/courses/{course_id}/assignments/{assignment_id}/anonymous_submissions/{anonymous_id}",
            ported(get(reads::course_show_anonymous).put(updates::course_api_update_anonymous)),
        )
        .route(
            "/api/v1/sections/{id}/assignments/{assignment_id}/anonymous_submissions/{anonymous_id}",
            ported(get(reads::section_show_anonymous).put(updates::section_api_update_anonymous)),
        )
        // --- submissions_api: create_file ---
        .route(
            "/api/v1/courses/{course_id}/assignments/{assignment_id}/submissions/{user_id}/files",
            ported(post(files_and_comments::course_create_file)),
        )
        .route(
            "/api/v1/sections/{id}/assignments/{assignment_id}/submissions/{user_id}/files",
            ported(post(files_and_comments::section_create_file)),
        )
        // --- submissions_api: read-state endpoints ---
        .route(
            "/api/v1/courses/{course_id}/assignments/{assignment_id}/submissions/{user_id}/read",
            ported(
                put(read_state::course_mark_read).delete(read_state::course_mark_unread),
            ),
        )
        .route(
            "/api/v1/courses/{course_id}/assignments/{assignment_id}/submissions/{user_id}/read.json",
            ported(
                put(read_state::course_mark_read).delete(read_state::course_mark_unread),
            ),
        )
        .route(
            "/api/v1/sections/{id}/assignments/{assignment_id}/submissions/{user_id}/read",
            ported(
                put(read_state::section_mark_read).delete(read_state::section_mark_unread),
            ),
        )
        .route(
            "/api/v1/sections/{id}/assignments/{assignment_id}/submissions/{user_id}/read.json",
            ported(
                put(read_state::section_mark_read).delete(read_state::section_mark_unread),
            ),
        )
        .route(
            "/api/v1/courses/{course_id}/assignments/{assignment_id}/submissions/{user_id}/read/{item}",
            ported(put(read_state::course_mark_item_read).post(read_state::course_mark_item_read_override)),
        )
        .route(
            "/api/v1/sections/{id}/assignments/{assignment_id}/submissions/{user_id}/read/{item}",
            ported(put(read_state::section_mark_item_read).post(read_state::section_mark_item_read_override)),
        )
        .route(
            "/api/v1/courses/{course_id}/submissions/bulk_mark_read",
            ported(put(read_state::course_bulk_mark_read)),
        )
        .route(
            "/api/v1/courses/{course_id}/submissions/bulk_mark_read.json",
            ported(put(read_state::course_bulk_mark_read)),
        )
        .route(
            "/api/v1/sections/{id}/submissions/bulk_mark_read",
            ported(put(read_state::section_bulk_mark_read)),
        )
        .route(
            "/api/v1/sections/{id}/submissions/bulk_mark_read.json",
            ported(put(read_state::section_bulk_mark_read)),
        )
        .route(
            "/api/v1/courses/{course_id}/submissions/{user_id}/clear_unread",
            ported(put(read_state::course_clear_unread)),
        )
        .route(
            "/api/v1/courses/{course_id}/submissions/{user_id}/clear_unread.json",
            ported(put(read_state::course_clear_unread)),
        )
        .route(
            "/api/v1/sections/{id}/submissions/{user_id}/clear_unread",
            ported(put(read_state::section_clear_unread)),
        )
        .route(
            "/api/v1/sections/{id}/submissions/{user_id}/clear_unread.json",
            ported(put(read_state::section_clear_unread)),
        )
        .route(
            "/api/v1/courses/{course_id}/assignments/{assignment_id}/submissions/{user_id}/document_annotations/read",
            ported(
                get(read_state::course_doc_annotations_read_state)
                    .put(read_state::course_mark_doc_annotations_read),
            ),
        )
        .route(
            "/api/v1/sections/{id}/assignments/{assignment_id}/submissions/{user_id}/document_annotations/read",
            ported(
                get(read_state::section_doc_annotations_read_state)
                    .put(read_state::section_mark_doc_annotations_read),
            ),
        )
        .route(
            "/api/v1/courses/{course_id}/assignments/{assignment_id}/submissions/{user_id}/rubric_assessments/read",
            ported(
                get(read_state::course_rubric_read_state).put(read_state::course_mark_rubric_read),
            ),
        )
        .route(
            "/api/v1/sections/{id}/assignments/{assignment_id}/submissions/{user_id}/rubric_assessments/read",
            ported(
                get(read_state::section_rubric_read_state).put(read_state::section_mark_rubric_read),
            ),
        )
        .route(
            "/api/v1/courses/{course_id}/assignments/{assignment_id}/submissions/{user_id}/rubric_comments/read",
            ported(
                get(read_state::course_rubric_read_state).put(read_state::course_mark_rubric_read),
            ),
        )
        .route(
            "/api/v1/sections/{id}/assignments/{assignment_id}/submissions/{user_id}/rubric_comments/read",
            ported(
                get(read_state::section_rubric_read_state).put(read_state::section_mark_rubric_read),
            ),
        )
        // --- peer_reviews_api ---
        .route(
            "/api/v1/courses/{course_id}/assignments/{assignment_id}/peer_reviews",
            ported(get(peer_reviews::course_index)),
        )
        .route(
            "/api/v1/courses/{course_id}/assignments/{assignment_id}/peer_reviews.json",
            ported(get(peer_reviews::course_index)),
        )
        .route(
            "/api/v1/sections/{id}/assignments/{assignment_id}/peer_reviews",
            ported(get(peer_reviews::section_index)),
        )
        .route(
            "/api/v1/sections/{id}/assignments/{assignment_id}/peer_reviews.json",
            ported(get(peer_reviews::section_index)),
        )
        .route(
            "/api/v1/courses/{course_id}/assignments/{assignment_id}/submissions/{user_id}/peer_reviews",
            ported(
                get(peer_reviews::course_submission_index)
                    .post(peer_reviews::course_create)
                    .delete(peer_reviews::course_destroy),
            ),
        )
        .route(
            "/api/v1/courses/{course_id}/assignments/{assignment_id}/submissions/{user_id}/peer_reviews.json",
            ported(
                get(peer_reviews::course_submission_index)
                    .post(peer_reviews::course_create)
                    .delete(peer_reviews::course_destroy),
            ),
        )
        .route(
            "/api/v1/sections/{id}/assignments/{assignment_id}/submissions/{user_id}/peer_reviews",
            ported(
                get(peer_reviews::section_submission_index)
                    .post(peer_reviews::section_create)
                    .delete(peer_reviews::section_destroy),
            ),
        )
        .route(
            "/api/v1/sections/{id}/assignments/{assignment_id}/submissions/{user_id}/peer_reviews.json",
            ported(
                get(peer_reviews::section_submission_index)
                    .post(peer_reviews::section_create)
                    .delete(peer_reviews::section_destroy),
            ),
        )
        .route(
            "/api/v1/courses/{course_id}/assignments/{assignment_id}/allocate",
            ported(post(peer_reviews::allocate)),
        )
        .route(
            "/api/v1/courses/{course_id}/assignments/{assignment_id}/allocate.json",
            ported(post(peer_reviews::allocate)),
        )
        // --- submission_comments_api & submission_comments ---
        .route(
            "/api/v1/courses/{course_id}/assignments/{assignment_id}/submissions/{user_id}/comments/files",
            ported(post(files_and_comments::comment_create_file)),
        )
        .route(
            "/api/v1/courses/{course_id}/assignments/{assignment_id}/submissions/{user_id}/comments/{id}",
            ported(
                put(files_and_comments::comment_api_update)
                    .delete(files_and_comments::comment_api_destroy),
            ),
        )
        .route(
            "/api/v1/courses/{course_id}/assignments/{assignment_id}/submissions/{user_id}/annotation_notification",
            ported(post(files_and_comments::annotation_notification)),
        )
        .route(
            "/api/v1/courses/{course_id}/assignments/{assignment_id}/submissions/{user_id}/annotation_notification.json",
            ported(post(files_and_comments::annotation_notification)),
        )
        .route(
            "/submission_comments/{id}",
            ported(
                patch(files_and_comments::web_comment_update)
                    .put(files_and_comments::web_comment_update)
                    .delete(files_and_comments::web_comment_destroy)
                    .post(files_and_comments::web_comment_post_override),
            ),
        )
        // --- web submissions actions (index, create, preview show, update, redo, turnitin resubmit) ---
        .route(
            "/courses/{course_id}/assignments/{assignment_id}/submissions",
            ported(get(files_and_comments::web_submissions_index).post(updates::web_create)),
        )
        .route(
            "/courses/{course_id}/assignments/{assignment_id}/submissions.json",
            ported(get(files_and_comments::web_submissions_index)),
        )
        .route(
            "/courses/{course_id}/assignments/{assignment_id}/submissions/{submission_id}",
            ported(
                get(previews::preview_show)
                    .put(updates::web_update)
                    .patch(updates::web_update)
                    .post(updates::web_update_override)
                    // submissions#destroy: no such action
                    .delete(super::chrome::routing_not_found_route),
            ),
        )
        // submissions#edit: no such action
        .route(
            "/courses/{course_id}/assignments/{assignment_id}/submissions/{id}/edit",
            ported(get(super::chrome::routing_not_found_route)),
        )
        .route(
            "/courses/{course_id}/assignments/{assignment_id}/anonymous_submissions/{anonymous_id}",
            ported(
                get(previews::anonymous_preview_show)
                    .put(audit_and_aliases::anonymous_web_update)
                    .patch(audit_and_aliases::anonymous_web_update)
                    .post(audit_and_aliases::anonymous_web_update_override),
            ),
        )
        .route(
            "/courses/{course_id}/assignments/{assignment_id}/anonymous_submissions/{anonymous_id}/reassign",
            ported(
                put(audit_and_aliases::anonymous_web_redo)
                    .post(audit_and_aliases::anonymous_web_redo_override),
            ),
        )
        .route(
            "/courses/{course_id}/assignments/{assignment_id}/submissions/{submission_id}/reassign",
            ported(put(files_and_comments::web_redo_submission).post(files_and_comments::web_redo_submission_override)),
        )
        .route(
            "/courses/{course_id}/assignments/{assignment_id}/submissions/{submission_id}/turnitin/resubmit",
            ported(post(files_and_comments::web_resubmit_to_turnitin)),
        )
        .route(
            "/courses/{course_id}/assignments/{assignment_id}/submissions/{submission_id}/vericite/resubmit",
            ported(post(plagiarism::sub_resubmit_vericite)),
        )
        .route(
            "/courses/{course_id}/assignments/{assignment_id}/submissions/{submission_id}/originality_report/{asset_string}",
            ported(get(plagiarism::sub_originality_report)),
        )
        .route(
            "/courses/{course_id}/assignments/{assignment_id}/submissions/{submission_id}/turnitin/{asset_string}",
            ported(get(plagiarism::sub_turnitin_report)),
        )
        .route(
            "/courses/{course_id}/assignments/{assignment_id}/submissions/{submission_id}/vericite/{asset_string}",
            ported(get(plagiarism::sub_vericite_report)),
        )
        .route(
            "/courses/{course_id}/assignments/{assignment_id}/anonymous_submissions/{anonymous_id}/originality_report/{asset_string}",
            ported(get(plagiarism::anon_originality_report)),
        )
        .route(
            "/courses/{course_id}/assignments/{assignment_id}/anonymous_submissions/{anonymous_id}/turnitin/{asset_string}",
            ported(get(plagiarism::anon_turnitin_report)),
        )
        .route(
            "/courses/{course_id}/assignments/{assignment_id}/anonymous_submissions/{anonymous_id}/vericite/{asset_string}",
            ported(get(plagiarism::anon_vericite_report)),
        )
        .route(
            "/courses/{course_id}/assignments/{assignment_id}/anonymous_submissions/{anonymous_id}/turnitin/resubmit",
            ported(post(plagiarism::anon_resubmit_turnitin)),
        )
        .route(
            "/courses/{course_id}/assignments/{assignment_id}/anonymous_submissions/{anonymous_id}/vericite/resubmit",
            ported(post(plagiarism::anon_resubmit_vericite)),
        )
        .route(
            "/courses/{course_id}/assignments/{assignment_id}/submissions/{submission_id}/audit_events",
            ported(get(audit_and_aliases::audit_events)),
        )
        .route(
            "/courses/{course_id}/submissions",
            ported(
                get(audit_and_aliases::course_submissions_index)
                    .post(audit_and_aliases::course_submissions_create),
            ),
        )
        .route(
            "/courses/{course_id}/submissions/{id}",
            ported(
                get(audit_and_aliases::course_submissions_show)
                    .put(audit_and_aliases::course_submissions_update)
                    .patch(audit_and_aliases::course_submissions_update)
                    .post(audit_and_aliases::course_submissions_update_override)
                    .delete(super::chrome::routing_not_found_route),
            ),
        )
        .route("/courses/{course_id}/submissions/{id}/edit", ported(get(super::chrome::routing_not_found_route)))
        .route(
            "/accounts/{account_id}/submissions",
            ported(
                get(audit_and_aliases::account_submissions_index)
                    .post(audit_and_aliases::account_submissions_create),
            ),
        )
        .route(
            "/accounts/{account_id}/submissions/{id}",
            ported(
                get(audit_and_aliases::account_submissions_show)
                    .put(audit_and_aliases::account_submissions_update)
                    .patch(audit_and_aliases::account_submissions_update)
                    .delete(super::chrome::routing_not_found_route),
            ),
        )
        .route("/accounts/{account_id}/submissions/{id}/edit", ported(get(super::chrome::routing_not_found_route)))
        .route(
            "/submissions/{submission_id}/comments",
            ported(get(comments_pdf::index_pdf)),
        )
        .route(
            "/submissions/{submission_id}/docviewer_audit_events",
            ported(post(docviewer_audit::create)),
        )
        .route(
            "/submissions/{submission_id}/docviewer_audit_events.json",
            ported(post(docviewer_audit::create)),
        )
        // --- what_if_grades_api ---
        .route(
            "/api/v1/submissions/{id}/what_if_grades",
            ported(put(what_if::update)),
        )
        .route(
            "/api/v1/submissions/{id}/what_if_grades.json",
            ported(put(what_if::update)),
        )
        .route(
            "/api/v1/courses/{course_id}/what_if_grades/reset",
            ported(put(what_if::reset_for_student_course)),
        )
        .route(
            "/api/v1/courses/{course_id}/what_if_grades/reset.json",
            ported(put(what_if::reset_for_student_course)),
        )
        // SupportHelpers controllers (site admin fixers)
        .route("/api/v1/support_helpers/turnitin/md5", ported(get(support_helpers::tii_md5)))
        .route("/api/v1/support_helpers/turnitin/error2305", ported(get(support_helpers::tii_error2305)))
        .route("/api/v1/support_helpers/turnitin/shard", ported(get(support_helpers::tii_shard)))
        .route("/api/v1/support_helpers/turnitin/pending", ported(get(support_helpers::tii_pending)))
        .route("/api/v1/support_helpers/turnitin/expired", ported(get(support_helpers::tii_expired)))
        .route("/api/v1/support_helpers/turnitin/assignment", ported(get(support_helpers::tii_assignment)))
        .route(
            "/api/v1/support_helpers/turnitin/refresh_lti_attachment",
            ported(get(support_helpers::tii_lti_attachment)),
        )
        .route(
            "/api/v1/support_helpers/submission_lifecycle_manage/course",
            ported(get(support_helpers::slm_course)),
        )
        .route(
            "/api/v1/support_helpers/plagiarism_platform/add_service",
            ported(get(support_helpers::plagiarism_add_service)),
        )
        .route(
            "/api/v1/support_helpers/plagiarism_platform/resubmit_for_assignment/{assignment_id}",
            ported(get(support_helpers::plagiarism_resubmit)),
        )
}

// ---------------------------------------------------------------------------
// Shared context, policy, and visibility helpers
// ---------------------------------------------------------------------------

pub(crate) struct CourseOrSection {
    pub course: db::Course,
    pub section_id: Option<i64>,
}

impl CourseOrSection {
    pub fn context_prefix(&self) -> String {
        if let Some(sid) = self.section_id {
            format!("/api/v1/sections/{sid}")
        } else {
            format!("/api/v1/courses/{}", self.course.id)
        }
    }
}

pub(crate) async fn resolve_course_or_section(
    call: &Call,
    raw_course: Option<&str>,
    raw_section: Option<&str>,
) -> Result<Result<CourseOrSection, axum::response::Response>, Fallback> {
    let pool = call.ctx.app.db.default_pool();
    if let Some(sec_raw) = raw_section {
        let clean = strip_json_suffix(sec_raw).trim();
        let sec = if let Some(sis) = clean.strip_prefix("sis_section_id:") {
            let Some(sec) = sdb::section_by_sis_source_id(
                pool,
                call.ctx.domain_root_account.id,
                sis,
            )
            .await?
            else {
                return Ok(Err(call.error(ApiError::NotFound)));
            };
            sec
        } else {
            let sid = parse_local_id(sec_raw)?;
            let Some(sec) = sdb::section_by_id(pool, sid).await? else {
                return Ok(Err(call.error(ApiError::NotFound)));
            };
            sec
        };
        let course_id_str = sec.course_id.to_string();
        let course = match find_course(call, &course_id_str).await? {
            Ok(c) => c,
            Err(r) => return Ok(Err(r)),
        };
        Ok(Ok(CourseOrSection {
            course,
            section_id: Some(sec.id),
        }))
    } else if let Some(cid_raw) = raw_course {
        let sis_id;
        let cid_raw = match strip_json_suffix(cid_raw).strip_prefix("sis_course_id:") {
            Some(sis) => {
                // `api_find(Course, "sis_course_id:...")` within the domain root account
                let root = call.ctx.domain_root_account.id;
                let pool = call.ctx.app.db.default_pool();
                let Some(c) = canvas_db::audit_rows::find_course_by_sis(pool, "sis_source_id", sis, Some(root)).await?
                else {
                    return Ok(Err(call.error(ApiError::NotFound)));
                };
                sis_id = c.id.to_string();
                sis_id.as_str()
            }
            None => cid_raw,
        };
        let course = match find_course(call, cid_raw).await? {
            Ok(c) => c,
            Err(r) => return Ok(Err(r)),
        };
        Ok(Ok(CourseOrSection {
            course,
            section_id: None,
        }))
    } else {
        Ok(Err(call.error(ApiError::NotFound)))
    }
}

/// Strips an optional trailing `.json` format suffix from a final path segment.
pub(crate) fn strip_json_suffix(raw: &str) -> &str {
    raw.strip_suffix(".json").unwrap_or(raw)
}

/// Parses a numeric local-shard ID (bails to Rails on SIS/non-numeric or cross-shard IDs).
/// An id no row can have (`no_row`) parses to one that matches nothing.
pub(crate) fn parse_local_id(raw: &str) -> Result<i64, Fallback> {
    let raw = strip_json_suffix(raw);
    if let Some(g) = GlobalId::parse(raw) {
        return Ok(g.0);
    }
    if let Some(nr) = crate::api::find::no_row(raw) {
        return Ok(nr);
    }
    match crate::api::find::plain_id(raw)? {
        Some(id) => Ok(id),
        None => Ok(crate::api::find::NO_ROW),
    }
}

/// `api_find` with a `sis_user_id:` / `sis_login_id:` / `sis_integration_id:` id in
/// the domain root account: `None` when the id isn't one, `Some(None)` when nothing matches.
pub(crate) async fn sis_user_id(call: &Call, raw: &str) -> Result<Option<Option<i64>>, Fallback> {
    let raw = strip_json_suffix(raw);
    let Some((kind, value)) = raw.split_once(':') else {
        return Ok(None);
    };
    if !matches!(kind, "sis_user_id" | "sis_login_id" | "sis_integration_id") {
        return Ok(None);
    }
    let pool = call.ctx.app.db.default_pool();
    let root = call.ctx.domain_root_account.id;
    Ok(Some(canvas_db::accounts_rows::resolve_user_id_by_sis(pool, root, kind, value).await?))
}

/// Resolves `params[:user_id]` (`"self"` -> viewer, else local numeric ID).
pub(crate) fn parse_user_id_param(call: &Call, raw: &str) -> Result<i64, Fallback> {
    let raw = strip_json_suffix(raw);
    if raw == "self" {
        return Ok(call
            .ctx
            .login
            .as_ref()
            .map(|l| l.user.id)
            .unwrap_or(crate::api::find::NO_ROW));
    }
    parse_local_id(raw)
}

/// `Api.map_ids(student_ids, User, @domain_root_account, @current_user)`: `self` and numeric ids
/// in order, then the users the `sis_user_id:` / `sis_login_id:` / `sis_integration_id:` ids
/// match in the domain root account, deduplicated when there were any SIS ids.
pub(crate) async fn map_student_ids(call: &Call, raw_ids: &[String]) -> Result<Vec<i64>, Fallback> {
    let mut plain = Vec::new();
    let mut sis = Vec::new();
    for raw in raw_ids {
        match sis_user_id(call, raw).await? {
            Some(found) => sis.push(found),
            None => plain.push(raw.clone()),
        }
    }
    let mut out = parse_student_ids(call, &plain)?;
    if !sis.is_empty() {
        for id in sis.into_iter().flatten() {
            out.push(id);
        }
        let mut seen = std::collections::HashSet::new();
        out.retain(|id| seen.insert(*id));
    }
    Ok(out)
}

/// Maps `params[:student_ids]` (`self` -> viewer, `ID_REGEX` ids -> i64; bails on
/// other SIS-style ids). `sis_parse_id` skips anything else (`0~5`, `12abc`, `-1`).
pub(crate) fn parse_student_ids(call: &Call, raw_ids: &[String]) -> Result<Vec<i64>, Fallback> {
    let mut out = Vec::with_capacity(raw_ids.len());
    for raw in raw_ids {
        if raw == "self" {
            if let Some(uid) = call.ctx.login.as_ref().map(|l| l.user.id) {
                out.push(uid);
            }
        } else {
            let s = raw.trim_matches(|c| matches!(c, ' ' | '\t' | '\n' | '\x0b' | '\x0c' | '\r' | '\0'));
            if !s.is_empty() && s.len() <= 19 && s.bytes().all(|b| b.is_ascii_digit()) {
                if let Ok(id) = s.parse::<i64>() {
                    out.push(id);
                }
            }
        }
    }
    Ok(out)
}

pub(crate) fn value_to_boolean(raw: Option<&str>) -> bool {
    match raw.map(str::trim) {
        Some(s) => matches!(
            s.to_ascii_lowercase().as_str(),
            "1" | "true" | "t" | "yes" | "y" | "on"
        ),
        None => false,
    }
}

pub(crate) fn includes_param(params: &Params) -> Vec<String> {
    ruby_array(params, "include").unwrap_or_default()
}

pub(crate) fn has_str(list: &[String], name: &str) -> bool {
    list.iter().any(|s| s == name)
}

/// Policy loader with coursework + files facts for submission endpoints.
pub(crate) struct SubPerm<'a> {
    pub facts: Facts,
    flags: PolicyFlags<'a>,
    env: Env<'a>,
    pub now: chrono::NaiveDateTime,
}

impl<'a> SubPerm<'a> {
    pub async fn load(
        call: &'a Call,
        scope: &GroupScope,
        cw: &CourseworkScope,
        files: Option<&FilesScope>,
    ) -> Result<SubPerm<'a>, Fallback> {
        let app = &call.ctx.app;
        let pool = app.db.default_pool();
        let site_admin = crate::site_admin::id(&call.ctx).await?;
        let mut scope = scope.clone();
        scope
            .accounts
            .extend([AccountId(site_admin), AccountId(call.ctx.domain_root_account.id)]);
        let mut facts = load_groups(pool, &scope).await?;
        coursework_facts::load(pool, &mut facts, cw).await?;
        if let Some(fs) = files {
            facts.files = load_files(pool, fs).await?.files;
        }
        Ok(SubPerm {
            facts,
            flags: PolicyFlags::new(&app.flags),
            env: Env {
                pool,
                registry: &app.flags,
                site_admin_id: Some(site_admin),
                domain_root_account_id: Some(call.ctx.domain_root_account.id),
                local: app.test_mode,
            },
            now: call.ctx.clock.now_naive(),
        })
    }

    pub async fn ask<T>(&mut self, mut ask: impl FnMut(&Policy) -> T) -> Result<T, Fallback> {
        let (facts, now) = (&self.facts, self.now);
        Ok(self
            .flags
            .settle(&self.env, |features| ask(&Policy::new(facts, features, now)))
            .await?)
    }

    pub async fn course_feature_enabled(
        &self,
        course_id: i64,
        feature: &str,
    ) -> Result<bool, Fallback> {
        let Some(target) =
            canvas_flags::Target::load(&self.env, canvas_db::feature_flags::ContextRef::Course(course_id))
                .await?
        else {
            return Ok(false);
        };
        Ok(self.env.feature_enabled(&target, feature).await?)
    }

    pub async fn account_feature_enabled(
        &self,
        account_id: i64,
        feature: &str,
    ) -> Result<bool, Fallback> {
        let Some(target) =
            canvas_flags::Target::load(&self.env, canvas_db::feature_flags::ContextRef::Account(account_id))
                .await?
        else {
            return Ok(false);
        };
        Ok(self.env.feature_enabled(&target, feature).await?)
    }
}

pub(crate) fn sub_encryption_key(call: &Call) -> Result<&str, Fallback> {
    Ok(call.ctx.app.encryption_keys.current())
}

pub(crate) use crate::security_yml::jwt_encryption_key as sub_jwt_key;

/// Student enrollment scope filter matching `Course#student_enrollments`,
/// `Course#all_student_enrollments`, `Course#all_accepted_student_enrollments`, etc.
#[derive(Clone, Copy, Debug)]
pub(crate) enum StudentScopeKind {
    /// `student_enrollments` (`workflow_state NOT IN ('rejected', 'completed', 'deleted', 'inactive')`)
    Current,
    /// `all_student_enrollments` (`workflow_state <> 'deleted'`)
    All,
    /// `all_accepted_student_enrollments` with optional `inactive` / `completed` inclusion
    Accepted { include_inactive: bool, include_completed: bool },
}

/// Computes `Course#apply_enrollment_visibility(scope, viewer, section_ids)` in memory over
/// the course's non-deleted enrollments.
pub(crate) fn visible_student_enrollments<'a>(
    all_enrollments: &'a [CourseEnrollmentRow],
    viewer_id: i64,
    viewer_is_account_admin: bool,
    section_filter: Option<i64>,
    scope: StudentScopeKind,
) -> Vec<&'a CourseEnrollmentRow> {
    // 1. Determine viewer's visibility level in the course (`section_visibilities_for`).
    let viewer_enrolls: Vec<&CourseEnrollmentRow> = all_enrollments
        .iter()
        .filter(|e| {
            e.user_id == viewer_id
                && !matches!(e.workflow_state.as_str(), "deleted" | "rejected" | "inactive")
        })
        .collect();

    let visibility_limited = !viewer_enrolls.is_empty()
        && viewer_enrolls
            .iter()
            .all(|e| e.limit_privileges_to_course_section);

    let has_full_admin_enroll = viewer_enrolls.iter().any(|e| {
        matches!(
            e.kind.as_str(),
            "TeacherEnrollment" | "TaEnrollment" | "DesignerEnrollment"
        ) && !e.limit_privileges_to_course_section
            && matches!(e.workflow_state.as_str(), "active" | "invited" | "creation_pending" | "completed")
    });
    let is_full = !visibility_limited && (viewer_is_account_admin || has_full_admin_enroll);

    let admin_sections: HashSet<i64> = viewer_enrolls
        .iter()
        .filter(|e| {
            matches!(
                e.kind.as_str(),
                "TeacherEnrollment" | "TaEnrollment" | "DesignerEnrollment"
            ) && matches!(e.workflow_state.as_str(), "active" | "invited" | "creation_pending" | "completed")
        })
        .map(|e| e.course_section_id)
        .collect();

    let is_sections = visibility_limited && !admin_sections.is_empty();
    let has_student_view = viewer_enrolls
        .iter()
        .any(|e| e.kind == "StudentViewEnrollment");
    let non_admin_sections: HashSet<i64> = viewer_enrolls
        .iter()
        .filter(|e| e.limit_privileges_to_course_section)
        .map(|e| e.course_section_id)
        .collect();
    let any_unlimited = viewer_enrolls
        .iter()
        .any(|e| !e.limit_privileges_to_course_section);
    let only_observer = !is_full
        && !is_sections
        && !viewer_enrolls.is_empty()
        && viewer_enrolls
            .iter()
            .all(|e| e.kind == "ObserverEnrollment");
    let observed_ids: HashSet<i64> = viewer_enrolls
        .iter()
        .filter_map(|e| e.associated_user_id)
        .collect();

    let mut out = Vec::new();
    for e in all_enrollments {
        // Must be student enrollment type
        if !matches!(e.kind.as_str(), "StudentEnrollment" | "StudentViewEnrollment") {
            continue;
        }
        // Scope filter
        match scope {
            StudentScopeKind::Current => {
                if matches!(
                    e.workflow_state.as_str(),
                    "rejected" | "completed" | "deleted" | "inactive"
                ) {
                    continue;
                }
            }
            StudentScopeKind::All => {
                if e.workflow_state == "deleted" {
                    continue;
                }
            }
            StudentScopeKind::Accepted {
                include_inactive,
                include_completed,
            } => {
                if matches!(e.workflow_state.as_str(), "rejected" | "deleted") {
                    continue;
                }
                if !include_inactive && e.workflow_state == "inactive" {
                    continue;
                }
                if !include_completed && e.workflow_state == "completed" {
                    continue;
                }
                // `apply_enrollment_visibility` drops inactive/completed unless `:full` or `:sections`
                if include_inactive && !(is_full || is_sections) && e.workflow_state == "inactive" {
                    continue;
                }
                if include_completed && !(is_full || is_sections) && e.workflow_state == "completed"
                {
                    continue;
                }
            }
        }
        // Section route filter
        if let Some(sec_id) = section_filter {
            if e.course_section_id != sec_id {
                continue;
            }
        }
        // StudentViewEnrollment visibility
        if e.kind == "StudentViewEnrollment" && !(is_full || is_sections || has_student_view) {
            continue;
        }
        // Section-limited & observer visibility
        if is_full {
            out.push(e);
        } else if is_sections {
            if admin_sections.contains(&e.course_section_id) {
                out.push(e);
            }
        } else if only_observer {
            if e.user_id == viewer_id || observed_ids.contains(&e.user_id) {
                out.push(e);
            }
        } else if !any_unlimited && !non_admin_sections.is_empty() {
            if non_admin_sections.contains(&e.course_section_id) {
                out.push(e);
            }
        } else {
            out.push(e);
        }
    }
    out
}

pub(crate) fn unique_user_ids(enrollments: &[&CourseEnrollmentRow]) -> Vec<i64> {
    enrollments
        .iter()
        .map(|e| e.user_id)
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect()
}

/// Active observer enrollments in `course` for `viewer_id` -> distinct associated student IDs.
pub(crate) fn observer_student_ids(
    all_enrollments: &[CourseEnrollmentRow],
    viewer_id: i64,
) -> Vec<i64> {
    all_enrollments
        .iter()
        .filter(|e| {
            e.user_id == viewer_id
                && e.kind == "ObserverEnrollment"
                && e.workflow_state == "active"
        })
        .filter_map(|e| e.associated_user_id)
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect()
}

/// `Enrollment.state_by_date_rank_sql` ranking (lower is preferred: active > invited > completed > inactive > rest).
pub(crate) fn enrollment_state_rank(e: &CourseEnrollmentRow) -> u8 {
    match e.effective_state.as_deref().unwrap_or(e.workflow_state.as_str()) {
        "active" => 0,
        "invited" => 1,
        "creation_pending" => 2,
        "completed" => 3,
        "inactive" => 4,
        _ => 5,
    }
}

/// `Submissions::ShowHelper#get_user_considering_section`:
/// `students = @context.students_visible_to(@current_user, include: :priors)`
/// filtered to `@section` when section-scoped, then `api_find(students, user_id)`.
pub(crate) async fn get_user_considering_section(
    call: &Call,
    ctx: &CourseOrSection,
    raw_user_id: &str,
) -> Result<Result<i64, axum::response::Response>, Fallback> {
    let uid = match sis_user_id(call, raw_user_id).await? {
        Some(Some(uid)) => uid,
        Some(None) => return Ok(Err(call.error(ApiError::NotFound))),
        None => parse_user_id_param(call, raw_user_id)?,
    };
    let viewer = call
        .ctx
        .login
        .as_ref()
        .ok_or(Fallback::LOGIN_REQUIRED)?
        .user
        .id;
    let pool = call.ctx.app.db.default_pool();
    let all = sdb::course_enrollments(pool, ctx.course.id).await?;
    let gscope = GroupScope {
        users: vec![UserId(viewer)],
        courses: vec![CourseId(ctx.course.id)],
        ..GroupScope::default()
    };
    let mut perm = SubPerm::load(call, &gscope, &CourseworkScope::default(), None).await?;
    let (is_acct_admin, restricted) = perm
        .ask(|p| {
            let c = &p.facts.courses[&CourseId(ctx.course.id)];
            let acct = p.account(c.account);
            let me = Some(UserId(viewer));
            // `enrollment_visibility_level_for`: `:restricted` (no students)
            // without `read_roster` or an admin right on the course.
            let restricted = ![
                "read_roster",
                "read_as_admin",
                "view_all_grades",
                "manage_grades",
                "manage_students",
                "allow_course_admin_actions",
            ]
            .iter()
            .any(|r| p.grants(c, me, r));
            (p.grants(acct, me, "read_as_admin"), restricted)
        })
        .await?;
    // `:restricted` still sees the viewer and the users they observe.
    let observes = |e: &&CourseEnrollmentRow| {
        e.user_id == viewer
            && e.associated_user_id == Some(uid)
            && !matches!(e.workflow_state.as_str(), "deleted" | "rejected" | "inactive")
    };
    if restricted && uid != viewer && !all.iter().any(|e| observes(&e)) {
        return Ok(Err(call.error(ApiError::NotFound)));
    }
    let vis = visible_student_enrollments(
        &all,
        viewer,
        is_acct_admin,
        ctx.section_id,
        StudentScopeKind::All,
    );
    if !vis.iter().any(|e| e.user_id == uid) {
        return Ok(Err(call.error(ApiError::NotFound)));
    }
    Ok(Ok(uid))
}
