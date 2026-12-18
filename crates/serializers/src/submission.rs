//! `Api::V1::Submission#submission_json`, `#submission_attempt_json`, and
//! `#submission_minimal_group_json` (`lib/api/v1/submission.rb`).

use std::collections::{HashMap, HashSet};

use canvas_db::serializer_assignment_rows as adb;
use chrono::NaiveDateTime;
use canvas_policy::ids::{AccountId, CourseId, UserId};
use serde_json::{Map, Value, json};

use crate::assignment::{AssignmentArgs, AssignmentView, api_user_content};
use crate::avatar::cgi_escape;
use crate::course::CourseArgs;
use crate::user::UserArgs;
use crate::{Json, ProjectionError, opt, time};

const SUBMISSION_JSON_FIELDS: &[&str] = &[
    "id",
    "user_id",
    "url",
    "score",
    "grade",
    "excused",
    "attempt",
    "submission_type",
    "submitted_at",
    "body",
    "assignment_id",
    "graded_at",
    "grade_matches_current_submission",
    "grader_id",
    "workflow_state",
    "late_policy_status",
    "points_deducted",
    "grading_period_id",
    "cached_due_date",
    "extra_attempts",
    "posted_at",
    "redo_request",
    "sticker",
    "custom_grade_status_id",
];

const SUBMISSION_JSON_METHODS: &[&str] = &["late", "missing", "seconds_late", "entered_grade", "entered_score"];

const EXTRA_INCLUDES: &[(&str, &str)] = &[
    ("submission_history", "submission_json submission_history"),
    ("provisional_grades", "submission_json provisional_grades"),
    ("has_postable_comments", "submission_json has_postable_comments"),
    ("submission_comments", "submission_json submission_comments"),
    ("submission_html_comments", "submission_json submission_html_comments"),
    ("rubric_assessment", "submission_json rubric_assessment"),
    ("full_rubric_assessment", "submission_json full_rubric_assessment"),
    ("read_state", "submission_json read_state"),
    ("webhook_info", "submission_json webhook_info"),
];

#[derive(Clone, Debug, Default)]
pub struct SubmissionArgs<'a> {
    pub submission: i64,
    pub assignment: i64,
    pub includes: &'a [String],
    pub response_fields: Option<&'a [String]>,
    pub exclude_response_fields: &'a [String],
    pub anonymize_user_id: bool,
}

/// Rows a route preloads (into `AssignmentRows::checkpoints`) to serialize discussion
/// checkpoint parents and `discussion_entries`. `None` there keeps those cases unported.
#[derive(Default)]
pub struct CheckpointRows {
    /// Parent submission ids for which `checkpoints_needs_grading?` is true.
    pub needs_grading: HashSet<i64>,
    /// `reply_to_entry` sub submission id -> `calculate_checkpoint_completion_time`.
    pub completion_times: HashMap<i64, Option<NaiveDateTime>>,
    /// Submission id -> `discussion_entry_api_json` of the user's entries.
    pub entries: HashMap<i64, Vec<Value>>,
    /// Remote submission id -> the entries a version-loaded attempt finds: its
    /// yaml `user_id` is shard-local, and Rails reads it relative to the login shard.
    pub history_entries: HashMap<i64, Vec<Value>>,
    /// Parent submission id -> `SubAssignmentSubmissionSerializer.serialize` result.
    pub sub_submissions: HashMap<i64, (bool, Vec<SubSubmission>)>,
}

pub struct SubSubmission {
    pub assignment_id: i64,
    pub submission_id: i64,
    pub sub_assignment_tag: Option<String>,
    pub published_grade: Option<String>,
    pub published_score: Option<f64>,
}

const SUB_ASSIGNMENT_SLICE: &[&str] = &[
    "seconds_late",
    "custom_grade_status_id",
    "late_policy_status",
    "late",
    "missing",
    "excused",
    "entered_grade",
    "entered_score",
    "grade",
    "score",
    "user_id",
    "grade_matches_current_submission",
    "submitted_at",
    "points_deducted",
];

fn has(list: &[String], name: &str) -> bool {
    list.iter().any(|s| s == name)
}

impl AssignmentView<'_> {
    /// `Api::V1::Submission#submission_json`.
    pub fn submission_json(&self, args: &SubmissionArgs) -> Json {
        for (inc, why) in EXTRA_INCLUDES {
            if has(args.includes, inc) {
                return Err(ProjectionError::Missing(why));
            }
        }
        let s = self.submission_row(args.submission);
        let a = self.assignment_row(args.assignment);
        let course_id = a.context_id;
        let has_i = |name: &str| has(args.includes, name);

        let mut hash = self.submission_attempt_json(s, a, args)?;

        // For quizzes, only return body if caller can read grade.
        if self.assignment_is_quiz(a) && !self.submission_user_can_read_grade(s, a) {
            hash.insert("body".into(), Value::Null);
        }

        if has_i("sub_assignment_submissions") && self.course_discussion_checkpoints_enabled(course_id) {
            let (has_active, subs) = self.sub_assignment_submissions_json(s, a, args)?;
            hash.insert("has_sub_assignment_submissions".into(), has_active.into());
            hash.insert("sub_assignment_submissions".into(), Value::Array(subs));
        }

        if has_i("peer_review_submissions")
            && self
                .view
                .p
                .feature_enabled(AccountId(self.course_account_id(course_id)), "peer_review_allocation_and_grading")
        {
            if a.peer_reviews && self.rows.peer_review_subs.contains_key(&a.id) && a.kind != "PeerReviewSubAssignment" {
                return Err(ProjectionError::Missing("submission_json peer_review_submissions"));
            }
            hash.insert("has_peer_review_submission".into(), false.into());
            hash.insert("peer_review_submission".into(), Value::Null);
        }

        if has_i("assignment") {
            let aj = self.assignment_json(&AssignmentArgs {
                assignment: a.id,
                ..AssignmentArgs::default()
            })?;
            hash.insert("assignment".into(), Value::Object(aj));
        }

        if has_i("course") {
            let course_inc = vec!["html_url".to_string()];
            let cj = self.view.course_json(&CourseArgs {
                course: s.course_id,
                includes: &course_inc,
                enrollments: None,
                prefer_friendly_name: true,
            })?;
            hash.insert("course".into(), Value::Object(cj));
        }

        if has_i("html_url") {
            let url = if self.assignment_anonymize_students(a) {
                let anon = s.anonymous_id.as_deref().unwrap_or("");
                format!(
                    "{}/courses/{}/gradebook/speed_grader?anonymous_id={}&assignment_id={}",
                    self.view.origin,
                    a.context_id,
                    cgi_escape(anon),
                    a.id
                )
            } else {
                format!(
                    "{}/courses/{}/assignments/{}/submissions/{}",
                    self.view.origin, s.course_id, a.id, s.user_id
                )
            };
            hash.insert("html_url".into(), Value::String(url));
        }

        if has_i("user") && self.can_read_submission_user_name(s, a) {
            let u_inc = vec!["avatar_url".to_string()];
            let uj = self.view.user_json(&UserArgs {
                user: s.user_id,
                includes: &u_inc,
                course: Some(s.course_id),
                enrollments: None,
                excludes: &[],
            })?;
            hash.insert("user".into(), Value::Object(uj));
        }

        if has_i("user_summary") && self.can_read_submission_user_name(s, a) {
            let uj = self.view.user_display_json(s.user_id, Some(a.context_id), &[])?;
            hash.insert("user".into(), Value::Object(uj));
        }

        if has_i("visibility") {
            let vis = self.assignment_visible_to_user(a, Some(s.user_id));
            hash.insert("assignment_visible".into(), vis.into());
        }

        if has_i("submission_status") {
            hash.insert("submission_status".into(), Value::String(self.submission_status(s, a)?.into()));
        }

        if has_i("grading_status") {
            hash.insert("grading_status".into(), opt(self.grading_status(s)));
        }

        if args.anonymize_user_id || self.course_account_membership_allows(course_id) {
            hash.insert("anonymous_id".into(), opt(s.anonymous_id.clone()));
        }

        Ok(hash)
    }

    /// The `sub_assignment_submissions` part of `submission_json`:
    /// `(has_sub_assignment_submissions, sub_assignment_submission_json list)`.
    pub(crate) fn sub_assignment_submissions_json(
        &self,
        s: &adb::Submission,
        a: &adb::Assignment,
        args: &SubmissionArgs,
    ) -> Result<(bool, Vec<Value>), ProjectionError> {
        if !a.has_sub_assignments {
            return Ok((false, vec![]));
        }
        let (has_active, subs) = self
            .rows
            .checkpoints
            .as_ref()
            .and_then(|cp| cp.sub_submissions.get(&s.id))
            .ok_or(ProjectionError::Missing("submission_json sub_assignment_submissions"))?;
        let mut out = Vec::with_capacity(subs.len());
        for sub in subs {
            let sa = self.assignment_row(sub.assignment_id);
            let ss = self.submission_row(sub.submission_id);
            let full = self.submission_attempt_json(ss, sa, args)?;
            let mut m = Map::new();
            for &k in SUB_ASSIGNMENT_SLICE {
                if let Some(v) = full.get(k) {
                    m.insert(k.into(), v.clone());
                }
            }
            m.insert("sub_assignment_tag".into(), opt(sub.sub_assignment_tag.clone()));
            m.insert("published_grade".into(), opt(sub.published_grade.clone()));
            m.insert("published_score".into(), opt(sub.published_score));
            out.push(Value::Object(m));
        }
        Ok((*has_active, out))
    }

    /// `Api::V1::Submission#submission_attempt_json`.
    /// `hash["turnitin_data"] = attempt.originality_data` when it is present and the viewer
    /// has `:view_turnitin_report`, for a submission without originality reports.
    fn legacy_originality_data(
        &self,
        s: &adb::Submission,
        a: &adb::Assignment,
        include_webhook_info: bool,
    ) -> Result<Option<Value>, ProjectionError> {
        const WHY: &str = "submission turnitin_data";
        // `Submission#submission_history` copies the current `originality_data` onto each
        // version model, so a version renders the current row's data and attempt.
        let cur = self.rows.submissions.get(&s.id).unwrap_or(s);
        if !include_webhook_info && !cur.turnitin_data.as_deref().is_some_and(|t| !t.trim().is_empty()) {
            return Ok(None);
        }
        let td = canvas_db::submissions_rows::parse_legacy_turnitin_data(cur.turnitin_data.as_deref())
            .map_err(|_| ProjectionError::Missing(WHY))?;
        if td.provider_vericite {
            return self.vericite_data(s, a, &td).map(|_| None);
        }
        if self.rows.submissions_with_originality_reports.contains(&s.id) {
            return Err(ProjectionError::Missing(WHY));
        }
        // A lookup can populate webhook metadata while submitting work.
        // Submission#originality_data drops it before testing presence.
        if td.entries.is_empty() && !include_webhook_info {
            return Ok(None);
        }
        if a.vericite_enabled || self.rows.assignments_with_tool_lookups.contains(&a.id) {
            return Err(ProjectionError::Missing(WHY));
        }
        if !self.can_view_report(s, "view_turnitin_report")? {
            return Ok(None);
        }
        // `view_report_url("turnitin", asset_key)`
        let (prefix, ident) = if self.assignment_anonymize_students(a) {
            ("anonymous_submissions", cur.anonymous_id.clone().unwrap_or_default())
        } else {
            ("submissions", cur.user_id.to_string())
        };
        let attempt = cur.attempt.map_or(String::new(), |n| n.to_string());
        let mut out = Map::new();
        for (key, val, needs_url) in td.entries {
            let mut v = crate::assignment::simple_val_to_json(val);
            if let (true, Value::Object(m)) = (needs_url, &mut v) {
                m.insert(
                    "view_report_url".into(),
                    Value::String(format!(
                        "/courses/{}/assignments/{}/{prefix}/{ident}/turnitin/{key}?attempt={attempt}",
                        a.context_id, a.id
                    )),
                );
            }
            out.insert(key, v);
        }
        if include_webhook_info {
            // `hash["turnitin_data"]["webhook_info"] = attempt.turnitin_data[:webhook_info]`
            out.insert(
                "webhook_info".into(),
                td.webhook_info.map_or(Value::Null, crate::assignment::simple_val_to_json),
            );
        }
        Ok(Some(Value::Object(out)))
    }

    /// A history entry shares the current originality data but its own
    /// posting and grading state governs report visibility.
    fn can_view_report(&self, s: &adb::Submission, right: &'static str) -> Result<bool, ProjectionError> {
        let fact = self.view.p.facts.coursework.submissions.get(&s.id)
            .ok_or(ProjectionError::Missing("submission report policy row"))?;
        let version = canvas_policy::coursework_facts::Submission {
            workflow_state: s.workflow_state.clone(),
            submission_type: s.submission_type.clone(),
            score: s.score,
            submitted_at: s.submitted_at,
            graded_at: s.graded_at,
            posted_at: s.posted_at,
            excused: s.excused.unwrap_or(false),
            grade_matches_current_submission: s.grade_matches_current_submission,
            grader_id: s.grader_id.map(UserId),
            grading_period_id: s.grading_period_id,
            ..fact.clone()
        };
        Ok(self.view.p.grants(&version, self.view.viewer.map(UserId), right))
    }

    /// `vericite_data` for a VeriCite submission: present when the assignment has VeriCite on.
    fn vericite_data(
        &self,
        s: &adb::Submission,
        a: &adb::Assignment,
        td: &canvas_db::submissions_rows::LegacyTurnitinData,
    ) -> Result<Option<Value>, ProjectionError> {
        // the turnitin side is refused without a non-vericite tool lookup
        if self.rows.assignments_with_tool_lookups.contains(&a.id)
            || self.rows.submissions_with_originality_reports.contains(&s.id)
        {
            return Err(ProjectionError::Missing("submission vericite_data"));
        }
        if !a.vericite_enabled || td.vericite.is_empty() {
            return Ok(None);
        }
        if !self.can_view_report(s, "view_vericite_report")? {
            return Ok(None);
        }
        let m: Map<String, Value> = td
            .vericite
            .iter()
            .map(|(k, v)| (k.clone(), crate::assignment::simple_val_to_json(v.clone())))
            .collect();
        Ok(Some(Value::Object(m)))
    }

    pub fn submission_attempt_json(
        &self,
        s: &adb::Submission,
        a: &adb::Assignment,
        args: &SubmissionArgs,
    ) -> Json {
        let course_id = a.context_id;
        let has_i = |name: &str| has(args.includes, name);

        // `checkpoints_needs_grading?` rewrites the in-memory attempt.
        let pending;
        let s = if a.has_sub_assignments && self.course_discussion_checkpoints_enabled(course_id) {
            let cp = self
                .rows
                .checkpoints
                .as_ref()
                .ok_or(ProjectionError::Missing("submission_attempt_json discussion checkpoints"))?;
            if cp.needs_grading.contains(&s.id) {
                let mut c = s.clone();
                c.workflow_state = "pending_review".into();
                if c.submission_type.is_none() {
                    c.submission_type = a.submission_types.clone();
                }
                pending = c;
                &pending
            } else {
                s
            }
        } else {
            s
        };

        let mut json_fields: Vec<&str> = SUBMISSION_JSON_FIELDS.to_vec();
        let mut json_methods: Vec<&str> = SUBMISSION_JSON_METHODS.to_vec();
        let mut other_fields: Vec<&str> = vec!["attachments", "discussion_entries", "proxy_submitter"];

        if let Some(rf) = args.response_fields {
            json_fields.retain(|f| rf.iter().any(|x| x == f));
            json_methods.retain(|f| rf.iter().any(|x| x == f));
            other_fields.retain(|f| rf.iter().any(|x| x == f));
        }
        if !args.exclude_response_fields.is_empty() {
            json_fields.retain(|f| !has(args.exclude_response_fields, f));
            json_methods.retain(|f| !has(args.exclude_response_fields, f));
            other_fields.retain(|f| !has(args.exclude_response_fields, f));
        }
        if args.anonymize_user_id {
            json_fields.retain(|f| *f != "user_id");
            json_fields.push("anonymous_id");
        }

        let can_read_grade = self.submission_user_can_read_grade(s, a);

        let mut hash = Map::new();
        for &f in &json_fields {
            if !can_read_grade && matches!(f, "score" | "grade") {
                continue;
            }
            let v = match f {
                "id" => s.id.into(),
                "user_id" => s.user_id.into(),
                "anonymous_id" => opt(s.anonymous_id.clone()),
                "url" => opt(s.url.clone()),
                "score" => opt(s.score),
                "grade" => opt(s.grade.clone()),
                "excused" => opt(s.excused),
                "attempt" => opt(s.attempt),
                "submission_type" => opt(s.submission_type.clone()),
                "submitted_at" => time(s.submitted_at),
                "body" => opt(s.body.clone()),
                // `attempt.assignment = assignment`
                "assignment_id" => a.id.into(),
                "graded_at" => time(s.graded_at),
                "grade_matches_current_submission" => opt(s.grade_matches_current_submission),
                "grader_id" => opt(s.grader_id),
                "workflow_state" => s.workflow_state.clone().into(),
                "late_policy_status" => opt(s.late_policy_status.clone()),
                "points_deducted" => opt(s.points_deducted),
                "grading_period_id" => opt(s.grading_period_id),
                "cached_due_date" => time(s.cached_due_date),
                "extra_attempts" => opt(s.extra_attempts),
                "posted_at" => time(s.posted_at),
                "redo_request" => s.redo_request.into(),
                "sticker" => opt(s.sticker.clone()),
                "custom_grade_status_id" => opt(s.custom_grade_status_id),
                _ => Value::Null,
            };
            hash.insert(f.into(), v);
        }

        let secs_late = self.submission_seconds_late(s, a)?;
        let is_late = self.submission_late(s, secs_late);
        let is_missing = self.submission_missing(s, a, secs_late);
        let entered_score = s.score.map(|sc| sc + s.points_deducted.unwrap_or(0.0));

        for &m in &json_methods {
            if !can_read_grade && matches!(m, "entered_grade" | "entered_score") {
                continue;
            }
            let v = match m {
                "late" => is_late.into(),
                "missing" => is_missing.into(),
                "seconds_late" => secs_late.into(),
                "entered_grade" => opt(self.submission_entered_grade(s, a, entered_score)?),
                "entered_score" => opt(entered_score),
                _ => Value::Null,
            };
            hash.insert(m.into(), v);
        }

        if let Some(Value::String(b)) = hash.get("body").cloned() {
            if !b.trim().is_empty() {
                let rewritten = match crate::pre_rendered(
                    &self.rows.base.user_content,
                    &format!("submission_{}_attempt_{:?}", s.id, s.attempt),
                    Some(&b),
                ) {
                    Some(r) => r?,
                    None => api_user_content(Some(&b), self.rows.has_brand_overrides)?,
                };
                hash.insert("body".into(), opt(rewritten));
            }
        }

        if has_i("group") {
            hash.insert("group".into(), self.submission_minimal_group_json(s, a));
        }

        if let Some(v) = hash.get_mut("grade_matches_current_submission") {
            *v = Value::Bool(*v != Value::Bool(false));
        }

        if !has(args.exclude_response_fields, "preview_url") && !self.assignment_anonymize_students(a) {
            // `quiz_submission_version || attempt.quiz_submission_version || attempt.version_number`
            let qs_version = match s.quiz_submission_id.and_then(|q| self.rows.quiz_submission_version.get(&q)) {
                Some(Err(_)) => return Err(ProjectionError::Missing("submission preview_url with quiz_submission_version")),
                Some(Ok(v)) => *v,
                None => None,
            };
            let version = qs_version
                .unwrap_or_else(|| self.rows.submission_versions.get(&s.id).copied().unwrap_or(0));
            let preview_url = format!(
                "{}/courses/{}/assignments/{}/submissions/{}?preview=1&version={version}",
                self.view.origin,
                canvas_core::id::GlobalId(course_id).to_param(),
                canvas_core::id::GlobalId(a.id).to_param(),
                s.user_id
            );
            hash.insert("preview_url".into(), Value::String(preview_url));
        }

        if let Some(media_id) = s.media_comment_id.as_deref().filter(|m| !m.trim().is_empty()) {
            hash.insert("media_comment".into(), self.media_comment_json(&format!("submission_{}", s.id), media_id, s.media_comment_type.as_deref())?);
        }

        if self.rows.submissions_with_originality_reports.contains(&s.id) {
            hash.insert("has_originality_report".into(), true.into());
        }

        if let Some(td) = self.legacy_originality_data(s, a, has_i("webhook_info"))? {
            hash.insert("turnitin_data".into(), td);
        }
        // `hash["vericite_data"]` (VeriCite keeps its data in `turnitin_data` with a provider)
        if let Some(cur) = self.rows.submissions.get(&s.id).filter(|c| c.turnitin_data.as_deref().is_some_and(|t| !t.trim().is_empty())) {
            let td = canvas_db::submissions_rows::parse_legacy_turnitin_data(cur.turnitin_data.as_deref())
                .map_err(|_| ProjectionError::Missing("submission vericite_data"))?;
            if td.provider_vericite {
                if let Some(v) = self.vericite_data(s, a, &td)? {
                    hash.insert("vericite_data".into(), v);
                }
            }
        }

        if other_fields.contains(&"attachments") {
            let has_atts = s.attachment_id.is_some()
                || s.attachment_ids.as_deref().is_some_and(|x| !x.trim().is_empty());
            if has_atts {
                return Err(ProjectionError::Missing("submission attachments"));
            }
        }

        if other_fields.contains(&"discussion_entries")
            && a.submission_types.as_deref().is_some_and(|t| t.contains("discussion_topic"))
            && self.rows.discussion_topics.contains_key(&a.id)
        {
            let entries = self
                .rows
                .checkpoints
                .as_ref()
                .and_then(|cp| {
                    // a version-loaded submission keeps its stored, shard-local id
                    let global = canvas_core::id::GlobalId(a.id).with_local(s.id);
                    if global == s.id { cp.entries.get(&s.id) } else { cp.history_entries.get(&global).or_else(|| cp.entries.get(&global)) }
                })
                .ok_or(ProjectionError::Missing("submission discussion_entries"))?;
            hash.insert("discussion_entries".into(), Value::Array(entries.clone()));
        }

        if other_fields.contains(&"proxy_submitter") && s.proxy_submitter_id.is_some() {
            let proxy = self.view.user(s.proxy_submitter_id.unwrap());
            let short = proxy.short_name.clone().or_else(|| proxy.name.clone());
            hash.insert("proxy_submitter".into(), opt(short));
            hash.insert("proxy_submitter_id".into(), s.proxy_submitter_id.unwrap().into());
        }

        if s.submission_type.as_deref() == Some("basic_lti_launch") {
            let ext_url = s.url.as_deref().map(uri_default_escape);
            if !has(args.exclude_response_fields, "external_tool_url") {
                hash.insert("external_tool_url".into(), opt(ext_url.clone()));
            }
            if json_fields.contains(&"url") {
                let mut qs = format!("assignment_id={}", a.id);
                if let Some(eu) = &ext_url {
                    qs.push_str("&url=");
                    qs.push_str(&cgi_escape(eu));
                }
                let retrieve = format!(
                    "{}/courses/{}/external_tools/retrieve?{qs}",
                    self.view.origin, course_id
                );
                hash.insert("url".into(), Value::String(retrieve));
            }
        }

        if has_i("student_entered_score") {
            hash.insert("student_entered_score".into(), opt(s.student_entered_score));
        }

        Ok(hash)
    }

    /// `Api#media_comment_json({ media_id:, media_type: }, location:)` (an asset string);
    /// a hash has no title, so `display_name` is nil.
    pub(crate) fn media_comment_json(&self, location: &str, media_id: &str, media_type: Option<&str>) -> Result<Value, ProjectionError> {
        let viewer = self.view.viewer.ok_or(ProjectionError::Missing("submission media_comment without a viewer"))?;
        let kind = crate::attachment::mime_class(media_type);
        let enc = |v: &str| cgi_escape(v);
        let location = self
            .view
            .p
            .feature_enabled(AccountId(self.view.domain_root), "file_association_access")
            .then(|| format!("&location={}", enc(location)))
            .unwrap_or_default();
        Ok(json!({
            "content-type": format!("{kind}/mp4"),
            "display_name": null,
            "media_id": media_id,
            "media_type": kind,
            "url": format!(
                "{}/users/{viewer}/media_download?entryId={}{location}&redirect=1&type=mp4",
                self.view.origin,
                enc(media_id)
            ),
        }))
    }

    fn submission_minimal_group_json(&self, s: &adb::Submission, a: &adb::Assignment) -> Value {
        if let Some(gid) = s.group_id {
            let name = self.rows.groups.get(&gid).and_then(|g| g.name.clone());
            json!({ "id": gid, "name": name })
        } else if let Some(cat_id) = a.group_category_id {
            if let Some((gid, name)) = self.rows.user_category_groups.get(&(s.user_id, cat_id)) {
                json!({ "id": gid, "name": name })
            } else {
                json!({ "id": null, "name": null })
            }
        } else {
            json!({ "id": null, "name": null })
        }
    }

    pub(crate) fn submission_user_can_read_grade(&self, s: &adb::Submission, a: &adb::Assignment) -> bool {
        let me = self.view.viewer.map(UserId);
        let c = &self.view.p.facts.courses[&CourseId(a.context_id)];
        if self.view.p.grants(c, me, "view_all_grades")
            || (a.workflow_state == "published" && self.view.p.grants(c, me, "manage_grades"))
        {
            return true;
        }
        if self.submission_hide_grade_from_student(s, a) {
            return false;
        }
        if self.view.viewer == Some(s.user_id) {
            return true;
        }
        self.view
            .p
            .facts
            .coursework
            .submissions
            .get(&s.id)
            .is_some_and(|ps| self.view.p.grants(ps, me, "read_grade"))
    }

    pub(crate) fn submission_hide_grade_from_student(&self, s: &adb::Submission, a: &adb::Assignment) -> bool {
        if self.assignment_post_manually(a) {
            s.posted_at.is_none()
        } else {
            let graded = s.excused == Some(true) || (s.score.is_some() && s.workflow_state == "graded");
            let needs_grading = s.submission_type.is_some()
                && (s.workflow_state == "pending_review"
                    || ((s.workflow_state == "submitted" || s.workflow_state == "graded")
                        && (s.score.is_none() || s.grade_matches_current_submission != Some(true))));
            let resubmitted = needs_grading && s.grade_matches_current_submission == Some(false);
            (graded || resubmitted) && s.posted_at.is_none()
        }
    }

    pub(crate) fn submission_eligible_for_score_statistics(&self, s: &adb::Submission, a: &adb::Assignment) -> bool {
        s.score.is_some() && !self.submission_hide_grade_from_student(s, a)
    }

    pub(crate) fn submission_attempts_left(&self, s: &adb::Submission, a: &adb::Assignment) -> Option<i32> {
        let allowed = a.allowed_attempts?;
        if allowed < 0 {
            return None;
        }
        let left = allowed + s.extra_attempts.unwrap_or(0) - s.attempt.unwrap_or(0);
        Some(left.max(0))
    }

    fn submission_seconds_late(&self, s: &adb::Submission, a: &adb::Assignment) -> Result<i64, ProjectionError> {
        if s.late_policy_status.as_deref() == Some("late") {
            return Ok(s.seconds_late_override.unwrap_or(0));
        }
        let Some(due) = s.cached_due_date else {
            return Ok(0);
        };
        let completion = if s.submission_type.as_deref() == Some("discussion_topic")
            && a.kind == "SubAssignment"
            && a.sub_assignment_tag.as_deref() == Some("reply_to_entry")
        {
            *self
                .rows
                .checkpoints
                .as_ref()
                .and_then(|cp| cp.completion_times.get(&s.id))
                .ok_or(ProjectionError::Missing("discussion checkpoint reply_to_entry seconds_late"))?
        } else {
            None
        };
        let mut t = s.submitted_at.unwrap_or_else(|| self.view.p.now());
        if s.submission_type.as_deref() == Some("online_quiz") || s.cached_quiz_lti {
            t -= chrono::TimeDelta::seconds(60);
        }
        if let Some(c) = completion {
            t = c;
        }
        if t <= due {
            return Ok(0);
        }
        Ok((t - due).num_seconds())
    }

    fn submission_late(&self, s: &adb::Submission, seconds_late: i64) -> bool {
        if s.excused == Some(true) || s.custom_grade_status_id.is_some() {
            return false;
        }
        if let Some(status) = s.late_policy_status.as_deref().filter(|x| !x.is_empty()) {
            return status == "late";
        }
        s.submitted_at.is_some() && seconds_late > 0
    }

    fn submission_missing(&self, s: &adb::Submission, a: &adb::Assignment, seconds_late: i64) -> bool {
        if s.excused == Some(true) || s.custom_grade_status_id.is_some() {
            return false;
        }
        if s.grader_id.is_some() && s.late_policy_status.is_none() {
            return false;
        }
        if let Some(status) = s.late_policy_status.as_deref().filter(|x| !x.is_empty()) {
            return status == "missing";
        }
        if s.submitted_at.is_some() || seconds_late <= 0 {
            return false;
        }
        s.cached_quiz_lti || self.assignment_is_quiz_lti(a) || assignment_expects_submission(a)
    }

    fn submission_entered_grade(
        &self,
        s: &adb::Submission,
        a: &adb::Assignment,
        entered_score: Option<f64>,
    ) -> Result<Option<String>, ProjectionError> {
        if s.score == entered_score {
            return Ok(s.grade.clone());
        }
        let gt = a.grading_type.as_deref().unwrap_or("points");
        if !matches!(gt, "points" | "percent" | "letter_grade" | "gpa_scale") {
            return Ok(s.grade.clone());
        }
        let Some(es) = entered_score else {
            return Ok(None);
        };
        match gt {
            "points" => Ok(Some(round_if_whole(es))),
            "percent" => {
                let pct = match a.points_possible {
                    Some(pp) if pp > 0.0 => ((es / pp) * 100.0 * 100.0).round() / 100.0,
                    _ => es,
                };
                Ok(Some(format!("{}%", round_if_whole(pct))))
            }
            "letter_grade" | "gpa_scale" => {
                let standard = a.grading_standard_id
                    .and_then(|id| self.rows.base.grading_standards.get(&id))
                    .or_else(|| self.view.course_default_grading_standard(a.context_id));
                let score = a.points_possible.filter(|pp| *pp > 0.0).map_or(es, |pp| es / pp * 100.0);
                crate::View::grade_on_standard(standard, score).map(Some)
            }
            _ => Ok(Some(round_if_whole(es))),
        }
    }

    fn can_read_submission_user_name(&self, s: &adb::Submission, a: &adb::Assignment) -> bool {
        let Some(viewer) = self.view.viewer else {
            return false;
        };
        if s.user_id != viewer
            && (self.assignment_anonymize_students(a) || assignment_new_quizzes_anonymous_participants(a))
        {
            return false;
        }
        !a.anonymous_peer_reviews
            || s.user_id == viewer
            || self.view.course_can(a.context_id, "view_all_grades")
    }

    fn submission_status(&self, s: &adb::Submission, a: &adb::Assignment) -> Result<&'static str, ProjectionError> {
        let needs_grading = s.submission_type.is_some()
            && (s.workflow_state == "pending_review"
                || ((s.workflow_state == "submitted" || s.workflow_state == "graded")
                    && (s.score.is_none() || s.grade_matches_current_submission != Some(true))));
        if needs_grading && s.grade_matches_current_submission == Some(false) {
            return Ok("resubmitted");
        }
        let secs = self.submission_seconds_late(s, a)?;
        if self.submission_missing(s, a, secs) {
            return Ok("missing");
        }
        if self.submission_late(s, secs) {
            return Ok("late");
        }
        if s.workflow_state == "submitted"
            || s.submission_type
                .as_deref()
                .is_some_and(|t| !t.is_empty() && t != "online_quiz")
        {
            return Ok("submitted");
        }
        // `submission_type == "online_quiz" && quiz_submission.completed?` (nil raises)
        if s.submission_type.as_deref() == Some("online_quiz") {
            let Some(qs) = s.quiz_submission_id else {
                return Err(ProjectionError::NilMethod("completed?"));
            };
            if self.rows.quiz_submissions_completed.contains(&qs) {
                return Ok("submitted");
            }
        }
        Ok("unsubmitted")
    }

    fn grading_status(&self, s: &adb::Submission) -> Option<&'static str> {
        if s.excused == Some(true) {
            return Some("excused");
        }
        if s.workflow_state == "pending_review" {
            return Some("needs_review");
        }
        let needs_grading = s.submission_type.is_some()
            && (s.workflow_state == "pending_review"
                || ((s.workflow_state == "submitted" || s.workflow_state == "graded")
                    && (s.score.is_none() || s.grade_matches_current_submission != Some(true))));
        if needs_grading {
            return Some("needs_grading");
        }
        if s.score.is_some() && s.workflow_state == "graded" {
            return Some("graded");
        }
        None
    }
}

pub(crate) fn assignment_expects_submission(a: &adb::Assignment) -> bool {
    let Some(st) = a.submission_types.as_deref() else {
        return false;
    };
    !st.trim().is_empty() && !matches!(st, "on_paper" | "external_tool" | "none" | "not_graded" | "wiki_page")
}

pub(crate) fn assignment_new_quizzes_anonymous_participants(a: &adb::Assignment) -> bool {
    let Some(raw) = a.settings.as_deref() else {
        return false;
    };
    let Ok(v) = serde_json::from_str::<Value>(raw) else {
        return false;
    };
    match v.get("new_quizzes").and_then(|nq| nq.get("anonymous_participants")) {
        Some(Value::Bool(b)) => *b,
        Some(Value::String(s)) => matches!(s.as_str(), "true" | "1" | "t"),
        Some(Value::Number(n)) => n.as_i64() == Some(1),
        _ => false,
    }
}

fn round_if_whole(v: f64) -> String {
    if v.fract() == 0.0 && v.is_finite() && v.abs() < 1e15 {
        format!("{}", v as i64)
    } else {
        format!("{v}")
    }
}

fn uri_default_escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || b"-_.!~*'();/?:@&=+$,#[]%".contains(&b) {
            out.push(b as char);
        } else {
            use std::fmt::Write as _;
            let _ = write!(out, "%{b:02X}");
        }
    }
    out
}
