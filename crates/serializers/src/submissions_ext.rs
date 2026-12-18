//! Extended serializers for the `submissions` route group:
//! - `full_submission_json` (extends `submission_json` with `submission_comments`,
//!   `submission_html_comments`, `has_postable_comments`, `attachments`,
//!   `rubric_assessment`, `full_rubric_assessment`, `submission_history`,
//!   and `read_state`)
//! - `submission_comment_json` (`lib/api/v1/submission_comment.rb`)
//! - `indexed_rubric_assessment_json` & `full_rubric_assessment_json_for_submissions`
//!   (`lib/api/v1/rubric_assessment.rb`)
//! - `assessment_request_json` (`lib/api/v1/assessment_request.rb`)
//! - `anonymous_user_display_json` (`lib/api/v1/user.rb`)

use std::collections::{BTreeSet, HashMap, HashSet};

use canvas_db::serializer_assignment_rows as adb;
use canvas_db::submissions_rows as sdb;
use canvas_policy::Policy;
use canvas_policy::facts::{CourseState, EnrollmentType};
use canvas_policy::files_facts::FilesScope;
use canvas_policy::ids::{AccountId, CourseId, UserId};
use serde_json::{Map, Value};

use crate::assignment::{AssignmentView, simple_val_to_json};
use crate::attachment::{
    AttachmentNeed, AttachmentOpts, AttachmentRows, AttachmentUrlOpts, attachment_json,
};
use crate::avatar::hmac_sha1_hex;
use crate::submission::SubmissionArgs;
use crate::{Json, ProjectionError, opt, time};

const DEFAULT_AVATAR_FALLBACK: &str = "/images/messages/avatar-50.png";

/// What a batch of extended submission / comment / peer-review serializers needs loaded.
#[derive(Clone, Debug, Default)]
pub struct SubmissionExtrasNeed {
    pub submissions: Vec<i64>,
    pub assignments: Vec<i64>,
    pub extra_comments: Vec<i64>,
    pub include_comments: bool,
    pub include_attachments: bool,
    pub include_canvadoc_id: bool,
    pub include_rubric_assessment: bool,
    pub include_full_rubric_assessment: bool,
    pub include_history: bool,
    pub include_read_state: bool,
    pub include_anonymous_identities: bool,
    pub viewer: Option<i64>,
}

/// Preloaded rows for `full_submission_json`, `submission_comment_json`,
/// `assessment_request_json`, and rubric assessments.
#[derive(Default)]
pub struct SubmissionExtrasRows {
    /// `submission_id` -> non-provisional comments ordered by `created_at, id`.
    pub comments_by_submission: HashMap<i64, Vec<sdb::SubmissionCommentRow>>,
    /// Standalone comments (e.g. for `submission_comments_api#update`/`destroy`).
    pub comments_by_id: HashMap<i64, sdb::SubmissionCommentRow>,
    /// `assignment_id` -> valid non-deleted attachment IDs owned by that assignment.
    pub assignment_attachments: HashMap<i64, HashSet<i64>>,
    /// `submission_id` -> grading `RubricAssessmentRow`.
    pub rubric_assessments: HashMap<i64, sdb::RubricAssessmentRow>,
    /// `rubric_assessment_id` -> parsed `data` array.
    pub parsed_rubric_assessments: HashMap<i64, Result<Vec<sdb::RubricAssessmentCriterion>, String>>,
    /// `rubric_association_id` -> full `RubricAssociationFullRow`.
    pub rubric_associations_full: HashMap<i64, sdb::RubricAssociationFullRow>,
    /// `submission_id` -> `versions` rows in ascending `created_at, id` order.
    pub versions_by_submission: HashMap<i64, Vec<sdb::SubmissionVersionRow>>,
    /// The login shard, when `versions_by_submission` is loaded: a version
    /// model is a login-shard record, so its stored global ids read local there.
    pub default_shard_id: i64,
    /// `quiz_submission_id` -> `versions` rebuilt as models (newest first), when
    /// `include_history`; a missing key means the quiz submission row is gone.
    pub quiz_history: HashMap<i64, Result<Vec<sdb::QuizSubVersionModel>, String>>,
    pub quiz_history_loaded: bool,
    /// The course's `peer_review_allocation_and_grading` flag, set by callers that render
    /// `include[]=peer_review_submissions` (`None`: not loaded, fall back).
    pub peer_review_allocation_and_grading: Option<bool>,
    /// Unscoped submissions on peer review sub assignments, for `PeerReviewSubmissionSerializer`.
    pub peer_review_metas: Vec<sdb::SubAssignmentSubMetaRow>,
    /// `include[]=provisional_grades`, rendered by the caller per submission of a moderated
    /// assignment (`None`: not loaded, fall back).
    pub provisional_grades_json: Option<HashMap<i64, Value>>,
    /// `submission_id` -> `content_participations` for `viewer`.
    pub participations_by_submission: HashMap<i64, Vec<sdb::ContentParticipationRow>>,
    /// Preloaded attachments for submission attachments & comment attachments.
    pub attachment_rows: AttachmentRows,
    /// `(user_id, group_id)` pairs with `workflow_state = 'accepted'`.
    pub user_groups: HashSet<(i64, i64)>,
    /// Whether `canvadocs` plugin is enabled (if true, `preview_url` falls back to Rails).
    pub canvadocs_enabled: bool,
    /// `assignment_id` -> `user_id` -> 1-based anonymous student number (`Student N`).
    pub anonymous_student_numbers: HashMap<i64, HashMap<i64, usize>>,
    /// User IDs discovered inside comments / rubric assessments that need to be in `Rows`.
    pub extra_user_ids: Vec<i64>,
    /// Attachment IDs loaded.
    pub attachment_ids: Vec<i64>,
}

fn uniq(ids: impl IntoIterator<Item = i64>) -> Vec<i64> {
    ids.into_iter()
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect()
}

impl SubmissionExtrasRows {
    pub async fn load(
        pool: &canvas_db::PgPool,
        need: &SubmissionExtrasNeed,
        subs: &HashMap<i64, adb::Submission>,
        domain_root: i64,
    ) -> Result<SubmissionExtrasRows, canvas_db::Error> {
        let mut out = SubmissionExtrasRows::default();
        let sub_ids = uniq(need.submissions.iter().copied());
        let mut asg_ids = uniq(
            need.assignments
                .iter()
                .copied()
                .chain(subs.values().map(|s| s.assignment_id)),
        );
        let mut extra_users = Vec::new();
        let mut all_att_ids = Vec::new();
        let mut comment_att_ids = Vec::new();

        // 1. Comments
        if need.include_comments && !sub_ids.is_empty() {
            for c in sdb::submission_comments_for_submissions(pool, &sub_ids).await? {
                if let Some(aid) = c.author_id {
                    extra_users.push(aid);
                }
                for att_id in c.parsed_attachment_ids() {
                    comment_att_ids.push(att_id);
                    all_att_ids.push(att_id);
                }
                out.comments_by_id.insert(c.id, c.clone());
                if let Some(sid) = c.submission_id {
                    out.comments_by_submission.entry(sid).or_default().push(c);
                }
            }
        }
        for &cid in &need.extra_comments {
            if !out.comments_by_id.contains_key(&cid) {
                if let Some(c) = sdb::submission_comment_by_id(pool, cid).await? {
                    if let Some(aid) = c.author_id {
                        extra_users.push(aid);
                    }
                    for att_id in c.parsed_attachment_ids() {
                        comment_att_ids.push(att_id);
                        all_att_ids.push(att_id);
                    }
                    out.comments_by_id.insert(c.id, c);
                }
            }
        }

        // 2. Submission attachments
        let mut sub_user_ids = Vec::new();
        if need.include_attachments {
            for s in subs.values() {
                sub_user_ids.push(s.user_id);
                if let Some(aid) = s.attachment_id {
                    all_att_ids.push(aid);
                }
                if let Some(raw) = s.attachment_ids.as_deref() {
                    for part in raw.split(',') {
                        if let Ok(id) = part.trim().parse::<i64>() {
                            all_att_ids.push(id);
                        }
                    }
                }
            }
        }

        // 3. Quiz submission ids (for quiz submission_history)
        let qs_ids = uniq(subs.values().filter_map(|s| s.quiz_submission_id));

        // 4. Versions (for submission_history)
        if need.include_history {
            out.quiz_history = sdb::quiz_submission_version_models(pool, &qs_ids).await?;
            out.quiz_history_loaded = true;
        }
        if need.include_history && !sub_ids.is_empty() {
            out.default_shard_id = canvas_db::default_shard_id(pool).await?;
            for v in sdb::submission_versions_for_submissions(pool, &sub_ids).await? {
                out.versions_by_submission
                    .entry(v.versionable_id)
                    .or_default()
                    .push(v);
            }
        }

        // 5. Rubric assessments
        if (need.include_rubric_assessment || need.include_full_rubric_assessment) && !sub_ids.is_empty()
        {
            let ras = sdb::grading_rubric_assessments_for_submissions(pool, &sub_ids).await?;
            let assoc_ids = uniq(ras.iter().filter_map(|r| r.rubric_association_id));
            if need.include_full_rubric_assessment && !assoc_ids.is_empty() {
                for rassoc in sdb::rubric_associations_by_ids(pool, &assoc_ids).await? {
                    out.rubric_associations_full.insert(rassoc.id, rassoc);
                }
            }
            for ra in ras {
                if let Some(aid) = ra.assessor_id {
                    extra_users.push(aid);
                }
                let parsed = sdb::parse_rubric_assessment_data(ra.data.as_deref());
                out.parsed_rubric_assessments.insert(ra.id, parsed);
                out.rubric_assessments.insert(ra.artifact_id, ra);
            }
        }

        // 6. Content participations (for read_state)
        if need.include_read_state && !sub_ids.is_empty() {
            if let Some(viewer) = need.viewer {
                for cp in sdb::content_participations_for_submissions(pool, &sub_ids, viewer).await?
                {
                    out.participations_by_submission
                        .entry(cp.content_id)
                        .or_default()
                        .push(cp);
                }
            }
        }

        // 7. Attachments batch load + assignment attachment ownership + group memberships
        let unique_atts = uniq(all_att_ids);
        if !unique_atts.is_empty() {
            out.canvadocs_enabled = sdb::canvadocs_plugin_enabled(pool).await?;
            let att_need = AttachmentNeed {
                attachments: unique_atts.clone(),
                include_canvadoc_id: need.include_canvadoc_id,
                ..AttachmentNeed::default()
            };
            out.attachment_rows = AttachmentRows::load(pool, &att_need, domain_root).await?;
            let group_ids = uniq(
                out.attachment_rows
                    .attachments
                    .values()
                    .filter(|a| a.context_type.as_deref() == Some("Group"))
                    .filter_map(|a| a.context_id),
            );
            if !group_ids.is_empty() && !sub_user_ids.is_empty() {
                for pair in
                    sdb::user_group_memberships(pool, &uniq(sub_user_ids), &group_ids).await?
                {
                    out.user_groups.insert(pair);
                }
            }
            let unique_comment_atts = uniq(comment_att_ids);
            if !unique_comment_atts.is_empty() && !asg_ids.is_empty() {
                for (asg_id, att_id) in
                    sdb::assignment_attachment_ids(pool, &asg_ids, &unique_comment_atts).await?
                {
                    out.assignment_attachments
                        .entry(asg_id)
                        .or_default()
                        .insert(att_id);
                }
            }
        }
        out.attachment_ids = unique_atts;

        // 8. Anonymous student identities (for anonymous_user_display_json)
        if need.include_anonymous_identities {
            asg_ids = uniq(asg_ids);
            for aid in asg_ids {
                let rows = sdb::anonymous_student_identities(pool, aid).await?;
                let mut map = HashMap::with_capacity(rows.len());
                for (idx, (uid, _)) in rows.into_iter().enumerate() {
                    map.insert(uid, idx + 1);
                }
                out.anonymous_student_numbers.insert(aid, map);
            }
        }

        out.extra_user_ids = uniq(extra_users);
        Ok(out)
    }

    pub fn files_scope(&self, viewer: Option<i64>, domain_root: i64) -> FilesScope {
        self.attachment_rows.policy_scope(viewer, domain_root)
    }
}

/// Pure HTML-to-text extraction matching `Nokogiri::HTML(comment).text` for plain text
/// and simple HTML snippets. For complex HTML with entities/scripts we can decode entities
/// and strip tags; for anything with unusual constructs we keep exact behavior.
pub fn html_to_text(raw: &str) -> String {
    if !raw.contains('<') && !raw.contains('&') {
        return raw.to_string();
    }
    let mut out = String::with_capacity(raw.len());
    let bytes = raw.as_bytes();
    let mut i = 0;
    let mut in_tag = false;
    let mut quote: Option<u8> = None;
    while i < bytes.len() {
        let b = bytes[i];
        if in_tag {
            if let Some(q) = quote {
                if b == q {
                    quote = None;
                }
            } else if b == b'"' || b == b'\'' {
                quote = Some(b);
            } else if b == b'>' {
                in_tag = false;
            }
            i += 1;
        } else if b == b'<' {
            // Check if this starts a tag (letter, '/', '!', '?').
            let next = bytes.get(i + 1).copied();
            if next.is_some_and(|c| c.is_ascii_alphabetic() || matches!(c, b'/' | b'!' | b'?')) {
                in_tag = true;
                i += 1;
            } else {
                out.push('<');
                i += 1;
            }
        } else if b == b'&' {
            if let Some((decoded, consumed)) = decode_html_entity(&raw[i..]) {
                out.push_str(&decoded);
                i += consumed;
            } else {
                out.push('&');
                i += 1;
            }
        } else {
            let ch = raw[i..].chars().next().unwrap();
            out.push(ch);
            i += ch.len_utf8();
        }
    }
    out
}

fn decode_html_entity(s: &str) -> Option<(String, usize)> {
    let semi = s.find(';')?;
    if semi < 2 || semi > 16 {
        return None;
    }
    let body = &s[1..semi];
    let decoded = match body {
        "amp" => "&".to_string(),
        "lt" => "<".to_string(),
        "gt" => ">".to_string(),
        "quot" => "\"".to_string(),
        "apos" => "'".to_string(),
        "nbsp" => "\u{00a0}".to_string(),
        _ if body.starts_with("#x") || body.starts_with("#X") => {
            let cp = u32::from_str_radix(&body[2..], 16).ok()?;
            char::from_u32(cp)?.to_string()
        }
        _ if body.starts_with('#') => {
            let cp = body[1..].parse::<u32>().ok()?;
            char::from_u32(cp)?.to_string()
        }
        _ => return None,
    };
    Some((decoded, semi + 1))
}

fn has(list: &[String], name: &str) -> bool {
    list.iter().any(|s| s == name)
}

/// Checks `SubmissionComment#can_read_author?(user, session)`.
pub fn can_read_comment_author(
    av: &AssignmentView<'_>,
    comment: &sdb::SubmissionCommentRow,
    sub: &adb::Submission,
    asg: &adb::Assignment,
) -> bool {
    let Some(viewer) = av.view.viewer else {
        return false;
    };
    let author_id = comment.author_id;
    if author_id != Some(viewer)
        && author_id == Some(sub.user_id)
        && av.assignment_anonymize_students(asg)
    {
        return false;
    }
    if author_id == Some(viewer) {
        return true;
    }
    if !comment.anonymous.unwrap_or(false) && !asg.anonymous_peer_reviews {
        return true;
    }
    if av.view.course_can(asg.context_id, "view_all_grades") {
        return true;
    }
    if let Some(aid) = author_id {
        let course = &av.view.p.facts.courses[&CourseId(asg.context_id)];
        if av.view.p.grants(course, Some(UserId(aid)), "view_all_grades") {
            return true;
        }
    }
    false
}

/// Checks `Course#user_is_student?(user)` (without `include_fake_student` / `include_all`).
fn course_user_is_student(p: &Policy<'_>, course_id: i64, user_id: Option<i64>) -> bool {
    let Some(uid) = user_id else {
        return false;
    };
    let Some(c) = p.facts.courses.get(&CourseId(course_id)) else {
        return false;
    };
    if c.state != CourseState::Available {
        return false;
    }
    p.facts.enrollments.iter().any(|e| {
        e.user == UserId(uid)
            && e.course == CourseId(course_id)
            && e.kind == EnrollmentType::Student
            && e.active_by_date()
    })
}

/// Checks `Course#user_type(context, user)` for `attachment_json` `enrollment_type`.
/// `CoursesHelper#user_type(course, user)` (`app/helpers/courses_helper.rb`).
fn user_type_in_course(
    p: &Policy<'_>,
    course_id: i64,
    user_id: Option<i64>,
) -> Option<&'static str> {
    let uid = user_id?;
    let c = p.facts.courses.get(&CourseId(course_id))?;
    // CoursesHelper#user_type uses find_by(user:), even for a user
    // with multiple roles in the course.
    if let Some(e) = p.facts.enrollments.iter()
        .find(|e| e.user == UserId(uid) && e.course == CourseId(course_id))
    {
        return Some(match e.kind {
            EnrollmentType::Teacher => "teacher",
            EnrollmentType::Ta => "ta",
            EnrollmentType::Designer => "designer",
            EnrollmentType::Student | EnrollmentType::StudentView | EnrollmentType::Observer => "student",
        });
    }
    // `course.account_membership_allows(user)`: active account_user on course's account chain or site_admin.
    let mut accounts = Vec::new();
    let mut cur = Some(c.account);
    while let Some(aid) = cur {
        if accounts.contains(&aid) {
            break;
        }
        accounts.push(aid);
        cur = p.facts.accounts.get(&aid).and_then(|a| a.parent);
    }
    let is_admin = p.facts.account_users.iter().any(|au| {
        au.active
            && au.user == UserId(uid)
            && (accounts.contains(&au.account) || au.account == AccountId(2))
    });
    is_admin.then_some("admin")
}

/// Computes `SubmissionComment#avatar_path` (`/images/users/<id>-<hmac10>` or `/images/users/0`).
pub fn comment_avatar_path(encryption_key: &str, author_id: Option<i64>) -> String {
    let avatar_key = match author_id {
        Some(aid) if aid != 0 => {
            let s = aid.to_string();
            let sig = &hmac_sha1_hex(encryption_key.as_bytes(), s.as_bytes())[..10];
            format!("{aid}-{sig}")
        }
        _ => "0".to_string(),
    };
    format!("/images/users/{avatar_key}")
}

/// `Account#service_enabled?(:avatars)`: OFF by default (`lib/account_services.rb`),
/// enabled via `+avatars` or explicit allowlist containing `avatars`.
pub fn avatars_service_enabled(allowed_services: Option<&str>) -> bool {
    let mut on = false;
    for (i, switch) in allowed_services
        .unwrap_or("")
        .split(',')
        .filter(|s| !s.is_empty())
        .enumerate()
    {
        let (flag, name) = match switch.as_bytes()[0] {
            b'+' | b'-' => (&switch[..1], &switch[1..]),
            _ => ("", switch),
        };
        if i == 0 && flag.is_empty() {
            on = false;
        }
        if name == "avatars" {
            on = flag != "-";
        }
    }
    on
}

/// `Api::V1::SubmissionComment#submission_comment_json`.
pub fn submission_comment_json(
    av: &AssignmentView<'_>,
    extras: &SubmissionExtrasRows,
    comment: &sdb::SubmissionCommentRow,
    sub: &adb::Submission,
    asg: &adb::Assignment,
    use_html_comment: bool,
) -> Json {
    let can_read = av.view.viewer.is_some() && can_read_comment_author(av, comment, sub, asg);

    // `SubmissionComment#serialization_methods` includes `avatar_path` when `root_account.service_enabled?(:avatars)`.
    let root_id = comment
        .root_account_id
        .unwrap_or_else(|| av.course_root_account_id(asg.context_id));
    let avatars_on = av
        .view
        .rows
        .accounts
        .get(&root_id)
        .map_or(true, |a| avatars_service_enabled(a.row.allowed_services.as_deref()));

    // `as_json(include_root: false, only: %w[id author_id author_name created_at edited_at comment attempt])`
    // emits keys in `only:` order, followed by `serialization_methods` (`avatar_path`).
    // Then `unless use_html_comment`, `comment` is deleted and re-inserted at the end.
    // Then if `!can_read`, `avatar_path` is deleted and re-inserted with default fallback,
    // and `author_id`/`author_name` are overwritten with null/"Anonymous User" and `author: {}` appended.
    let mut hash = Map::new();
    hash.insert("id".into(), comment.id.into());
    if can_read {
        hash.insert("author_id".into(), opt(comment.author_id));
        hash.insert("author_name".into(), opt(comment.author_name.clone()));
    } else {
        hash.insert("author_id".into(), Value::Null);
        hash.insert("author_name".into(), Value::String("Anonymous User".into()));
    }
    hash.insert("created_at".into(), time(comment.created_at));
    hash.insert("edited_at".into(), time(comment.edited_at));
    if use_html_comment {
        hash.insert("comment".into(), opt(comment.comment.clone()));
    }
    hash.insert("attempt".into(), opt(comment.attempt));

    if avatars_on && can_read {
        let avatar_key = match comment.author_id {
            Some(aid) if aid != 0 => {
                let s = aid.to_string();
                let sig = &hmac_sha1_hex(av.encryption_key.as_bytes(), s.as_bytes())[..10];
                format!("{aid}-{sig}")
            }
            _ => "0".to_string(),
        };
        hash.insert("avatar_path".into(), Value::String(format!("/images/users/{avatar_key}")));
    }

    if !use_html_comment {
        let plain = html_to_text(comment.comment.as_deref().unwrap_or(""));
        hash.insert("comment".into(), Value::String(plain));
    }

    if let (Some(mid), Some(_)) = (&comment.media_comment_id, &comment.media_comment_type) {
        let loc = format!("submission_comment_{}", comment.id);
        hash.insert("media_comment".into(), av.media_comment_json(&loc, mid, comment.media_comment_type.as_deref())?);
    }

    // Attachments on submission comment (`submission.assignment.attachments.where(id: ids)`).
    let parsed_ids = comment.parsed_attachment_ids();
    if !parsed_ids.is_empty() {
        let valid_set = extras.assignment_attachments.get(&asg.id);
        let mut atts = Vec::new();
        for att_id in parsed_ids {
            if valid_set.is_some_and(|s| s.contains(&att_id)) {
                let loc = format!("submission_comment_{}", comment.id);
                let url_opts = AttachmentUrlOpts {
                    location: Some(&loc),
                    ..AttachmentUrlOpts::default()
                };
                let att_opts = AttachmentOpts::default();
                let aj = attachment_json(
                    av.view.p,
                    &extras.attachment_rows,
                    av.view.viewer,
                    av.view.domain_root,
                    av.view.origin,
                    att_id,
                    &url_opts,
                    &att_opts,
                )?;
                atts.push(Value::Object(aj));
            }
        }
        if !atts.is_empty() {
            hash.insert("attachments".into(), Value::Array(atts));
        }
    }

    if can_read {
        let Some(aid) = comment.author_id else {
            return Err(ProjectionError::NilMethod("id"));
        };
        let ctx_id = comment.context_id.unwrap_or(asg.context_id);
        let author = av.view.user_display_json(aid, Some(ctx_id), &[])?;
        hash.insert("author".into(), Value::Object(author));
    } else {
        if avatars_on {
            hash.insert(
                "avatar_path".into(),
                Value::String(DEFAULT_AVATAR_FALLBACK.into()),
            );
        }
        hash.insert("author".into(), Value::Object(Map::new()));
    }

    Ok(hash)
}

/// `Api::V1::RubricAssessment#indexed_rubric_assessment_json`.
pub fn indexed_rubric_assessment_json(
    extras: &SubmissionExtrasRows,
    ra: &sdb::RubricAssessmentRow,
) -> Json {
    let parsed = extras
        .parsed_rubric_assessments
        .get(&ra.id)
        .ok_or(ProjectionError::Missing("rubric_assessment not loaded"))?;
    let criteria = parsed
        .as_ref()
        .map_err(|_| ProjectionError::SerializedColumn { name: "data", expected: "Array", raw: ra.data.clone() })?;
    let mut out = Map::new();
    for c in criteria {
        // Ruby JSON stringifies the nil hash key as the empty string.
        let cid = c.criterion_id.as_deref().unwrap_or_default();
        let mut entry = Map::new();
        entry.insert("rating_id".into(), opt(c.rating_id.clone()));
        if c.has_comments {
            entry.insert("comments".into(), opt(c.comments.clone()));
        }
        if c.has_points {
            entry.insert("points".into(), opt(c.points));
        }
        out.insert(cid.to_string(), Value::Object(entry));
    }
    Ok(out)
}

/// `Api::V1::RubricAssessment#full_rubric_assessment_json_for_submissions`.
pub fn full_rubric_assessment_json_for_submissions(
    av: &AssignmentView<'_>,
    extras: &SubmissionExtrasRows,
    ra: &sdb::RubricAssessmentRow,
) -> Json {
    let parsed = extras
        .parsed_rubric_assessments
        .get(&ra.id)
        .ok_or(ProjectionError::Missing("rubric_assessment not loaded"))?;
    let criteria = parsed
        .as_ref()
        .map_err(|_| ProjectionError::SerializedColumn { name: "data", expected: "Array", raw: ra.data.clone() })?;

    // `api_json(..., only: API_ALLOWED_RUBRIC_ASSESSMENT_OUTPUT_FIELDS)` emits keys in `only:` order:
    // id, rubric_id, rubric_association_id, score, artifact_type, artifact_id, artifact_attempt, assessment_type, assessor_id
    let mut hash = Map::new();
    hash.insert("id".into(), ra.id.into());
    hash.insert("rubric_id".into(), ra.rubric_id.into());
    hash.insert("rubric_association_id".into(), opt(ra.rubric_association_id));
    hash.insert("score".into(), opt(ra.score));
    hash.insert("artifact_type".into(), ra.artifact_type.clone().into());
    hash.insert("artifact_id".into(), ra.artifact_id.into());
    hash.insert("artifact_attempt".into(), opt(ra.artifact_attempt));
    hash.insert("assessment_type".into(), ra.assessment_type.clone().into());
    hash.insert("assessor_id".into(), opt(ra.assessor_id));

    let data_json: Vec<Value> = criteria
        .iter()
        .map(|c| {
            let mut m = Map::new();
            for (k, v) in &c.raw_pairs {
                m.insert(k.clone(), simple_val_to_json(v.clone()));
            }
            Value::Object(m)
        })
        .collect();
    hash.insert("data".into(), Value::Array(data_json));

    if let Some(assoc_id) = ra.rubric_association_id {
        if let Some(assoc) = extras.rubric_associations_full.get(&assoc_id) {
            if assoc.workflow_state == "active" {
                let mut am = Map::new();
                am.insert("id".into(), assoc.id.into());
                am.insert("rubric_id".into(), assoc.rubric_id.into());
                am.insert("association_id".into(), assoc.association_id.into());
                am.insert("association_type".into(), assoc.association_type.clone().into());
                am.insert("use_for_grading".into(), opt(assoc.use_for_grading));
                am.insert("created_at".into(), time(assoc.created_at));
                am.insert("updated_at".into(), time(assoc.updated_at));
                am.insert("title".into(), opt(assoc.title.clone()));
                am.insert("summary_data".into(), crate::stored_json(assoc.summary_data.as_deref())?);
                am.insert("purpose".into(), assoc.purpose.clone().into());
                am.insert("url".into(), opt(assoc.url.clone()));
                am.insert("context_id".into(), assoc.context_id.into());
                am.insert("context_type".into(), assoc.context_type.clone().into());
                am.insert("hide_score_total".into(), opt(assoc.hide_score_total));
                am.insert("bookmarked".into(), opt(assoc.bookmarked));
                am.insert("context_code".into(), opt(assoc.context_code.clone()));
                am.insert("hide_points".into(), opt(assoc.hide_points));
                am.insert("hide_outcome_results".into(), opt(assoc.hide_outcome_results));
                am.insert("root_account_id".into(), opt(assoc.root_account_id));
                am.insert("workflow_state".into(), assoc.workflow_state.clone().into());
                hash.insert("rubric_association".into(), Value::Object(am));
            }
        }
    }

    let assessor_id = ra.assessor_id.ok_or(ProjectionError::RecordNotFound)?;
    let assessor = av.view.user(assessor_id);
    hash.insert("assessor_name".into(), opt(assessor.name.clone()));
    hash.insert(
        "assessor_avatar_url".into(),
        opt(assessor.avatar_image_url.clone()),
    );

    Ok(hash)
}

/// `Api::V1::User#anonymous_user_display_json`.
pub fn anonymous_user_display_json(
    extras: &SubmissionExtrasRows,
    assignment_id: i64,
    user_id: i64,
    anonymous_id: Option<&str>,
) -> Json {
    let display_name = extras
        .anonymous_student_numbers
        .get(&assignment_id)
        .and_then(|m| m.get(&user_id))
        .map(|n| format!("Student {n}"));
    let mut m = Map::new();
    m.insert("anonymous_id".into(), opt(anonymous_id.map(str::to_string)));
    m.insert(
        "avatar_image_url".into(),
        Value::String(DEFAULT_AVATAR_FALLBACK.into()),
    );
    m.insert("display_name".into(), opt(display_name));
    Ok(m)
}

/// `Api::V1::AssessmentRequest#assessment_request_json`.
pub fn assessment_request_json(
    av: &AssignmentView<'_>,
    extras: &SubmissionExtrasRows,
    ar: &sdb::AssessmentRequestRow,
    sub: &adb::Submission,
    asg: &adb::Assignment,
    includes: &[String],
) -> Json {
    let can_grade = av.view.p.facts.coursework.assignments.get(&asg.id).is_some_and(|pa| {
        av.view
            .p
            .grants(pa, av.view.viewer.map(UserId), "grade")
    });
    let hide_assessor = asg.anonymous_peer_reviews && !can_grade;

    // `api_json(..., only: %w[id user_id assessor_id asset_id asset_type workflow_state])`
    // emits keys in `only:` array order.
    let mut hash = Map::new();
    hash.insert("id".into(), ar.id.into());
    hash.insert("user_id".into(), ar.user_id.into());
    if !hide_assessor {
        hash.insert("assessor_id".into(), ar.assessor_id.into());
    }
    hash.insert("asset_id".into(), ar.asset_id.into());
    hash.insert("asset_type".into(), ar.asset_type.clone().into());
    hash.insert("workflow_state".into(), ar.workflow_state.clone().into());

    if has(includes, "user") {
        let u = av.view.user_display_json(ar.user_id, Some(asg.context_id), &[])?;
        hash.insert("user".into(), Value::Object(u));
        if !hide_assessor {
            let a = av.view.user_display_json(ar.assessor_id, Some(asg.context_id), &[])?;
            hash.insert("assessor".into(), Value::Object(a));
        }
    }

    if has(includes, "submission_comments") {
        let comments = extras
            .comments_by_submission
            .get(&sub.id)
            .map(Vec::as_slice)
            .unwrap_or(&[]);
        let mut out = Vec::with_capacity(comments.len());
        for c in comments {
            out.push(Value::Object(submission_comment_json(
                av, extras, c, sub, asg, false,
            )?));
        }
        hash.insert("submission_comments".into(), Value::Array(out));
    }

    Ok(hash)
}

/// Computes `Submission#read_state(current_user)` purely from preloaded rows.
pub fn compute_read_state(
    extras: &SubmissionExtrasRows,
    sub: &adb::Submission,
    asg: &adb::Assignment,
    viewer: Option<i64>,
) -> &'static str {
    let Some(_) = viewer else {
        return "read";
    };
    if let Some(cps) = extras.participations_by_submission.get(&sub.id) {
        if !cps.is_empty() {
            return if cps.iter().any(|cp| cp.workflow_state == "unread") {
                "unread"
            } else {
                "read"
            };
        }
    }
    if asg.workflow_state == "deleted" || sub.posted_at.is_none() {
        return "read";
    }
    if sub.grade.is_some() || sub.score.is_some() {
        return "unread";
    }
    let has_other_comment = extras
        .comments_by_submission
        .get(&sub.id)
        .is_some_and(|cs| {
            cs.iter().any(|c| {
                !c.draft
                    && !c.hidden.unwrap_or(false)
                    && c.provisional_grade_id.is_none()
                    && c.author_id != Some(sub.user_id)
            })
        });
    if has_other_comment { "unread" } else { "read" }
}

/// Builds `Submission#versioned_attachments` JSON array for `submission_attempt_json`.
fn build_submission_attachments(
    av: &AssignmentView<'_>,
    extras: &SubmissionExtrasRows,
    s: &adb::Submission,
    a: &adb::Assignment,
    includes: &[String],
    with_versioned: bool,
) -> Result<Option<Vec<Value>>, ProjectionError> {
    let mut ids: Vec<i64> = Vec::new();
    if with_versioned {
        // `attachment_ids_for_version`: `attachment_ids` plus `attachment_id`, uniq
        let mut version_ids: Vec<i64> = s
            .attachment_ids
            .as_deref()
            .unwrap_or("")
            .split(',')
            .filter_map(|p| p.trim().parse::<i64>().ok())
            .collect();
        version_ids.extend(s.attachment_id);
        let mut seen = HashSet::new();
        version_ids.retain(|id| seen.insert(*id));
        for id in version_ids {
            let Some(att) = extras.attachment_rows.attachments.get(&id) else {
                continue;
            };
            let ok = match att.context_type.as_deref() {
                Some("User") => att.context_id == Some(s.user_id) || att.user_id == Some(s.user_id),
                Some("Group") => {
                    (s.group_id.is_some() && att.context_id == s.group_id)
                        || att
                            .context_id
                            .is_some_and(|gid| extras.user_groups.contains(&(s.user_id, gid)))
                }
                Some("Assignment") => {
                    att.context_id == Some(s.assignment_id) && att.file_state.as_deref() == Some("available")
                }
                _ => false,
            };
            if ok {
                ids.push(id);
            }
        }
    }
    if let Some(aid) = s.attachment_id {
        if let Some(att) = extras.attachment_rows.attachments.get(&aid) {
            if att.context_type.as_deref() == Some("Submission") && att.context_id == Some(s.id) {
                ids.push(aid);
            }
        }
    }
    if ids.is_empty() {
        return Ok(None);
    }
    let include_canvadoc_id = has(includes, "canvadoc_document_id");
    let att_includes: Vec<String> = if include_canvadoc_id {
        vec!["preview_url".to_string(), "canvadoc_document_id".to_string()]
    } else {
        vec!["preview_url".to_string()]
    };
    let loc = format!("submission_{}", s.id);
    let url_opts = AttachmentUrlOpts {
        location: Some(&loc),
        ..AttachmentUrlOpts::default()
    };
    let enrollment_type = if extras.canvadocs_enabled {
        user_type_in_course(av.view.p, a.context_id, av.view.viewer)
    } else {
        None
    };
    let att_opts = AttachmentOpts {
        includes: &att_includes,
        skip_permission_checks: true,
        encryption_key: Some(av.encryption_key),
        enable_annotations: Some(true),
        enrollment_type,
        anonymous_instructor_annotations: Some(a.anonymous_instructor_annotations),
        submission_id: Some(s.id),
        ..AttachmentOpts::default()
    };

    let mut out = Vec::with_capacity(ids.len());
    for att_id in ids {
        let aj = attachment_json(
            av.view.p,
            &extras.attachment_rows,
            av.view.viewer,
            av.view.domain_root,
            av.view.origin,
            att_id,
            &url_opts,
            &att_opts,
        )?;
        out.push(Value::Object(aj));
    }
    Ok(Some(out))
}

/// Extends `AssignmentView::submission_attempt_json` with `attachments` and `quiz_submission_version`
/// / explicit `version_override` in `preview_url`.
pub fn full_submission_attempt_json(
    av: &AssignmentView<'_>,
    extras: &SubmissionExtrasRows,
    s: &adb::Submission,
    a: &adb::Assignment,
    args: &SubmissionArgs<'_>,
    with_versioned_attachments: bool,
    version_override: Option<i32>,
) -> Json {
    submission_attempt_json_with_qs_version(av, extras, s, a, args, with_versioned_attachments, version_override, None)
}

/// `submission_attempt_json` with its `quiz_submission_version` argument, which wins over the
/// attempt's own quiz submission and version numbers for `preview_url`.
#[allow(clippy::too_many_arguments)]
fn submission_attempt_json_with_qs_version(
    av: &AssignmentView<'_>,
    extras: &SubmissionExtrasRows,
    s: &adb::Submission,
    a: &adb::Assignment,
    args: &SubmissionArgs<'_>,
    with_versioned_attachments: bool,
    version_override: Option<i32>,
    quiz_submission_version: Option<i32>,
) -> Json {
    let want_attachments = args
        .response_fields
        .map_or(true, |rf| has(rf, "attachments"))
        && !has(args.exclude_response_fields, "attachments");
    let has_atts = s.attachment_id.is_some()
        || s.attachment_ids
            .as_deref()
            .is_some_and(|x| !x.trim().is_empty());
    let handle_atts_here = want_attachments && has_atts;

    let want_preview_url = !has(args.exclude_response_fields, "preview_url")
        && !av.assignment_anonymize_students(a);
    let handle_preview_here =
        want_preview_url
            && (s.quiz_submission_id.is_some() || version_override.is_some() || quiz_submission_version.is_some());

    let mut excludes: Vec<String> = args.exclude_response_fields.to_vec();
    if handle_atts_here {
        excludes.push("attachments".into());
    }
    if handle_preview_here {
        excludes.push("preview_url".into());
    }
    // Historical versions rehydrated from `versions` YAML may have `posted_at = None`
    // even when the current submission is posted. `Submission#set_policy` grants
    // `:read_grade` to observers only when `posted?` is true on the attempt itself.
    let version_hides_grade_from_observer = version_override.is_some()
        && s.posted_at.is_none()
        && av.view.viewer != Some(s.user_id)
        && !av.view.course_can(a.context_id, "view_all_grades")
        && !(a.workflow_state == "published" && av.view.course_can(a.context_id, "manage_grades"));
    if version_hides_grade_from_observer {
        excludes.push("score".into());
        excludes.push("grade".into());
        excludes.push("entered_grade".into());
        excludes.push("entered_score".into());
    }

    let inner_args = SubmissionArgs {
        submission: args.submission,
        assignment: args.assignment,
        includes: args.includes,
        response_fields: args.response_fields,
        exclude_response_fields: &excludes,
        anonymize_user_id: args.anonymize_user_id,
    };
    let mut hash = av.submission_attempt_json(s, a, &inner_args)?;

    // Re-insert `preview_url` at its exact position (before `has_originality_report`/`attachments`/etc.)
    if handle_preview_here {
        // `attempt.quiz_submission_version`
        let qs_ver = match s.quiz_submission_id.and_then(|q| av.rows.quiz_submission_version.get(&q)) {
            Some(Err(_)) => return Err(ProjectionError::Missing("submission preview_url with quiz_submission_version")),
            Some(Ok(v)) => *v,
            None => None,
        };
        let version = quiz_submission_version
            .or(qs_ver)
            .or(version_override)
            .unwrap_or_else(|| av.rows.submission_versions.get(&s.id).copied().unwrap_or(0));
        let preview_url = format!(
            "{}/courses/{}/assignments/{}/submissions/{}?preview=1&version={version}",
            av.view.origin,
            canvas_core::id::GlobalId(a.context_id).to_param(),
            canvas_core::id::GlobalId(a.id).to_param(),
            s.user_id
        );
        // Preserve key order: insert before `has_originality_report`, `proxy_submitter`, `external_tool_url`, `student_entered_score`.
        insert_before_any(
            &mut hash,
            "preview_url",
            Value::String(preview_url),
            &[
                "has_originality_report",
                "proxy_submitter",
                "external_tool_url",
                "student_entered_score",
            ],
        );
    }

    // Re-insert `attachments` right before `proxy_submitter`/`external_tool_url`/`student_entered_score`.
    if handle_atts_here {
        if let Some(atts) =
            build_submission_attachments(av, extras, s, a, args.includes, with_versioned_attachments)?
        {
            insert_before_any(
                &mut hash,
                "attachments",
                Value::Array(atts),
                &[
                    "proxy_submitter",
                    "external_tool_url",
                    "student_entered_score",
                ],
            );
        }
    }

    Ok(hash)
}

/// Inserts `(key, val)` into a `preserve_order` `serde_json::Map` right before the first
/// existing key in `before_keys`, or at the end if none are present.
fn insert_before_any(map: &mut Map<String, Value>, key: &str, val: Value, before_keys: &[&str]) {
    if !before_keys.iter().any(|k| map.contains_key(*k)) {
        map.insert(key.to_string(), val);
        return;
    }
    let old = std::mem::take(map);
    let mut inserted = false;
    for (k, v) in old {
        if !inserted && before_keys.iter().any(|bk| *bk == k) {
            map.insert(key.to_string(), val.clone());
            inserted = true;
        }
        map.insert(k, v);
    }
    if !inserted {
        map.insert(key.to_string(), val);
    }
}

/// Full `Api::V1::Submission#submission_json`, extending `AssignmentView::submission_json`
/// with:
/// - `attachments` (on `submission_attempt_json`, including `preview_url` when Canvadocs is off)
/// - `submission_history` (for non-quiz, non-quizzes-next submissions)
/// - `has_postable_comments`
/// - `submission_comments` & `submission_html_comments`
/// - `rubric_assessment` & `full_rubric_assessment`
/// - `read_state` (returns the computed read_state; caller persists mark_read if `"unread"`)
/// - `quiz_submission_version` in `preview_url`
///
/// Returns `(json_map, mark_read_needed)` where `mark_read_needed` is true if `read_state`
/// was included and its value was `"unread"`.
impl SubmissionExtrasRows {
    /// Loads what `include[]=peer_review_submissions` reads, given the course flag.
    pub async fn load_peer_review_submissions(
        &mut self,
        pool: &canvas_db::PgPool,
        rows: &crate::assignment::AssignmentRows,
        enabled: bool,
    ) -> Result<(), canvas_db::Error> {
        self.peer_review_allocation_and_grading = Some(enabled);
        if !enabled {
            return Ok(());
        }
        let prsa_ids: Vec<i64> = rows.peer_review_subs.values().copied().collect();
        let user_ids = uniq(rows.submissions.values().map(|s| s.user_id));
        self.peer_review_metas = sdb::sub_assignment_submission_metas(pool, &prsa_ids, &user_ids).await?;
        Ok(())
    }
}

/// Port of `Api::V1::Submission#quiz_submission_attempt_json` for one quiz submission
/// version; `null` when the version's `submission` association is empty.
fn quiz_submission_attempt_json(
    av: &AssignmentView<'_>,
    extras: &SubmissionExtrasRows,
    s: &adb::Submission,
    a: &adb::Assignment,
    args: &SubmissionArgs<'_>,
    ver: &sdb::QuizSubVersionModel,
) -> Result<Value, ProjectionError> {
    let Some(sub_id) = ver.submission_id else {
        return Ok(Value::Null);
    };
    if sub_id != s.id {
        return Err(ProjectionError::Missing("submission_json quiz submission_history other submission"));
    }
    let mut hash =
        submission_attempt_json_with_qs_version(av, extras, s, a, args, false, None, Some(ver.number))?;
    // `hash.each_key { |k| hash[k] = attempt[k] if attempt[k] }`
    let overrides: [(&str, Option<Value>); 6] = [
        ("id", ver.id.map(Value::from)),
        ("user_id", ver.user_id.map(Value::from)),
        ("score", ver.score.and_then(serde_json::Number::from_f64).map(Value::Number)),
        ("attempt", ver.attempt.map(Value::from)),
        ("workflow_state", ver.workflow_state.clone().map(Value::String)),
        ("extra_attempts", ver.extra_attempts.map(Value::from)),
    ];
    for (k, v) in overrides {
        if let (Some(slot), Some(v)) = (hash.get_mut(k), v) {
            *slot = v;
        }
    }
    hash.insert("submission_data".into(), simple_val_to_json(ver.submission_data.clone()));
    hash.insert("submitted_at".into(), time(ver.finished_at));
    hash.insert("body".into(), Value::Null);
    hash.insert("graded_at".into(), time(ver.end_at));
    Ok(Value::Object(hash))
}

/// Submission#submission_history keeps the last version in each
/// submitted second, sorted by submission time. The REST serializer
/// and the GraphQL history connection share this selection.
pub fn submission_history<'a>(
    s: &adb::Submission,
    versions: &'a [sdb::SubmissionVersionRow],
) -> Result<Vec<(adb::Submission, Option<&'a sdb::SubmissionVersionRow>)>, ProjectionError> {
    let mut selected: Vec<(adb::Submission, Option<&'a sdb::SubmissionVersionRow>)> = Vec::new();
    let mut seen_ts: HashSet<i64> = HashSet::new();
    // `versions` (number DESC) `.sort_by(&:created_at).reverse_each`: Ruby's
    // sort keeps a small list's equal times in number DESC order, so the
    // reversed walk meets the lowest number first among equal times
    let mut by_time: Vec<&'a sdb::SubmissionVersionRow> = versions.iter().collect();
    by_time.sort_by(|a, b| a.created_at.cmp(&b.created_at).then(b.number.cmp(&a.number)));
    for v in by_time.into_iter().rev() {
        let Some(raw) = v.yaml.as_deref() else {
            continue;
        };
        let model = sdb::parse_submission_version_yaml(s, raw)
            .map_err(|_| ProjectionError::Missing("submission_history version yaml"))?;
        if let Some(sat) = model.submitted_at {
            let secs = sat.and_utc().timestamp();
            if seen_ts.insert(secs) {
                selected.push((model, Some(v)));
            }
        }
    }
    if selected.is_empty() {
        // `versions.to_a[0, 1]`: the highest number
        if let Some(first) = versions.iter().max_by_key(|v| v.number) {
            if let Some(raw) = first.yaml.as_deref() {
                let model = sdb::parse_submission_version_yaml(s, raw)
                    .map_err(|_| ProjectionError::Missing("submission_history version yaml"))?;
                selected.push((model, Some(first)));
            }
        }
    }
    if selected.is_empty() {
        selected.push((s.clone(), None));
    }
    selected.sort_by_key(|(sub, _)| sub.submitted_at);
    Ok(selected)
}

/// BasicLTI::QuizzesNextVersionedSubmission#grade_history. Launch URLs
/// identify attempts, including regrades with the same URL.
fn quizzes_next_history(versions: &[sdb::SubmissionVersionRow], hide_scores: bool) -> Result<Value, ProjectionError> {
    const FIELDS: &[&str] = &[
        "id", "grade", "score", "submitted_at", "assignment_id", "user_id", "submission_type",
        "workflow_state", "updated_at", "grade_matches_current_submission", "graded_at",
        "turnitin_data", "excused", "points_deducted", "grading_period_id", "late", "missing", "url",
    ];
    let mut attempts: Vec<Map<String, Value>> = Vec::new();
    let mut by_url = HashMap::<String, usize>::new();
    for version in versions {
        let Some(raw) = version.yaml.as_deref() else { continue };
        let mut attrs = crate::stored_hash("yaml", Some(raw))?;
        let Some(url) = attrs.get("url").and_then(Value::as_str).filter(|s| !s.trim().is_empty()) else { continue };
        let index = *by_url.entry(url.to_owned()).or_insert(attempts.len());
        attrs.retain(|k, _| FIELDS.contains(&k.as_str()));
        if index == attempts.len() {
            attempts.push(attrs);
        } else {
            // The first version supplies the submission time, the latest supplies the grade.
            let first = &mut attempts[index];
            attrs.insert("submitted_at".into(), first.remove("submitted_at").unwrap_or(Value::Null));
            *first = attrs;
        }
    }
    // Ruby's greedy /\?.*=(\d+)&/ captures the last such parameter.
    attempts.sort_by_key(|a| a["url"].as_str().and_then(|url| url.split_once('?'))
        .and_then(|(_, q)| q.rsplit_once('&'))
        .and_then(|(prefix, _)| prefix.rsplit('&').find_map(|param| {
            let digits = param.rsplit_once('=')?.1;
            digits.bytes().all(|b| b.is_ascii_digit()).then(|| digits.parse::<u64>().ok()).flatten()
        })).unwrap_or(0));
    let mut history = Vec::new();
    for mut attempt in attempts {
        if attempt.get("score").is_none_or(Value::is_null)
            && attempt.get("workflow_state").and_then(Value::as_str) != Some("graded") {
            continue;
        }
        if hide_scores {
            for key in ["grade", "score", "points_deducted"] {
                attempt.insert(key.into(), Value::Null);
            }
        }
        history.push(Value::Object(attempt));
    }
    Ok(Value::Array(history))
}

pub fn full_submission_json(
    av: &AssignmentView<'_>,
    extras: &SubmissionExtrasRows,
    args: &SubmissionArgs<'_>,
) -> Result<(Map<String, Value>, bool), ProjectionError> {
    let s = av.submission_row(args.submission);
    let a = av.assignment_row(args.assignment);
    let course_id = a.context_id;
    let has_i = |name: &str| has(args.includes, name);

    let mut hash = full_submission_attempt_json(av, extras, s, a, args, true, None)?;

    // For quizzes, only return body if caller can read grade.
    if av.assignment_is_quiz(a) && !av.submission_user_can_read_grade(s, a) {
        hash.insert("body".into(), Value::Null);
    }

    if has_i("sub_assignment_submissions") && av.course_discussion_checkpoints_enabled(course_id) {
        let (has_active, subs) = av.sub_assignment_submissions_json(s, a, args)?;
        hash.insert("has_sub_assignment_submissions".into(), has_active.into());
        hash.insert("sub_assignment_submissions".into(), Value::Array(subs));
    }

    if has_i("peer_review_submissions") {
        const WHY: &str = "submission_json peer_review_submissions";
        match extras.peer_review_allocation_and_grading {
            None => return Err(ProjectionError::Missing(WHY)),
            Some(false) => {}
            Some(true) => {
                // `assignment.peer_review_sub_assignment` raises NoMethodError on a
                // PeerReviewSubAssignment; leave that 500 to Rails.
                if a.peer_reviews && a.kind == "PeerReviewSubAssignment" {
                    return Err(ProjectionError::Missing(WHY));
                }
                let prsa = av.rows.peer_review_subs.get(&a.id).filter(|_| {
                    a.peer_reviews && a.kind != "PeerReviewSubAssignment"
                });
                let mut nested_json: Option<Value> = None;
                if let Some(&prsa) = prsa {
                    // `PeerReviewSubmissionSerializer.find_peer_review_submission`
                    let mine: Vec<_> = extras
                        .peer_review_metas
                        .iter()
                        .filter(|m| m.assignment_id == prsa && m.user_id == s.user_id)
                        .collect();
                    // none ever raises in Rails
                    if mine.is_empty() {
                        return Err(ProjectionError::Missing(WHY));
                    }
                    // `where(workflow_state: %w[submitted graded]).first` renders a nested
                    // `submission_json` with the other includes (only none are ported here)
                    if let Some(nested_id) = mine
                        .iter()
                        .filter(|m| matches!(m.workflow_state.as_str(), "submitted" | "graded"))
                        .map(|m| m.id)
                        .min()
                    {
                        let others: Vec<String> =
                            args.includes.iter().filter(|i| *i != "peer_review_submissions").cloned().collect();
                        if !others.is_empty() || !av.rows.submissions.contains_key(&nested_id) {
                            return Err(ProjectionError::Missing(WHY));
                        }
                        let (nested, _) = full_submission_json(
                            av,
                            extras,
                            &SubmissionArgs {
                                submission: nested_id,
                                assignment: prsa,
                                includes: &others,
                                response_fields: args.response_fields,
                                exclude_response_fields: args.exclude_response_fields,
                                anonymize_user_id: args.anonymize_user_id,
                            },
                        )?;
                        nested_json = Some(Value::Object(nested));
                    }
                }
                hash.insert("has_peer_review_submission".into(), nested_json.is_some().into());
                hash.insert("peer_review_submission".into(), nested_json.unwrap_or(Value::Null));
            }
        }
    }

    // `submission_history`
    if has_i("submission_history") {
        let anonymous_survey = av.rows.quizzes.get(&a.id).is_some_and(|q| {
            q.anonymous_submissions
                && matches!(q.quiz_type.as_deref(), Some("survey" | "graded_survey"))
        });
        let quiz_versions = s
            .quiz_submission_id
            .and_then(|qsid| extras.quiz_history.get(&qsid));
        if let (Some(versions), true) = (quiz_versions, av.assignment_is_quiz(a) && !anonymous_survey) {
            // `submission.quiz_submission.versions.map { quiz_submission_attempt_json }`
            let versions = versions
                .as_ref()
                .map_err(|_| ProjectionError::Missing("submission_json quiz submission_history"))?;
            let history = versions
                .iter()
                .map(|ver| quiz_submission_attempt_json(av, extras, s, a, args, ver))
                .collect::<Result<Vec<_>, _>>()?;
            hash.insert("submission_history".into(), Value::Array(history));
        } else if s.quiz_submission_id.is_some() && !extras.quiz_history_loaded {
            return Err(ProjectionError::Missing("submission_json quiz submission_history"));
        } else {
            let root_id = AccountId(av.course_root_account_id(course_id));
            let versions = extras.versions_by_submission.get(&s.id).map(Vec::as_slice).unwrap_or_default();
            let history = if av.assignment_is_quiz_lti(a)
                && av.view.p.feature_enabled(root_id, "quizzes_next_submission_history")
            {
                quizzes_next_history(versions, !av.submission_user_can_read_grade(s, a))?
            } else {
                let mut attempts = Vec::new();
                for (mut ver, version) in submission_history(s, versions)? {
                    // `version.model` is built on the login shard: a stored global id
                    // of that shard reads back local
                    if version.is_some() && extras.default_shard_id != 0 {
                        let login = |id: i64| {
                            let g = canvas_core::id::GlobalId(id);
                            if g.shard() == extras.default_shard_id { g.local() } else { id }
                        };
                        ver.user_id = login(ver.user_id);
                        ver.grader_id = ver.grader_id.map(login);
                    }
                    let hj = full_submission_attempt_json(av, extras, &ver, a, args, true, version.and_then(|v| v.number))?;
                    attempts.push(Value::Object(hj));
                }
                Value::Array(attempts)
            };
            hash.insert("submission_history".into(), history);
        }
    }

    // `provisional_grades` (only moderated assignments have an entry)
    if has_i("provisional_grades") {
        let map = extras
            .provisional_grades_json
            .as_ref()
            .ok_or(ProjectionError::Missing("submission_json provisional_grades"))?;
        if let Some(v) = map.get(&s.id) {
            hash.insert("provisional_grades".into(), v.clone());
        }
    }

    // `has_postable_comments`
    if has_i("has_postable_comments") {
        let postable = extras
            .comments_by_submission
            .get(&s.id)
            .is_some_and(|cs| cs.iter().any(|c| c.hidden.unwrap_or(false) && !c.draft));
        hash.insert("has_postable_comments".into(), postable.into());
    }

    // `submission_comments` & `submission_html_comments`
    let can_see_hidden_comments = av.submission_user_can_read_grade(s, a)
        && !course_user_is_student(av.view.p, course_id, av.view.viewer);

    if has_i("submission_comments") {
        let cs = extras
            .comments_by_submission
            .get(&s.id)
            .map(Vec::as_slice)
            .unwrap_or(&[]);
        let mut out = Vec::new();
        for c in cs {
            if c.draft {
                continue;
            }
            if !can_see_hidden_comments && c.hidden.unwrap_or(false) {
                continue;
            }
            out.push(Value::Object(submission_comment_json(
                av, extras, c, s, a, false,
            )?));
        }
        hash.insert("submission_comments".into(), Value::Array(out));
    }

    if has_i("submission_html_comments") {
        let cs = extras
            .comments_by_submission
            .get(&s.id)
            .map(Vec::as_slice)
            .unwrap_or(&[]);
        let mut out = Vec::new();
        for c in cs {
            if c.draft {
                continue;
            }
            if !can_see_hidden_comments && c.hidden.unwrap_or(false) {
                continue;
            }
            out.push(Value::Object(submission_comment_json(
                av, extras, c, s, a, true,
            )?));
        }
        hash.insert("submission_html_comments".into(), Value::Array(out));
    }

    // `rubric_assessment` & `full_rubric_assessment`
    if has_i("rubric_assessment") && av.submission_user_can_read_grade(s, a) {
        if let Some(ra) = extras.rubric_assessments.get(&s.id) {
            hash.insert(
                "rubric_assessment".into(),
                Value::Object(indexed_rubric_assessment_json(extras, ra)?),
            );
        }
    }

    if has_i("full_rubric_assessment") && av.submission_user_can_read_grade(s, a) {
        if let Some(ra) = extras.rubric_assessments.get(&s.id) {
            hash.insert(
                "full_rubric_assessment".into(),
                Value::Object(full_rubric_assessment_json_for_submissions(av, extras, ra)?),
            );
        }
    }

    // Standard includes (same order as `lib/api/v1/submission.rb` lines 160-211)
    if has_i("assignment") {
        let aj = av.assignment_json(&crate::assignment::AssignmentArgs {
            assignment: a.id,
            ..crate::assignment::AssignmentArgs::default()
        })?;
        hash.insert("assignment".into(), Value::Object(aj));
    }

    if has_i("course") {
        let course_inc = vec!["html_url".to_string()];
        let cj = av.view.course_json(&crate::course::CourseArgs {
            course: s.course_id,
            includes: &course_inc,
            enrollments: None,
            prefer_friendly_name: true,
        })?;
        hash.insert("course".into(), Value::Object(cj));
    }

    if has_i("html_url") {
        let url = if av.assignment_anonymize_students(a) {
            let anon = s.anonymous_id.as_deref().unwrap_or("");
            format!(
                "{}/courses/{}/gradebook/speed_grader?anonymous_id={}&assignment_id={}",
                av.view.origin,
                a.context_id,
                crate::avatar::cgi_escape(anon),
                a.id
            )
        } else {
            format!(
                "{}/courses/{}/assignments/{}/submissions/{}",
                av.view.origin, s.course_id, a.id, s.user_id
            )
        };
        hash.insert("html_url".into(), Value::String(url));
    }

    if has_i("user") && can_read_submission_user_name(av, s, a) {
        let u_inc = vec!["avatar_url".to_string()];
        let uj = av.view.user_json(&crate::user::UserArgs {
            user: s.user_id,
            includes: &u_inc,
            course: Some(s.course_id),
            enrollments: None,
            excludes: &[],
        })?;
        hash.insert("user".into(), Value::Object(uj));
    }

    if has_i("user_summary") && can_read_submission_user_name(av, s, a) {
        let uj = av.view.user_display_json(s.user_id, Some(a.context_id), &[])?;
        hash.insert("user".into(), Value::Object(uj));
    }

    if has_i("visibility") {
        let vis = av.assignment_visible_to_user(a, Some(s.user_id));
        hash.insert("assignment_visible".into(), vis.into());
    }

    if has_i("submission_status") {
        // Delegate to base submission_json for submission_status
        let single_inc = vec!["submission_status".to_string()];
        let tmp = av.submission_json(&SubmissionArgs {
            submission: s.id,
            assignment: a.id,
            includes: &single_inc,
            response_fields: Some(&[]),
            exclude_response_fields: &["preview_url".to_string()],
            anonymize_user_id: false,
        })?;
        if let Some(v) = tmp.get("submission_status") {
            hash.insert("submission_status".into(), v.clone());
        }
    }

    if has_i("grading_status") {
        let single_inc = vec!["grading_status".to_string()];
        let tmp = av.submission_json(&SubmissionArgs {
            submission: s.id,
            assignment: a.id,
            includes: &single_inc,
            response_fields: Some(&[]),
            exclude_response_fields: &["preview_url".to_string()],
            anonymize_user_id: false,
        })?;
        if let Some(v) = tmp.get("grading_status") {
            hash.insert("grading_status".into(), v.clone());
        }
    }

    let mut mark_read_needed = false;
    if has_i("read_state") {
        let rs = compute_read_state(extras, s, a, av.view.viewer);
        hash.insert("read_state".into(), Value::String(rs.into()));
        if rs == "unread" {
            mark_read_needed = true;
        }
    }

    if args.anonymize_user_id || av.course_account_membership_allows(course_id) {
        hash.insert("anonymous_id".into(), opt(s.anonymous_id.clone()));
    }

    Ok((hash, mark_read_needed))
}

fn can_read_submission_user_name(
    av: &AssignmentView<'_>,
    s: &adb::Submission,
    a: &adb::Assignment,
) -> bool {
    let Some(viewer) = av.view.viewer else {
        return false;
    };
    if s.user_id != viewer
        && (av.assignment_anonymize_students(a)
            || crate::submission::assignment_new_quizzes_anonymous_participants(a))
    {
        return false;
    }
    !a.anonymous_peer_reviews
        || s.user_id == viewer
        || av.view.course_can(a.context_id, "view_all_grades")
}

/// Public wrapper exposing `AssignmentView::assignment_post_manually` to `canvas-web`.
pub fn assignment_post_manually(av: &AssignmentView<'_>, a: &adb::Assignment) -> bool {
    av.assignment_post_manually(a)
}

/// Public wrapper exposing `AssignmentView::assignment_anonymize_students` to `canvas-web`.
pub fn assignment_anonymize_students(av: &AssignmentView<'_>, a: &adb::Assignment) -> bool {
    av.assignment_anonymize_students(a)
}
