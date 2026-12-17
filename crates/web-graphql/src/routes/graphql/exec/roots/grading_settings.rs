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
        use canvas_db::submissions_grading::GradeError::*;
        return Err(Err(match e {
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
        }));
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
