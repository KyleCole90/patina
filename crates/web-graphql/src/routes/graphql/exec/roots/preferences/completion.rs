//! SetModuleItemCompletion loads the item through a visible module. Undo
//! requires an existing progression, even when the user can read the course.
use super::*;
use crate::routes::modules::{self, ModPerm, progression};
use canvas_db::modules_rows as mdb;
use canvas_policy::enrollment_facts::GroupScope;
use canvas_policy::ids::{CourseId, UserId};

pub(super) async fn apply(
    req: &GqlRequest,
    field: &Sel,
    input: &Value,
    payload: &mut Value,
) -> Result<(), Outcome> {
    let find = |key: &str, kind: &str| {
        helpers::prepared_find_id(req, &helpers::id_text(&input[key]), kind, &field.key)
    };
    let item_id = find("itemId", "ContextModuleItem")?;
    let mid = find("moduleId", "ContextModule")?;
    let done = input["done"].as_bool().unwrap_or_default();
    let missing = || settings::failure(req, field, "not found");
    let ctx = &req.call.ctx;
    let pool = ctx.app.db.default_pool();
    let uid = req.user_id;
    let cm = mdb::context_modules_by_ids(pool, &[mid])
        .await
        .map_err(|e| Err(db_err(e)))?
        .pop()
        .filter(|cm| cm.context_type == "Course")
        .ok_or_else(missing)?;
    let course = mdb::find_course(pool, cm.context_id)
        .await
        .map_err(|e| Err(db_err(e)))?
        .ok_or_else(missing)?;
    let cid = CourseId(course.id);
    let scope = GroupScope {
        users: vec![UserId(uid)],
        courses: vec![cid],
        ..Default::default()
    };
    let mut perm = ModPerm::load(&req.call, scope, None, &[mid], &[item_id])
        .await
        .map_err(Err)?;
    if !perm
        .ask(|p| p.grants(&p.facts.courses[&cid], Some(UserId(uid)), "read"))
        .await
        .map_err(Err)?
        || !modules::modules_visible_to(pool, &mut perm, &course, Some(uid))
            .await
            .map_err(Err)?
            .iter()
            .any(|row| row.id == mid)
    {
        return Err(missing());
    }
    let tag = mdb::content_tags_by_ids(pool, &[item_id])
        .await
        .map_err(|e| Err(db_err(e)))?
        .pop()
        .filter(|tag| tag.context_module_id == Some(mid))
        .ok_or_else(missing)?;
    let now = ctx.clock.now_naive();
    if done {
        let target = progression::ItemTag {
            tag_id: item_id,
            context_module_id: mid,
            position: tag.position,
        };
        progression::simple_item_action(ctx, course.id, uid, &[target], &["must_mark_done"])
            .await
            .map_err(|e| Err(Fallback::after_write(e)))?;
    } else {
        let prog = mdb::find_progression(pool, mid, uid)
            .await
            .map_err(|e| Err(db_err(e)))?
            .ok_or_else(missing)?;
        progression::change_requirement(
            pool,
            &mut perm,
            &course,
            &cm,
            prog,
            item_id,
            progression::RequirementChange::Undo,
            now,
        )
        .await
        .map_err(Err)?;
    }
    let kind = tag.content_type_str();
    if let Some(content_id) = tag.content_id
        && matches!(
            kind,
            "Assignment" | "WikiPage" | "DiscussionTopic" | "Quizzes::Quiz"
        )
        && canvas_db::courses_rows::user_has_student_enrollment(pool, uid)
            .await
            .map_err(|e| Err(Fallback::after_write(e)))?
        && progression::mark_doneable_tag(pool, kind, content_id)
            .await
            .map_err(|e| Err(Fallback::after_write(e)))?
            .is_some()
    {
        mdb::upsert_planner_override_completion(pool, uid, content_id, kind, done, now)
            .await
            .map_err(|e| Err(Fallback::after_write(e)))?;
    }
    super::super::audit::log(
        req,
        "SetModuleItemCompletion",
        &json!({"moduleId":mid.to_string(),"itemId":item_id.to_string(),"done":done}),
        &[(tag.root_account_id, format!("content_tag_{item_id}"))],
    )
    .await
    .map_err(Err)?;
    let mut attrs = json!({"__typename":"ModuleItem","_id":item_id.to_string(),"id":helpers::encode_relay_id("ModuleItem",item_id)});
    for item in field.children.iter().filter(|c| c.name == "moduleItem") {
        let data = super::super::objects::attributes(req, "ModuleItem", item_id, item)
            .await
            .map_err(|e| Err(Fallback::after_write(e)))?;
        if let (Some(target), Value::Object(values)) = (attrs.as_object_mut(), data) {
            target.extend(values);
        }
    }
    payload["moduleItem"] = attrs;
    Ok(())
}
