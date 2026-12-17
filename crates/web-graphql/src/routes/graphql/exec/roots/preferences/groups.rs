//! Group category creation uses the REST params policy. Creating an
//! individual group checks the parent context before any tag permissions.
use super::super::super::super::ops_w12_outcomes::val_errors_json;
use super::*;
use crate::routes::courses::Perm;
use crate::routes::groups_collab::{self as gc, category_writes as writes};
use canvas_db::groups_collab_store as db;
use canvas_policy::ids::{AccountId, UserId};

pub(super) fn supported(c: &Sel) -> bool {
    c.sub
        && c.children.iter().all(|k| {
            if !k.args.is_empty() {
                return false;
            }
            if matches!(k.name.as_str(), "groups" | "groupCategory") {
                return supported(k);
            }
            !k.sub
                && matches!(
                    k.name.as_str(),
                    "__typename"
                        | "_id"
                        | "id"
                        | "name"
                        | "memberLimit"
                        | "selfSignup"
                        | "autoLeader"
                        | "nonCollaborative"
                        | "sisId"
                        | "singleTag"
                        | "state"
                        | "membersCount"
                        | "assetString"
                        | "createdAt"
                        | "updatedAt"
                )
        })
}

fn group(row: &db::GroupRow, members: usize) -> Value {
    json!({"__typename":"Group","id":helpers::encode_relay_id("Group",row.id),"_id":row.id.to_string(),
        "name":row.name,"nonCollaborative":row.non_collaborative,"membersCount":members,"state":row.workflow_state,
        "assetString":format!("group_{}",row.id),"createdAt":helpers::iso8601(row.created_at),"updatedAt":helpers::iso8601(row.updated_at)})
}

fn category(cat: &db::GroupCategoryRow, can_sis: bool) -> Value {
    json!({"__typename":"GroupSet","id":helpers::encode_relay_id("GroupSet",cat.id),"_id":cat.id.to_string(),
        "name":cat.name,"nonCollaborative":cat.non_collaborative,"memberLimit":cat.group_limit,
        "selfSignup":cat.self_signup.as_deref().unwrap_or("disabled"),"autoLeader":cat.auto_leader,
        "sisId": can_sis.then_some(cat.sis_source_id.as_deref()).flatten()})
}

pub(super) async fn create_set(
    req: &GqlRequest,
    field: &Sel,
    mut input: Value,
    payload: &mut Value,
) -> Result<(), Outcome> {
    let kind = match input["contextType"].as_str() {
        Some("course") => "Course",
        Some("account") => "Account",
        _ => return Err(localized(req, field, "invalid context type").await),
    };
    let raw = helpers::id_text(&input["contextId"]);
    let id = crate::api::find::where_id(&raw).unwrap_or(crate::api::find::NO_ROW);
    let Some(ctx) = gc::load_context_obj(&req.call, kind, id)
        .await
        .map_err(Err)?
    else {
        return Err(localized(req, field, "context not found").await);
    };
    let me = Some(UserId(req.user_id));
    let root_id = AccountId(ctx.root_account_id());
    let mut scope = ctx.scope(Some(req.user_id));
    if !scope.accounts.contains(&root_id) {
        scope.accounts.push(root_id);
    }
    let mut perm = Perm::load(&req.call, &scope).await.map_err(Err)?;
    let right = if input["nonCollaborative"] == true {
        "manage_tags_add"
    } else {
        "manage_groups_add"
    };
    let (allowed, can_list, can_sis) = perm
        .ask(|p| {
            let root = p.account(root_id);
            (
                ctx.grants(p, me, right),
                ctx.grants_any(
                    p,
                    me,
                    &[
                        "manage_groups_add",
                        "manage_groups_manage",
                        "manage_groups_delete",
                    ],
                ),
                p.grants(root, me, "read_sis") || p.grants(root, me, "manage_sis"),
            )
        })
        .await
        .map_err(Err)?;
    if !allowed {
        return Err(settings::failure(
            req,
            field,
            "Insufficient permissions to create group set",
        ));
    }
    if input["enableAutoLeader"] == true && input["autoLeaderType"].is_null() {
        return Err(Err(Fallback::nil_method("downcase")));
    }
    let params = crate::api::Params::default().with_json(
        input
            .as_object()
            .into_iter()
            .flatten()
            .map(|(k, v)| (crate::inflector::underscore(k), v.clone()))
            .collect(),
    );
    let parsed =
        writes::parse_cat_params(&req.call, &params, ctx.as_course().is_some(), false, false)
            .await
            .map_err(Err)?;
    let pool = req.call.ctx.app.db.default_pool();
    if !writes::category_errors(pool, &ctx, &parsed)
        .await
        .map_err(Err)?
        .is_empty()
    {
        return Err(settings::failure(req, field, "Unable to create group set"));
    }
    let (cat, _) = writes::save_category(
        &req.call,
        &ctx,
        &parsed,
        None,
        req.call.ctx.clock.now_naive(),
    )
    .await
    .map_err(|e| Err(Fallback::after_write(e)))?;
    input["contextId"] = json!(raw);
    input["contextType"] = json!(kind);
    super::super::audit::log(
        req,
        "CreateGroupSet",
        &input,
        &[(cat.root_account_id, format!("group_category_{}", cat.id))],
    )
    .await
    .map_err(Err)?;
    let mut value = category(&cat, can_sis);
    if field.children.iter().any(|c| {
        c.name == "groupSet"
            && c.children
                .iter()
                .any(|k| matches!(k.name.as_str(), "groups" | "singleTag"))
    }) {
        let rows = db::list_category_groups(pool, cat.id)
            .await
            .map_err(|e| Err(Fallback::after_write(e)))?;
        value["singleTag"] = json!(rows.len() == 1 && rows[0].name == cat.name);
        if can_list {
            let mut conn = pool
                .acquire()
                .await
                .map_err(|e| Err(Fallback::after_write(e)))?;
            let sizes = db::category_active_groups_with_sizes(&mut conn, cat.id)
                .await
                .map_err(|e| Err(Fallback::after_write(e)))?;
            value["groups"] = Value::Array(
                rows.iter()
                    .map(|g| {
                        group(
                            g,
                            sizes
                                .iter()
                                .find(|s| s.0 == g.id)
                                .map_or(0, |s| s.2 as usize),
                        )
                    })
                    .collect(),
            );
        }
    }
    payload["groupSet"] = value;
    Ok(())
}

pub(super) async fn create_group(
    req: &GqlRequest,
    field: &Sel,
    mut input: Value,
    payload: &mut Value,
) -> Result<(), Outcome> {
    let fail = |msg: &str| settings::failure(req, field, msg);
    let id = helpers::prepared_find_id(
        req,
        &helpers::id_text(&input["groupSetId"]),
        "GroupSet",
        &field.key,
    )?;
    let pool = req.call.ctx.app.db.default_pool();
    let error = |e| Err(db_err(e));
    let cat = db::group_categories_by_ids(pool, &[id])
        .await
        .map_err(error)?
        .pop()
        .ok_or_else(|| fail("not found"))?;
    let ctx = gc::load_context_obj(
        &req.call,
        cat.context_type.as_deref().unwrap_or_default(),
        cat.context_id.unwrap_or_default(),
    )
    .await
    .map_err(Err)?
    .ok_or_else(|| Err(Fallback::nil_method("grants_right?")))?;
    let me = Some(UserId(req.user_id));
    let root_id = AccountId(cat.root_account_id);
    let mut scope = ctx.scope(Some(req.user_id));
    if !scope.accounts.contains(&root_id) {
        scope.accounts.push(root_id);
    }
    let mut perm = Perm::load(&req.call, &scope).await.map_err(Err)?;
    let (can_add, can_sis) = perm
        .ask(|p| {
            let root = p.account(root_id);
            (
                ctx.grants(p, me, "manage_groups_add"),
                p.grants(root, me, "read_sis") || p.grants(root, me, "manage_sis"),
            )
        })
        .await
        .map_err(Err)?;
    if !can_add {
        return Err(fail("not found"));
    }
    let tag = input["nonCollaborative"] == true;
    if tag {
        if !gc::account_allows_diff_tags(&req.call, ctx.account_id())
            .await
            .map_err(Err)?
        {
            return Err(fail(
                "cannot create non-collaborative groups when the differentiation tags feature flag is disabled",
            ));
        }
        if !perm
            .ask(|p| ctx.grants(p, me, "manage_tags_add"))
            .await
            .map_err(Err)?
        {
            return Err(fail(
                "insufficient permissions to create non-collaborative groups",
            ));
        }
    } else if cat.non_collaborative {
        return Err(fail(
            "cannot create collaborative groups in a non-collaborative group set",
        ));
    }
    let name = input["name"].as_str().unwrap_or_default();
    let mut errors = Vec::new();
    if tag {
        if ctx.as_course().is_none() {
            errors.push((
                None,
                "Non-collaborative groups must belong to a course".to_string(),
            ));
        }
        if db::count_active_non_collab_in_category(pool, id)
            .await
            .map_err(error)?
            >= 10
        {
            errors.push((None, "Variant limit reached for tag".to_string()));
        }
        if db::count_course_diff_tags(pool, ctx.id())
            .await
            .map_err(error)?
            >= 40
        {
            errors.push((
                None,
                "You have reached the tag limit for this course".to_string(),
            ));
        }
    }
    if name.trim().is_empty() {
        errors.push((Some("name"), "Name is required".to_string()));
    } else if name.chars().count() > 255 {
        errors.push((Some("name"), "Enter a shorter group name".to_string()));
    }
    if let Some(course) = ctx.as_course()
        && course.horizon_course
        && gc::feature_enabled(
            &req.call,
            canvas_db::feature_flags::ContextRef::Account(course.account_id),
            "horizon_course_setting",
        )
        .await
        .map_err(Err)?
    {
        errors.push((Some("groups"), "Groups are not supported".to_string()));
    }
    if !errors.is_empty() {
        payload["errors"] = val_errors_json(&errors);
        return Ok(());
    }
    let now = req.call.ctx.clock.now_naive();
    let mut tx = pool.begin().await.map_err(error)?;
    let row = db::insert_group(
        &mut tx,
        &db::NewGroup {
            name,
            description: None,
            context_type: ctx.kind(),
            context_id: ctx.id(),
            account_id: ctx.account_id(),
            root_account_id: ctx.root_account_id(),
            group_category_id: Some(id),
            join_level: "invitation_only",
            is_public: false,
            max_membership: cat.group_limit,
            storage_quota: None,
            sis_source_id: None,
            non_collaborative: tag,
            uuid: &gc::generate_uuid(),
            now,
        },
    )
    .await
    .map_err(error)?;
    db::touch_context(&mut tx, ctx.kind(), ctx.id(), now)
        .await
        .map_err(error)?;
    tx.commit().await.map_err(error)?;
    writes::refresh_group_discussion_topics(pool, id, &[row.id], now)
        .await
        .map_err(Err)?;
    input["groupSetId"] = json!(id.to_string());
    if input.get("nonCollaborative").is_none() {
        input["nonCollaborative"] = json!(false);
    }
    super::super::audit::log(
        req,
        "CreateGroupInSet",
        &input,
        &[(row.root_account_id, format!("group_{}", row.id))],
    )
    .await
    .map_err(Err)?;
    payload["group"] = group(&row, 0);
    payload["group"]["groupCategory"] = category(&cat, can_sis);
    Ok(())
}
