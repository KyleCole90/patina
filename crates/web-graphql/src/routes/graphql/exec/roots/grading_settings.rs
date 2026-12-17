//! Course posting policy, account grade statuses and individual submission stickers.
use super::super::super::ops_w12_outcomes::val_errors_json;
use super::{
    GqlRequest, Outcome, Sel, Value, audit, helpers, ops_reads, preferences::localized, settings,
};
use crate::api::{Fallback, raised::db_err};
use crate::routes::accounts::Perm;
use canvas_db::{
    graphql_grading, graphql_reads as reads,
    graphql_rows::{self, grading_settings as db},
    graphql_wave6,
};
use canvas_policy::{
    enrollment_facts::GroupScope,
    ids::{AccountId, UserId},
};
use serde_json::json;

pub(super) async fn standard(
    req: &GqlRequest,
    field: &Sel,
    input: &Value,
    payload: &mut Value,
) -> Result<(), Outcome> {
    let pool = req.call.ctx.app.db.default_pool();
    let root = req.call.ctx.domain_root_account.id;
    let uid = UserId(req.user_id);
    let mut perm = Perm::load(
        &req.call,
        &GroupScope {
            users: vec![uid],
            accounts: vec![AccountId(root)],
            ..Default::default()
        },
    )
    .await
    .map_err(Err)?;
    let site = crate::site_admin::id_at(&req.call.ctx.app, req.call.ctx.clock.now_naive())
        .await
        .map_err(Err)?;
    if !perm
        .feature_enabled_account(site, "custom_gradebook_statuses")
        .await
        .map_err(Err)?
    {
        return Err(settings::failure(
            req,
            field,
            "custom gradebook statuses feature flag is disabled",
        ));
    }
    let statuses = graphql_grading::account_standard_grade_statuses(pool, root)
        .await
        .map_err(|e| Err(db_err(e)))?;
    let name = input["name"].as_str().unwrap_or_default();
    let color = input["color"].as_str().unwrap_or_default();
    let existing = statuses.iter().find(|s| s.status_name == name);
    let id = if input["id"].is_null() {
        None
    } else {
        let Some(id) = crate::api::find::where_id(&helpers::id_text(&input["id"]))
            .filter(|id| existing.is_some_and(|r| r.id == *id))
        else {
            return Err(settings::failure(
                req,
                field,
                "standard grade status not found",
            ));
        };
        Some(id)
    };
    if !perm
        .ask(|p| p.grants(p.account(AccountId(root)), Some(uid), "manage"))
        .await
        .map_err(Err)?
    {
        return Err(localized(req, field, "Insufficient permissions").await);
    }
    let mut errors = Vec::new();
    if color.trim().is_empty() {
        errors.push((Some("color"), "can't be blank".to_owned()));
    }
    if color.chars().count() > 7 {
        errors.push((
            Some("color"),
            "is too long (maximum is 7 characters)".to_owned(),
        ));
    }
    if !color
        .strip_prefix('#')
        .is_some_and(|v| matches!(v.len(), 3 | 6) && v.bytes().all(|b| b.is_ascii_hexdigit()))
    {
        errors.push((Some("color"), "is invalid".to_owned()));
    }
    if name.trim().is_empty() {
        errors.push((None, "can't be blank".to_owned()));
    }
    if id.is_none() && existing.is_some() {
        errors.push((None, "has already been taken".to_owned()));
    }
    if !matches!(
        name,
        "late" | "missing" | "resubmitted" | "dropped" | "excused" | "extended"
    ) {
        errors.push((None, format!("{name} is not a valid standard grade status")));
    }
    if !errors.is_empty() {
        payload["errors"] = val_errors_json(&errors);
        return Ok(());
    }
    let saved = db::save_standard(pool, root, id, name, color, req.call.ctx.clock.now_naive())
        .await
        .map_err(|e| Err(db_err(e)))?;
    let mut params = input.clone();
    if let Some(id) = id {
        params["id"] = json!(id.to_string());
    }
    audit::log(
        req,
        "UpsertStandardGradeStatus",
        &params,
        &[(root, format!("standard_grade_status_{}", saved.id))],
    )
    .await
    .map_err(Err)?;
    payload["standardGradeStatus"] = json!({"__typename":"StandardGradeStatus","id":helpers::encode_relay_id("StandardGradeStatus",saved.id),"_id":saved.id.to_string(),"name":saved.status_name,"color":saved.color});
    Ok(())
}

pub(super) async fn policy(
    req: &GqlRequest,
    field: &Sel,
    input: &Value,
    payload: &mut Value,
) -> Result<(), Outcome> {
    let pool = req.call.ctx.app.db.default_pool();
    let id = helpers::prepared_find_id(
        req,
        &helpers::id_text(&input["courseId"]),
        "Course",
        &field.key,
    )?;
    let Some(course) = graphql_rows::find_course(pool, id)
        .await
        .map_err(|e| Err(db_err(e)))?
    else {
        return Err(settings::failure(
            req,
            field,
            "A course with that id does not exist",
        ));
    };
    let (edit, grade) =
        ops_reads::course_rights_pair(req, id, "manage_course_content_edit", "manage_grades")
            .await
            .map_err(Err)?;
    if !edit && !grade {
        return Err(settings::failure(req, field, "not found"));
    }
    let now = req.call.ctx.clock.now_naive();
    let manual = input["postManually"].as_bool().unwrap_or(false);
    let targets = db::changed_assignments(pool, id, manual)
        .await
        .map_err(|e| Err(db_err(e)))?;
    let policy = db::set_course_policy(pool, id, course.root_account_id, manual, now)
        .await
        .map_err(|e| Err(db_err(e)))?;
    for aid in targets {
        let (key, _) = graphql_wave6::upsert_assignment_post_policy(
            pool,
            id,
            aid,
            course.root_account_id,
            manual,
            now,
        )
        .await
        .map_err(|e| Err(db_err(e)))?;
        if !manual
            && let Some(row) = graphql_wave6::scheduled_post_for_policy(pool, key)
                .await
                .map_err(|e| Err(db_err(e)))?
        {
            graphql_wave6::delete_scheduled_post(pool, row.id)
                .await
                .map_err(|e| Err(db_err(e)))?;
        }
    }
    audit::log(
        req,
        "SetCoursePostPolicy",
        &json!({"courseId":id.to_string(),"postManually":manual}),
        &[(course.root_account_id, format!("course_{id}"))],
    )
    .await
    .map_err(Err)?;
    payload["postPolicy"] = json!({"__typename":"PostPolicy","_id":policy.to_string(),"id":helpers::encode_relay_id("PostPolicy",policy),
        "postManually":manual,"assignment":null,"course":{"id":helpers::encode_relay_id("Course",id),"_id":id.to_string(),"__typename":"Course","name":course.name}});
    Ok(())
}

pub(super) async fn sticker(
    req: &GqlRequest,
    field: &Sel,
    input: &Value,
    payload: &mut Value,
) -> Result<(), Outcome> {
    let Some(value) = input.get("sticker") else {
        return Err(settings::failure(
            req,
            field,
            "'sticker' is required. Provide a value of null to remove a sticker",
        ));
    };
    let pool = req.call.ctx.app.db.default_pool();
    let root = req.call.ctx.domain_root_account.id;
    let fail = || settings::failure(req, field, "not found");
    let assignment =
        crate::api::find::where_id(&helpers::id_text(&input["assignmentId"])).ok_or_else(fail)?;
    let anonymous = helpers::id_text(&input["anonymousId"]);
    let id = db::sticker_submission(pool, root, assignment, &anonymous)
        .await
        .map_err(|e| Err(db_err(e)))?
        .ok_or_else(fail)?;
    let sub = reads::student_submission(pool, id)
        .await
        .map_err(|e| Err(db_err(e)))?
        .ok_or_else(fail)?;
    let course = reads::student_assignment(pool, assignment)
        .await
        .map_err(|e| Err(db_err(e)))?
        .ok_or_else(fail)?
        .context_id;
    if !ops_reads::submission_permission(req, course, assignment, &sub, "grade")
        .await
        .map_err(Err)?
        .0
    {
        return Err(fail());
    }
    if !crate::routes::assignments::api_crud::course_feature_enabled(
        &req.call,
        course,
        "submission_stickers",
    )
    .await
    .map_err(Err)?
    {
        return Err(settings::failure(
            req,
            field,
            "Stickers feature flag must be enabled",
        ));
    }
    let policies = reads::post_policies(pool, course)
        .await
        .map_err(|e| Err(db_err(e)))?;
    let manual = policies
        .iter()
        .find(|(aid, _)| *aid == Some(assignment))
        .or_else(|| policies.iter().find(|(aid, _)| aid.is_none()))
        .is_some_and(|(_, v)| *v);
    let checkpoints = crate::routes::assignments::api_crud::course_feature_enabled(
        &req.call,
        course,
        "discussion_checkpoints",
    )
    .await
    .map_err(Err)?;
    if let Err(e) = canvas_db::submissions_grading::save_sticker(
        pool,
        id,
        value.as_str().map(str::to_owned),
        manual,
        checkpoints,
        &req.call.ctx.request_id(),
        req.call.ctx.clock.now_naive(),
    )
    .await
    {
        return Err(Err(grade_error(e)));
    }
    audit::log(
        req,
        "UpdateSubmissionSticker",
        &json!({"assignmentId":assignment.to_string(),"anonymousId":anonymous,"sticker":value}),
        &[(root, format!("submission_{id}"))],
    )
    .await
    .map_err(Err)?;
    payload["submission"] = json!({"__typename":"Submission","id":helpers::encode_relay_id("Submission",id),"_id":id.to_string(),"anonymousId":anonymous,"sticker":value});
    Ok(())
}

pub(super) async fn group_filter(
    req: &GqlRequest,
    field: &Sel,
    input: &Value,
    payload: &mut Value,
) -> Result<(), Outcome> {
    use crate::routes::speedgrader::common as sg;
    let pool = req.call.ctx.app.db.default_pool();
    let uid = req.user_id;
    let assignment = helpers::prepared_find_id(
        req,
        &helpers::id_text(&input["assignmentId"]),
        "Assignment",
        &field.key,
    )?;
    let course = helpers::prepared_find_id(
        req,
        &helpers::id_text(&input["courseId"]),
        "Course",
        &field.key,
    )?;
    if graphql_rows::find_course(pool, course)
        .await
        .map_err(|e| Err(db_err(e)))?
        .is_none()
    {
        return Err(settings::failure(req, field, "not found"));
    }
    let (manage, view) =
        ops_reads::course_rights_pair(req, course, "manage_grades", "view_all_grades")
            .await
            .map_err(Err)?;
    if !manage && !view {
        return Err(settings::failure(req, field, "not found"));
    }
    // The assignment is only used to identify the student when opening
    // an anonymous submission. A missing submission selects the default.
    let student = match input
        .get("anonymousId")
        .filter(|id| !id.is_null())
        .map(helpers::id_text)
    {
        Some(raw) if !raw.trim().is_empty() => {
            canvas_db::speedgrader_rows::find_submission_user_by_anonymous_id(
                pool, assignment, &raw,
            )
            .await
            .map_err(|e| Err(db_err(e)))?
        }
        _ => None,
    };
    let gid = sg::global_id(pool, course).await.map_err(Err)?;
    let raw = canvas_db::gradebook_rows::user_preferences(pool, uid)
        .await
        .map_err(|e| Err(db_err(e)))?;
    let settings = sg::get_gradebook_settings(pool, uid, raw.as_deref(), gid)
        .await
        .map_err(Err)?;
    let (initial, selected, reason) =
        sg::plan_speedgrader_student_group(pool, course, &settings, student)
            .await
            .map_err(Err)?;
    let name = match selected {
        Some(id) => canvas_db::groups_collab_store::find_group(pool, id)
            .await
            .map_err(|e| Err(db_err(e)))?
            .and_then(|g| g.name),
        None => None,
    };
    if initial != selected {
        sg::save_speedgrader_student_group(
            pool,
            gid,
            uid,
            &settings,
            selected,
            req.call.ctx.clock.now_naive(),
        )
        .await
        .map_err(Err)?;
    }
    payload["groupName"] = json!(name);
    payload["reasonForChange"] = json!(reason);
    Ok(())
}

fn grade_error(e: canvas_db::submissions_grading::GradeError) -> Fallback {
    use canvas_db::submissions_grading::GradeError::*;
    match e {
        Db(e) => db_err(e),
        NotFound => Fallback::NOT_FOUND,
        NilMethod(method) => Fallback::after_write(crate::after_write::RubyError {
            class: "NoMethodError",
            message: format!("undefined method '{method}' for nil"),
        }),
        Forbidden(message) | BadRequest(message) => {
            Fallback::after_write(crate::after_write::RubyError {
                class: "Assignment::GradeError",
                message,
            })
        }
    }
}

/// Submission#effective_checkpoint_submission uses a checkpoint when one
/// exists for this student and otherwise keeps the loaded parent submission.
pub(super) async fn status(
    req: &GqlRequest,
    field: &Sel,
    input: &Value,
    payload: &mut Value,
) -> Result<(), Outcome> {
    use crate::routes::speedgrader::common::{SgPerm, course_account_membership_allows};
    use canvas_db::submissions_grading::{self as save, GradeStudentOpts, SubmissionStatus};
    use canvas_policy::ids::CourseId;
    let ctx = &req.call.ctx;
    let pool = ctx.app.db.default_pool();
    let sid = helpers::id_text(&input["submissionId"]);
    let id = crate::api::find::where_id(&sid).unwrap_or(crate::api::find::NO_ROW);
    let mut sub = reads::student_submission(pool, id)
        .await
        .map_err(|e| Err(db_err(e)))?
        .ok_or_else(|| Ok(req.call.error(crate::api::ApiError::NotFound)))?;
    let mut a = reads::student_assignment(pool, sub.assignment_id)
        .await
        .map_err(|e| Err(db_err(e)))?
        .ok_or_else(|| Ok(req.call.error(crate::api::ApiError::NotFound)))?;
    let course = a.context_id;
    let checkpoints = ops_reads::flag_on_course(req, course, "discussion_checkpoints")
        .await
        .map_err(Err)?;
    if checkpoints
        && a.has_sub_assignments == Some(true)
        && let Some(tag) = input["checkpointTag"]
            .as_str()
            .filter(|s| !s.trim().is_empty())
        && let Some(aid) = save::find_checkpoint_assignment(pool, a.id, tag)
            .await
            .map_err(|e| Err(db_err(e)))?
        && let Some(target) = save::load_submission_any_state(pool, aid, sub.user_id)
            .await
            .map_err(|e| Err(db_err(e)))?
        && let Some(child) = reads::student_submission(pool, target.id)
            .await
            .map_err(|e| Err(db_err(e)))?
        && let Some(asg) = reads::student_assignment(pool, aid)
            .await
            .map_err(|e| Err(db_err(e)))?
    {
        a = asg;
        sub = child;
    }
    let id = sub.id;
    let (can_grade, read_grade) =
        ops_reads::submission_permission(req, course, a.id, &sub, "grade")
            .await
            .map_err(Err)?;
    if !can_grade {
        let locale = crate::api::locale::infer(ctx, crate::api::locale::Context::None)
            .await
            .map_err(Err)?;
        let message =
            crate::i18n::t_inferred(&locale, "Not authorized to set submission status", &[]);
        payload["errors"] =
            json!([{"__typename":"ValidationError","attribute":id.to_string(),"message":message}]);
        return Ok(());
    }
    let policies = reads::post_policies(pool, course)
        .await
        .map_err(|e| Err(db_err(e)))?;
    let manual = policies
        .iter()
        .find(|(aid, _)| *aid == Some(a.id))
        .or_else(|| policies.iter().find(|(aid, _)| aid.is_none()))
        .is_some_and(|(_, v)| *v);
    let now = ctx.clock.now_naive();
    let request = ctx.request_id();
    let custom = input.get("customGradeStatusId").filter(|v| !v.is_null());
    let late = input["latePolicyStatus"].as_str();
    let change = if let Some(value) = custom {
        Some(SubmissionStatus::Custom(crate::api::find::where_id(
            &helpers::id_text(value),
        )))
    } else {
        match late {
            Some("excused") => None,
            None | Some("none") => Some(SubmissionStatus::Clear {
                explicit_none: late.is_some(),
            }),
            Some(status) => Some(SubmissionStatus::Late(status.to_owned())),
        }
    };
    let root = graphql_rows::find_course(pool, course)
        .await
        .map_err(|e| Err(db_err(e)))?
        .ok_or_else(|| Ok(req.call.error(crate::api::ApiError::NotFound)))?
        .root_account_id;
    use crate::routes::modules::module_action::with_module_actions;
    let mut invalid_status = None;
    if let Some(change) = change {
        if let SubmissionStatus::Late(name) = &change
            && !save::is_valid_late_policy_status(name)
        {
            // update returned false. GraphQL still sees the unsaved value.
            invalid_status = Some(name.clone());
        } else {
            with_module_actions(
                ctx,
                save::save_grade_status(
                    pool,
                    id,
                    change,
                    req.user_id,
                    manual,
                    checkpoints,
                    &request,
                    now,
                ),
            )
            .await
            .map_err(Err)?
            .map_err(|e| Err(grade_error(e)))?;
            sub = reads::student_submission(pool, id)
                .await
                .map_err(|e| Err(db_err(e)))?
                .ok_or(Err(Fallback::AFTER_WRITE))?;
        }
    } else {
        let user = UserId(req.user_id);
        let mut perms = SgPerm::load(
            &req.call,
            &GroupScope {
                users: vec![user],
                courses: vec![CourseId(course)],
                ..Default::default()
            },
        )
        .await
        .map_err(Err)?;
        let admin = perms
            .ask(|p| {
                p.facts
                    .courses
                    .get(&CourseId(course))
                    .is_some_and(|c| course_account_membership_allows(p, c, user, None))
            })
            .await
            .map_err(Err)?;
        let opts = GradeStudentOpts {
            grader_id: req.user_id,
            excuse: Some(true),
            post_manually: manual,
            discussion_checkpoints_enabled: checkpoints,
            grader_is_account_admin: admin,
            request_id: &request,
            ..Default::default()
        };
        with_module_actions(
            ctx,
            save::grade_student(pool, a.id, sub.user_id, &opts, now),
        )
        .await
        .map_err(Err)?
        .map_err(|e| Err(grade_error(e)))?;
        sub = reads::student_submission(pool, id)
            .await
            .map_err(|e| Err(db_err(e)))?
            .ok_or(Err(Fallback::AFTER_WRITE))?;
    }
    // graphql-ruby coerces ID arguments to strings before audit logging.
    let mut params = input.clone();
    for key in ["submissionId", "customGradeStatusId"] {
        if let Some(value) = params.get_mut(key).filter(|v| !v.is_null()) {
            *value = Value::String(helpers::id_text(value));
        }
    }
    audit::log(
        req,
        "UpdateSubmissionsGradeStatus",
        &params,
        &[(root, format!("submission_{id}"))],
    )
    .await
    .map_err(Err)?;
    let selections = field.children.iter().filter(|s| s.name == "submission");
    if let Some(name) = invalid_status {
        for submission in selections.clone() {
            if let Some(status) = submission
                .children
                .iter()
                .find(|s| s.name == "latePolicyStatus")
            {
                let path = format!("{}.{}.{}", field.key, submission.key, status.key);
                return Err(Err(Fallback::after_write(crate::after_write::RubyError {
                    class: "Types::LatePolicyStatusType::UnresolvedValueError",
                    message: format!(
                        "`SubmissionInterface.latePolicyStatus` returned `{name:?}` at `{path}`, but this isn't a valid value for `LatePolicyStatusType`. Update the field or resolver to return one of `LatePolicyStatusType`'s values instead."
                    ),
                })));
            }
        }
    }
    if selections.count() != 0 {
        let mut obj = ops_reads::student_submission_json(req, &a, &sub, read_grade)
            .await
            .map_err(|e| Err(Fallback::after_write(e)))?;
        obj["userId"] = json!(sub.user_id.to_string());
        obj["assignmentId"] = json!(sub.assignment_id.to_string());
        obj["customGradeStatusId"] = json!(sub.custom_grade_status_id.map(|id| id.to_string()));
        obj["excused"] = json!(sub.excused.unwrap_or(false));
        payload["submission"] = obj;
    }
    Ok(())
}
