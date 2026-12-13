//! Shared `ApplicationController` `after_action :update_enrollment_last_activity_at`
//! (`Enrollment::RecentActivity#record_for_access`).
//!
//! Runs as an inner middleware layer around Rust-served routes:
//! - Before the route handler runs, inserts a per-request [`ActivitySlot`] into
//!   `req.extensions_mut()`.
//! - [`Ctx::build`](crate::ctx::Ctx::build) resolves the request's course
//!   `context_enrollment` (matching `ApplicationController#get_context`) and
//!   records it into that slot.
//! - After the handler returns, if the response was NOT proxied to Rails and
//!   its status is NOT 4xx/5xx, calls `canvas_db::recent_activity::record`.

use std::sync::{Arc, Mutex};

use axum::extract::{Request, State};
use axum::http::Method;
use axum::middleware::Next;
use axum::response::Response;
use canvas_db::recent_activity::{self, ContextEnrollment};

use crate::AppState;
use crate::ctx::Clock;
use crate::proxy::Proxied;

/// Per-request slot shared between [`layer`] and `Ctx::build`.
#[derive(Clone, Default)]
pub(crate) struct ActivitySlot(Arc<Mutex<Option<PendingActivity>>>);

impl ActivitySlot {
    pub(crate) fn set(&self, pending: PendingActivity) {
        if let Ok(mut guard) = self.0.lock() {
            *guard = Some(pending);
        }
    }

    /// The action never sets `@context_enrollment` (it skips `get_context`).
    pub(crate) fn clear(&self) {
        let _ = self.take();
    }

    pub(crate) fn take(&self) -> Option<PendingActivity> {
        self.0.lock().ok().and_then(|mut guard| guard.take())
    }
}

#[derive(Clone, Debug)]
pub(crate) struct PendingActivity {
    pub enrollment: ContextEnrollment,
    pub clock: Clock,
}

/// Which course-scoped resource a request URL resolves to for `get_context`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum CourseTarget {
    /// `params[:course_id]` (or `GET /courses/:id` HTML).
    Course(String),
    /// `params[:section_id]` on a controller with `before_action :get_course_from_section, :require_context`.
    Section(String),
}

pub async fn layer(State(app): State<AppState>, mut req: Request, next: Next) -> Response {
    let slot = ActivitySlot::default();
    req.extensions_mut().insert(slot.clone());
    let res = next.run(req).await;

    if res.extensions().get::<Proxied>().is_some() {
        return res;
    }
    let status = res.status();
    if status.is_client_error() || status.is_server_error() {
        return res;
    }
    if let Some(pending) = slot.take() {
        let now = pending.clock.now_naive();
        if let Err(e) = recent_activity::record(app.db.default_pool(), &pending.enrollment, now).await {
            tracing::warn!(
                enrollment_id = pending.enrollment.id,
                course_id = pending.enrollment.course_id,
                "recent_activity: {e}"
            );
        }
    }
    res
}

/// The `Course` `get_context` sets as `@context` for this request, if the
/// action keeps `update_enrollment_last_activity_at`.
pub(crate) async fn resolve_course_id(
    app: &AppState,
    method: &Method,
    path: &str,
    is_xhr: bool,
    root_account_id: i64,
) -> Result<Option<i64>, canvas_db::Error> {
    let Some(target) = course_context_target(method, path, is_xhr) else {
        return Ok(None);
    };
    let pool = app.db.default_pool();
    match target {
        CourseTarget::Course(raw) => recent_activity::resolve_active_course_id(pool, &raw, root_account_id).await,
        CourseTarget::Section(raw) => recent_activity::resolve_section_active_course_id(pool, &raw, root_account_id).await,
    }
}

/// Determines whether a request hits a Rails action that sets `@context` to a
/// `Course` and `@context_enrollment` to an `Enrollment` and does NOT skip
/// `after_action :update_enrollment_last_activity_at`.
pub(crate) fn course_context_target(
    method: &Method,
    path: &str,
    is_xhr: bool,
) -> Option<CourseTarget> {
    let trimmed = path.trim_end_matches('/');

    // MembershipServiceController#get_context also runs for LTI's
    // course endpoint. The group action has no course enrollment.
    if *method == Method::GET
        && let Some(id) = trimmed.strip_prefix("/api/lti/courses/").and_then(|p| p.strip_suffix("/membership_service"))
        && !id.is_empty() && !id.contains('/')
    {
        return Some(CourseTarget::Course(percent_decode(id)));
    }

    // ExternalToolsController#jwt_token also calls require_context.
    if let Some(id) = trimmed.strip_prefix("/api/lti/courses/").and_then(|p| p.strip_suffix("/jwt_token"))
        && !id.is_empty() && !id.contains('/') && matches!(*method, Method::GET | Method::HEAD)
    {
        return Some(CourseTarget::Course(percent_decode(id)));
    }

    // 1. `/api/v1/courses/{course_id}/...`
    if let Some(rest) = trimmed.strip_prefix("/api/v1/courses/") {
        let (raw_id, sub) = rest.split_once('/')?;
        if raw_id.is_empty() || sub.is_empty() {
            return None;
        }
        if is_excluded_api_course_subpath(method, sub) {
            return None;
        }
        return Some(CourseTarget::Course(percent_decode(raw_id)));
    }

    // 2. `/courses/{course_id}/...` or HTML `GET /courses/{id}`
    if let Some(rest) = trimmed.strip_prefix("/courses/") {
        if let Some((raw_id, sub)) = rest.split_once('/') {
            if raw_id.is_empty() || sub.is_empty() {
                return None;
            }
            if is_excluded_web_course_subpath(sub) {
                return None;
            }
            return Some(CourseTarget::Course(percent_decode(raw_id)));
        }
        // `CoursesController#show` HTML (non-XHR, non-.json) sets `@context_enrollment`;
        // `PUT`/`PATCH`/`DELETE /courses/:id` and XHR/JSON do not.
        if !matches!(*method, Method::GET | Method::HEAD) || is_xhr {
            return None;
        }
        return match crate::api::format::split(rest) {
            Ok((id, crate::api::format::Format::None | crate::api::format::Format::Html)) => {
                Some(CourseTarget::Course(percent_decode(id)))
            }
            _ => None,
        };
    }

    // 3. `/api/v1/sections/{section_id}/...` for controllers with
    //    `before_action :get_course_from_section, :require_context`.
    if let Some(rest) = trimmed.strip_prefix("/api/v1/sections/") {
        let (raw_id, sub) = rest.split_once('/')?;
        if raw_id.is_empty() || sub.is_empty() {
            return None;
        }
        if is_section_course_context_subpath(sub) {
            return Some(CourseTarget::Section(percent_decode(raw_id)));
        }
        return None;
    }

    None
}

fn strip_json_ext(s: &str) -> &str {
    s.strip_suffix(".json").unwrap_or(s)
}

fn is_excluded_api_course_subpath(method: &Method, sub: &str) -> bool {
    let sub = strip_json_ext(sub);
    let segs: Vec<&str> = sub.split('/').collect();
    match segs.as_slice() {
        // `CoursesController`: `skip_after_action :update_enrollment_last_activity_at`
        ["activity_stream", "summary"] | ["enrollment_invitation"] => true,
        // `CoursesController#update_settings` (PUT/PATCH) does not call `get_context`
        // (`GET` is `api_settings`, which DOES call `get_context`).
        ["settings"] if matches!(*method, Method::PUT | Method::PATCH) => true,
        // `CoursesController#new_quizzes_selection_update` does not call `get_context`
        ["quizzes"] if *method == Method::PUT => true,
        // `Quizzes::QuizAssignmentOverridesController`
        ["quizzes", "assignment_overrides"] | ["new_quizzes", "assignment_overrides"] => true,
        // `AssignmentOverridesController` uses `require_course` (no `@context_enrollment`)
        ["assignments", "overrides"]
        | ["assignments", _, "overrides"]
        | ["assignments", _, "overrides", _] => true,
        // `ProvisionalGradesController` / `AnonymousProvisionalGradesController` / `ModerationSetController`
        ["assignments", _, "provisional_grades", ..]
        | ["assignments", _, "anonymous_provisional_grades", ..]
        | ["assignments", _, "moderated_students", ..] => true,
        // `CoursePacing::{Section,StudentEnrollment,BulkStudentEnrollment}PacesApiController`
        ["sections", _, "pace"]
        | ["sections", _, "paces"]
        | ["student_enrollments", _, "pace"]
        | ["student_enrollments", _, "paces"]
        | ["bulk_student_enrollments", "student_bulk_pace_edit_view"] => true,
        // `LatePolicyController`, `MasterCourses::MasterTemplatesController`,
        // `DisablePostToSisApiController`, `WhatIfGradesApiController`
        ["late_policy"]
        | ["blueprint_templates", ..]
        | ["blueprint_subscriptions", ..]
        | ["disable_post_to_sis"]
        | ["what_if_grades", ..] => true,
        _ => false,
    }
}

fn is_excluded_web_course_subpath(sub: &str) -> bool {
    let sub = strip_json_ext(sub);
    let segs: Vec<&str> = sub.split('/').collect();
    matches!(
        segs.as_slice(),
        ["enrollment_invitation"]
            | ["activity_stream", "summary"]
            | ["blueprint_templates", ..]
            | ["blueprint_subscriptions", ..]
    )
}

/// Section subpaths whose Rails controller runs `before_action :get_course_from_section, :require_context`:
/// `EnrollmentsApiController`, `SubmissionsApiController`, `PeerReviewsApiController`.
fn is_section_course_context_subpath(sub: &str) -> bool {
    let sub = strip_json_ext(sub);
    let segs: Vec<&str> = sub.split('/').collect();
    matches!(
        segs.as_slice(),
        ["enrollments"]
            | ["students", "submissions"]
            | ["submissions", ..]
            | ["assignments", _, "submissions", ..]
            | ["assignments", _, "anonymous_submissions", ..]
            | ["assignments", _, "submission_summary"]
            | ["assignments", _, "peer_reviews", ..]
    )
}

pub(crate) fn percent_decode(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let (Some(hi), Some(lo)) = (hex_val(bytes[i + 1]), hex_val(bytes[i + 2])) {
                out.push((hi << 4) | lo);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8(out).unwrap_or_else(|_| s.to_string())
}

fn hex_val(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classifies_course_api_and_web_routes() {
        assert_eq!(
            course_context_target(&Method::GET, "/api/lti/courses/42/jwt_token", false),
            Some(CourseTarget::Course("42".into()))
        );
        assert_eq!(
            course_context_target(&Method::GET, "/api/v1/courses/42/enrollments", false),
            Some(CourseTarget::Course("42".into()))
        );
        assert_eq!(
            course_context_target(&Method::POST, "/api/v1/courses/42/ping", false),
            Some(CourseTarget::Course("42".into()))
        );
        assert_eq!(
            course_context_target(&Method::GET, "/api/v1/courses/42/settings", false),
            Some(CourseTarget::Course("42".into()))
        );
        assert_eq!(
            course_context_target(&Method::GET, "/api/v1/courses/sis_course_id%3ACS101/users", false),
            Some(CourseTarget::Course("sis_course_id:CS101".into()))
        );
        assert_eq!(
            course_context_target(&Method::GET, "/courses/42/users", false),
            Some(CourseTarget::Course("42".into()))
        );
        assert_eq!(
            course_context_target(&Method::GET, "/courses/42", false),
            Some(CourseTarget::Course("42".into()))
        );
        assert_eq!(
            course_context_target(&Method::GET, "/courses/42", true),
            None
        );
        assert_eq!(
            course_context_target(&Method::GET, "/courses/42.json", false),
            None
        );
        assert_eq!(
            course_context_target(&Method::GET, "/courses/42.html", false),
            Some(CourseTarget::Course("42".into()))
        );
    }

    #[test]
    fn excludes_non_context_and_skipped_routes() {
        for (m, p) in [
            (Method::GET, "/api/v1/courses"),
            (Method::GET, "/api/v1/courses/42"),
            (Method::PUT, "/api/v1/courses/42"),
            (Method::DELETE, "/api/v1/courses/42"),
            (Method::GET, "/api/v1/accounts/1/courses/42"),
            (Method::PUT, "/api/v1/courses/42/settings"),
            (Method::PUT, "/api/v1/courses/42/settings.json"),
            (Method::PUT, "/api/v1/courses/42/quizzes"),
            (Method::GET, "/api/v1/courses/42/activity_stream/summary"),
            (Method::GET, "/api/v1/courses/42/activity_stream/summary.json"),
            (Method::POST, "/courses/42/enrollment_invitation"),
            (Method::GET, "/api/v1/courses/42/assignments/10/overrides"),
            (Method::POST, "/api/v1/courses/42/assignments/overrides"),
            (Method::GET, "/api/v1/courses/42/late_policy"),
            (Method::GET, "/api/v1/audit/course/courses/42"),
            (Method::GET, "/api/sis/courses/42/assignments"),
            (Method::GET, "/api/v1/accounts/1/features"),
            (Method::GET, "/api/v1/users/self/enrollments"),
            (Method::GET, "/api/v1/sections/7"),
            (Method::POST, "/api/v1/sections/7/crosslist/42"),
            (Method::GET, "/api/v1/sections/7/assignments/10/override"),
        ] {
            assert_eq!(course_context_target(&m, p, false), None, "{m} {p}");
        }
    }

    #[test]
    fn classifies_section_course_context_routes() {
        for p in [
            "/api/v1/sections/7/enrollments",
            "/api/v1/sections/7/enrollments.json",
            "/api/v1/sections/7/students/submissions",
            "/api/v1/sections/7/assignments/10/submissions",
            "/api/v1/sections/7/assignments/10/submissions/5",
            "/api/v1/sections/7/assignments/10/submission_summary",
            "/api/v1/sections/7/assignments/10/peer_reviews",
            "/api/v1/sections/7/submissions/bulk_mark_read",
        ] {
            assert_eq!(
                course_context_target(&Method::GET, p, false),
                Some(CourseTarget::Section("7".into())),
                "{p}"
            );
        }
    }
}
