//! `Mutations::CreateSubmission` (`CreateSubmission`): the per-type input
//! checks, `submit_homework` (proxied for a `studentId` upload), then the
//! submission's save side effects.

use canvas_db::graphql_reads as rdb;
use canvas_db::graphql_w31_assignments as db;
use canvas_db::submissions_grading as sg;
use canvas_policy::Policy;
use canvas_policy::coursework_facts::{self, CourseworkScope};
use canvas_policy::enrollment_facts::{GroupScope, load_groups};
use canvas_policy::ids::{AccountId, CourseId, UserId};
use serde_json::{Value, json};

use super::super::helpers::{self, Prepared, prepared_find_id, root_field_error, var_id};
use super::super::raised::db_err;
use super::super::variables::required_variable;
use super::super::{GqlRequest, Outcome, flag_env};
use super::answer;
use crate::api::Fallback;
use crate::policy_flags::PolicyFlags;

const FIELD: &str = "createSubmission";

/// `Types::OnlineSubmissionType::VALID_SUBMISSION_TYPES`
const TYPES: [&str; 6] =
    ["basic_lti_launch", "student_annotation", "media_recording", "online_text_entry", "online_upload", "online_url"];

/// What the policy says about the assignment for this request.
struct Rights {
    read: bool,
    submit: bool,
    proxy: bool,
    /// The owner's overridden due date (`cached_due_date` for a new row).
    due: Option<canvas_db::civil_date::WideTime>,
    checkpoints: bool,
    root_account: i64,
}

/// The mutation, then `GraphQLController#prep_page_view_for_submit`: its
/// `Assignment.active.find(raw assignmentLid)` doesn't prepare the id, so
/// a relay id (or no row) raises the API 404 after the mutation ran; else
/// `log_asset_access(assignment, "assignments", nil, "participate")`,
/// which only lands when the response has no errors (`disable_page_views`).
pub(super) async fn create_submission(req: &GqlRequest) -> Outcome {
    let pool = req.call.ctx.app.db.default_pool();
    let check_pv = req.call.params.get("operationName") == Some("CreateSubmission");
    let pv = match var_id(&req.variables, "assignmentLid") {
        Some(raw) if check_pv => match crate::api::find::find_id(&raw)? {
            Some(id) => rdb::student_assignment(pool, id)
                .await
                .map_err(db_err)?
                .filter(|a| a.kind.as_deref() == Some("Assignment") && a.workflow_state != "deleted"),
            None => None,
        },
        _ => None,
    };
    let mut clean = false;
    let out = submit(req, &mut clean).await;
    if !check_pv || out.is_err() {
        return out;
    }
    let Some(a) = pv else {
        return Ok(req.call.error(crate::api::ApiError::NotFound));
    };
    if !clean {
        return out;
    }
    let root = db::assignment_root_account(pool, a.id).await.map_err(Fallback::after_write)?.unwrap_or(0);
    let now = req.call.ctx.clock.now_naive();
    canvas_db::asset_access::log_participate_assignment(pool, req.user_id, a.context_id, root, a.id, now)
        .await
        .map_err(Fallback::after_write)?;
    out
}

async fn submit(req: &GqlRequest, clean: &mut bool) -> Outcome {
    let Some(raw_asg) = var_id(&req.variables, "assignmentLid") else {
        return required_variable(req, "assignmentLid");
    };
    if var_id(&req.variables, "submissionID").is_none() {
        return required_variable(req, "submissionID");
    }
    let Some(kind) = req.variables.get("type").and_then(Value::as_str) else {
        return required_variable(req, "type");
    };
    if !TYPES.contains(&kind) {
        return Err(Fallback::raised("GraphQL::CoercionError", format!("invalid OnlineSubmissionType {kind}")));
    }
    // `relay_or_legacy_ids_prepare_func("Attachment")`, then `.compact.uniq`
    let mut file_ids: Vec<String> = Vec::new();
    if let Some(v) = req.variables.get("fileIds").filter(|v| !v.is_null()) {
        for item in helpers::list_items(Some(v)) {
            let raw = helpers::id_text(item);
            match helpers::prepare_relay_or_legacy_id(&raw, "Attachment") {
                Prepared::Id(t) => {
                    if !file_ids.contains(&t) {
                        file_ids.push(t);
                    }
                }
                Prepared::WrongType => return Err(helpers::prepared_list_error()),
                Prepared::InvalidInput => {
                    return Ok(req.call.json(helpers::field_invalid_input(&req.raw_query, FIELD, &raw)));
                }
            }
        }
    }
    let text = |key: &str| req.variables.get(key).and_then(Value::as_str);
    let student_id = var_id(&req.variables, "studentId");

    let asg_id = match prepared_find_id(req, &raw_asg, "Assignment", FIELD) {
        Ok(id) => id,
        Err(out) => return out,
    };
    let pool = req.call.ctx.app.db.default_pool();
    // `Assignment.active.find(input[:assignment_id])`
    let a = rdb::student_assignment(pool, asg_id).await.map_err(db_err)?;
    let Some(a) = a.filter(|a| a.kind.as_deref() == Some("Assignment") && a.workflow_state != "deleted") else {
        return root_field_error(req, FIELD, "not found");
    };
    let proxied = match student_id.as_deref() {
        // `assignment.submissions.find_by(user_id: input[:student_id])&.user`
        Some(raw) if kind == "online_upload" => match crate::api::find::where_id(raw) {
            Some(uid) => db::submission_owner(pool, a.id, uid).await.map_err(db_err)?,
            None => None,
        },
        _ => None,
    };
    let owner = if student_id.is_some() && kind == "online_upload" { proxied } else { Some(req.user_id) };
    let rights = rights(req, &a, owner.unwrap_or(req.user_id)).await?;
    if !rights.read || !(if student_id.is_some() { rights.proxy } else { rights.submit }) {
        return root_field_error(req, FIELD, "not found");
    }

    let meta = sg::load_assignment_submit_meta(pool, a.id).await.map_err(db_err)?.ok_or(Fallback::NOT_FOUND)?;
    let mut url = None;
    let mut resource_link = None;
    let mut body = None;
    let mut media: Option<(String, Option<String>)> = None;
    let mut attachments = Vec::new();
    match kind {
        "basic_lti_launch" => {
            let Some(u) = text("url").filter(|u| !u.trim().is_empty()) else {
                return validation_error(req, "message", "LTI submissions require a URL to submit");
            };
            url = Some(u);
            resource_link = text("resourceLinkLookupUuid");
        }
        "student_annotation" if meta.annotatable_attachment_id.is_none() => {
            return validation_error(
                req,
                "message",
                "Student Annotation submissions require an annotatable_attachment_id to submit",
            );
        }
        "media_recording" => {
            let Some(id) = var_id(&req.variables, "mediaId") else {
                return validation_error(req, "message", "media_recording submissions require a media_id to submit");
            };
            let Some(media_type) = db::media_object_type(pool, &id).await.map_err(db_err)? else {
                return validation_error(req, "message", "The media_id does not correspond to an existing media object");
            };
            media = Some((id, media_type));
        }
        "online_text_entry" => body = text("body"),
        "online_upload" => {
            let ids: Vec<i64> = file_ids.iter().map(|t| crate::api::find::where_id(t).unwrap_or(-1)).collect();
            let found = db::owned_submission_files(pool, owner, &ids).await.map_err(db_err)?;
            let missing: Vec<String> =
                file_ids.iter().zip(&found).filter(|(_, (_, row))| row.is_none()).map(|(t, _)| format!("{t:?}")).collect();
            if !missing.is_empty() {
                let message = format!("No attachments found for the following ids: [{}]", missing.join(", "));
                return validation_error(req, "file_ids", &message);
            }
            attachments = found.into_iter().filter_map(|(_, row)| row).collect::<Vec<_>>();
            if attachments.is_empty() {
                return validation_error(req, "file_ids", "You must attach at least one file to this assignment");
            }
            if !extensions_allowed(meta.allowed_extensions.as_deref(), &attachments) {
                return validation_error(req, "file_ids", "Invalid file type");
            }
        }
        "online_url" => url = text("url"),
        _ => {}
    }
    // `Submission` validations: `validates_as_url :url`, then
    // `submission_type_is_valid` (`require_submission_type_is_valid`).
    let mut invalid = Vec::new();
    if let Some(u) = url.filter(|u| sg::validate_and_normalize_url(u).is_err()) {
        let _ = u;
        invalid.push(("url", "is not a valid URL"));
    }
    match kind {
        "online_text_entry" if body.is_none_or(|b| b.trim().is_empty()) => {
            invalid.push(("body", "Text entry submission cannot be empty"));
        }
        "online_url" if url.is_none_or(|u| u.trim().is_empty()) => {
            invalid.push(("url", "URL entry submission cannot be empty"));
        }
        _ => {}
    }
    if !invalid.is_empty() {
        let errors: Vec<Value> = invalid
            .iter()
            .map(|(attribute, message)| json!({"__typename": "ValidationError", "attribute": attribute, "message": message}))
            .collect();
        return payload(req, Value::Null, Value::Array(errors));
    }

    let now = req.call.ctx.clock.now_naive();
    let owner = owner.ok_or(Fallback::NOT_FOUND)?;
    // `sanitize_field :body`, and the body's linked attachments
    let ucreq = crate::user_content::Req::from(&req.call);
    let body = match body {
        Some(raw) => Some(crate::user_content::sanitize(raw)?),
        None => None,
    };
    let associations = crate::user_content::plan_associations(
        &ucreq,
        body.as_deref(),
        &crate::user_content::Owner {
            class: "Submission",
            id: None,
            context: None,
            root_account_id: Some(rights.root_account),
            concern: None,
        },
        Some(owner),
    )
    .await?;
    let notifier = crate::routes::lti::Notifier::for_ctx(&req.call.ctx).await?;
    if meta.has_asset_processors {
        crate::routes::lti::asset_processor_delivery_precheck(&notifier, a.id).await?;
    }
    let (_, post_manually) = canvas_db::graphql_w12_writes::assignment_due_and_post_manually(pool, a.id)
        .await
        .map_err(db_err)?
        .ok_or(Fallback::NOT_FOUND)?;
    let ek = crate::routes::submissions::sub_encryption_key(&req.call)?.to_string();

    let copied = if attachments.is_empty() {
        Vec::new()
    } else {
        let course_name =
            canvas_db::files_store::find_course(pool, a.context_id).await.map_err(db_err)?.and_then(|c| c.name).unwrap_or_default();
        crate::routes::submissions::updates::copy_attachments_to_submissions_folder(
            pool,
            a.context_id,
            &course_name,
            rights.root_account,
            &attachments,
            now,
        )
        .await
        .map_err(Fallback::after_write)?
    };
    let request_id = req.call.ctx.request_id();
    let opts = sg::SubmitHomeworkOpts {
        submission_type: Some(kind),
        body: body.as_deref(),
        url,
        attachment_ids: Some(copied),
        media_comment_id: media.as_ref().map(|(id, _)| id.as_str()),
        media_comment_type: media.as_ref().and_then(|(_, t)| t.as_deref()),
        submitted_at: None,
        comment: None,
        group_comment: false,
        eula_agreement_timestamp: None,
        resource_link_lookup_uuid: resource_link,
        annotatable_attachment_id: meta.annotatable_attachment_id,
        effective_due_date: rights.due,
        post_manually,
        discussion_checkpoints_enabled: rights.checkpoints,
        encryption_key: &ek,
        request_id: &request_id,
    };
    let extras = sg::SubmitExtras {
        proxy_submitter: (student_id.is_some() && kind == "online_upload").then_some(req.user_id),
        resource_link_key: kind == "basic_lti_launch",
    };
    let res = crate::routes::modules::module_action::with_module_actions(
        &req.call.ctx,
        sg::submit_homework_with(pool, a.id, owner, extras, &opts, now),
    )
    .await
    .map_err(Fallback::after_write)?
    .map_err(Fallback::after_write)?;
    crate::routes::lti::notify_asset_processors(&notifier, a.id, res.primary_sub_id)
        .await
        .map_err(crate::routes::lti::after_notify)?;
    associations.apply(&ucreq, res.primary_sub_id).await.map_err(Fallback::after_write)?;
    crate::routes::submissions::enqueue_submission_save_jobs(pool, a.context_id, &res.all_sub_ids, now)
        .await
        .map_err(Fallback::after_write)?;

    let s = rdb::student_submission(pool, res.primary_sub_id)
        .await
        .map_err(Fallback::after_write)?
        .ok_or(Fallback::AFTER_WRITE)?;
    let (_, can_read_grade) = super::super::ops_reads::submission_rights(req, a.context_id, a.id, &s)
        .await
        .map_err(Fallback::after_write)?;
    let node = super::super::ops_reads::student_submission_json(req, &a, &s, can_read_grade)
        .await
        .map_err(Fallback::after_write)?;
    *clean = true;
    payload(req, node, Value::Null)
}

fn payload(req: &GqlRequest, submission: Value, errors: Value) -> Outcome {
    answer(
        req,
        json!({FIELD: {"__typename": "CreateSubmissionPayload", "submission": submission, "errors": errors}}),
        None,
    )
}

/// `BaseMutation#validation_error`: `{errors: {attribute => message}}`.
fn validation_error(req: &GqlRequest, attribute: &str, message: &str) -> Outcome {
    payload(req, Value::Null, json!([{"__typename": "ValidationError", "attribute": attribute, "message": message}]))
}

/// `extensions_allowed?`: each file's `after_extension`, downcased, is in
/// `assignment.allowed_extensions` (when that is set).
fn extensions_allowed(raw: Option<&str>, files: &[sg::SubmitAttachmentRow]) -> bool {
    let allowed: Vec<String> = match raw.map(str::trim).filter(|s| !s.is_empty()).map(canvas_core::yaml::decode) {
        Some(Ok(canvas_core::yaml::Value::Array(items))) => items
            .into_iter()
            .filter_map(|v| match v {
                canvas_core::yaml::Value::Str(x) => Some(x),
                _ => None,
            })
            .collect(),
        _ => Vec::new(),
    };
    if allowed.is_empty() {
        return true;
    }
    files.iter().all(|f| {
        // `Attachment#extension` from the filename; `after_extension` drops the dot
        let name = f.filename.as_deref().unwrap_or("");
        let ext = name.rfind('.').map(|i| &name[i + 1..]).unwrap_or("");
        allowed.contains(&ext.to_lowercase())
    })
}

/// `:read` and `:submit` on the assignment, the course's
/// `:proxy_assignment_submission`, and the owner's due date.
async fn rights(req: &GqlRequest, a: &rdb::StudentAsgRow, owner: i64) -> Result<Rights, Fallback> {
    let pool = req.call.ctx.app.db.default_pool();
    let me = UserId(req.user_id);
    let mut users = vec![me];
    if owner != req.user_id {
        users.push(UserId(owner));
    }
    let scope = GroupScope { users, courses: vec![CourseId(a.context_id)], ..Default::default() };
    let mut facts = load_groups(pool, &scope).await.map_err(db_err)?;
    let cw = CourseworkScope { assignments: vec![a.id], ..Default::default() };
    coursework_facts::load(pool, &mut facts, &cw).await.map_err(db_err)?;
    let env = flag_env(&req.call).await?;
    let mut flags = PolicyFlags::new(&req.call.ctx.app.flags);
    let now = req.call.ctx.clock.now_naive();
    flags
        .settle(&env, |f| {
            let p = Policy::new(&facts, f, now);
            let course = facts.courses.get(&CourseId(a.context_id));
            let account: Option<AccountId> = course.map(|c| c.account);
            match facts.coursework.assignments.get(&a.id) {
                Some(x) => Rights {
                    read: p.grants(x, Some(me), "read"),
                    submit: p.grants(x, Some(me), "submit"),
                    proxy: course.is_some_and(|c| p.grants(c, Some(me), "proxy_assignment_submission")),
                    due: p.assignment_overridden_dates(x, Some(UserId(owner))).2,
                    checkpoints: account.is_some_and(|acc| p.feature_enabled(acc, "discussion_checkpoints")),
                    root_account: course.map_or(0, |c| c.root_account.0),
                },
                None => Rights { read: false, submit: false, proxy: false, due: None, checkpoints: false, root_account: 0 },
            }
        })
        .await
        .map_err(db_err)
}
