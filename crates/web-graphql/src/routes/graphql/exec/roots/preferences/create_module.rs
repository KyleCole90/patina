//! CreateModule checks the course policy before validating the module name.
use super::super::super::super::ops_w12_outcomes::val_errors_json;
use super::*;
use crate::routes::modules::ModPerm;
use canvas_db::modules_rows as mdb;
use canvas_policy::enrollment_facts::GroupScope;
use canvas_policy::ids::{CourseId, UserId};

pub(super) async fn apply(
    req: &GqlRequest,
    field: &Sel,
    input: &Value,
    payload: &mut Value,
) -> Result<(), Outcome> {
    let Some(raw) = helpers::prepared_root_id(
        req,
        &helpers::id_text(&input["courseId"]),
        "Course",
        &field.key,
    )?
    else {
        // The mutation parses its prepared ID a second time.
        return Err(Err(Fallback::raised(
            "NoMethodError",
            "undefined method '=~' for an instance of GraphQL::ExecutionError".into(),
        )));
    };
    let id = crate::api::find::find_id(&raw)
        .map_err(Err)?
        .unwrap_or(crate::api::find::NO_ROW);
    let ctx = &req.call.ctx;
    let pool = ctx.app.db.default_pool();
    let missing = || settings::failure(req, field, "not found");
    let course = mdb::find_course(pool, id)
        .await
        .map_err(|e| Err(db_err(e)))?
        .ok_or_else(missing)?;
    let cid = CourseId(course.id);
    let user = UserId(req.user_id);
    let scope = GroupScope {
        users: vec![user],
        courses: vec![cid],
        ..Default::default()
    };
    let mut perm = ModPerm::load(&req.call, scope, None, &[], &[])
        .await
        .map_err(Err)?;
    if !perm
        .ask(|p| {
            p.grants(
                &p.facts.courses[&cid],
                Some(user),
                "manage_course_content_add",
            )
        })
        .await
        .map_err(Err)?
    {
        return Err(missing());
    }
    let name = input["name"].as_str().unwrap_or_default();
    if name.trim().is_empty() {
        payload["errors"] = val_errors_json(&[(Some("name"), "can't be blank".to_owned())]);
        return Ok(());
    }
    let position = mdb::max_module_position(pool, course.id)
        .await
        .map_err(|e| Err(db_err(e)))?
        + 1;
    let now = ctx.clock.now_naive();
    let created = mdb::insert_context_module_with_state(
        pool,
        course.id,
        course.root_account_id,
        Some(name),
        position,
        None,
        None,
        Some(&mdb::dump_prerequisites(&[])),
        Some(&mdb::dump_completion_requirements(&[])),
        None,
        None,
        "active",
        now,
    )
    .await
    .map_err(|e| Err(Fallback::after_write(e)))?;
    mdb::touch_course(pool, course.id, now)
        .await
        .map_err(|e| Err(Fallback::after_write(e)))?;
    super::super::audit::log(
        req,
        "CreateModule",
        &json!({"courseId":id.to_string(),"name":name}),
        &[(
            course.root_account_id,
            format!("context_module_{}", created.id),
        )],
    )
    .await
    .map_err(Err)?;
    payload["module"] = super::super::objects::module_fields(&created);
    Ok(())
}
