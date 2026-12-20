//! QueryType course, instructor and notification collections.
use super::super::super::ops_dashboard;
use super::{Fallback, GqlRequest, Op, Sel, Value, argument, db_err, helpers, ops_reads, settings};
use serde_json::json;

pub(super) fn supported(field: &Sel) -> bool {
    if field.name == "accountNotifications" {
        return field.sub
            && field.args.iter().all(|(k, _)| k == "accountId")
            && field.children.iter().all(|c| !c.sub && c.args.is_empty());
    }
    if field.name == "courseInstructorsConnection" {
        return field.sub
            && field.args.iter().any(|(k, _)| k == "courseIds")
            && field
                .args
                .iter()
                .all(|(k, _)| matches!(k.as_str(), "courseIds" | "first" | "after"));
    }
    field.sub
        && field.children.iter().all(|c| {
            !c.sub && c.args.is_empty() && matches!(c.name.as_str(), "__typename" | "id" | "_id")
        })
        && match field.name.as_str() {
            "courses" => matches!(field.args.as_slice(), [(k,_)] if k=="ids"),
            _ => false,
        }
}

pub(super) async fn resolve(
    req: &GqlRequest,
    op: &Op,
    field: &Sel,
    errors: &mut Vec<Value>,
) -> Result<Value, Fallback> {
    let pool = req.call.ctx.app.db.default_pool();
    let arg = |name: &str| {
        field
            .args
            .iter()
            .find(|(k, _)| k == name)
            .and_then(|(_, v)| argument(req, op, v))
    };
    let node = |kind: &str, id: i64| {
        settings::select(
            field,
            &json!({"__typename":kind,"id":helpers::encode_relay_id(kind,id),"_id":id.to_string()}),
        )
    };
    if field.name == "accountNotifications" {
        let id = match arg("accountId").filter(|v| !v.is_null()) {
            Some(v) => crate::api::find::where_id(&helpers::id_text(&v))
                .unwrap_or(crate::api::find::NO_ROW),
            None => req.call.ctx.domain_root_account.id,
        };
        let Some(account) = canvas_db::accounts_rows::find_account(pool, id)
            .await
            .map_err(db_err)?
        else {
            return Ok(json!([]));
        };
        let site = canvas_db::accounts::special(pool, "site_admin")
            .await
            .map_err(db_err)?
            .map(|r| r.id);
        let rows = crate::routes::accounts::notifications_for_user_and_account(
            &req.call.ctx,
            req.user_id,
            &account,
            false,
        )
        .await?;
        let ids: Vec<_> = rows.iter().map(|n| n.account_id).collect();
        let names = canvas_db::graphql_dashboard::account_names_by_ids(pool, &ids)
            .await
            .map_err(Fallback::after_write)?;
        let mut result = Vec::new();
        for n in rows {
            let is_site = Some(n.account_id) == site;
            let name = if is_site {
                Value::Null
            } else {
                json!(
                    names
                        .iter()
                        .find(|r| r.id == n.account_id)
                        .and_then(|r| r.name.as_ref())
                )
            };
            let mut obj = ops_dashboard::notification_fields(&n, name, is_site, true);
            obj.insert("accountId".into(), json!(n.account_id.to_string()));
            obj.insert("icon".into(), json!(n.icon));
            obj.insert("createdAt".into(), helpers::opt_iso8601(n.created_at));
            obj.insert("updatedAt".into(), helpers::opt_iso8601(n.updated_at));
            result.push(settings::select(field, &Value::Object(obj)));
        }
        return Ok(Value::Array(result));
    }
    let mut courses: Vec<(i64, String)> = Vec::new();
    let instructors = field.name == "courseInstructorsConnection";
    let raw = arg(if instructors { "courseIds" } else { "ids" });
    let values = helpers::list_items(raw.as_ref());
    let mut ids = Vec::new();
    for item in values {
        let text = helpers::id_text(item);
        match helpers::prepare_relay_or_legacy_id(&text, "Course") {
            helpers::Prepared::Id(key) => {
                if let Some(id) = crate::api::find::where_id(&key) {
                    ids.push(id)
                }
            }
            helpers::Prepared::WrongType => return Err(helpers::prepared_list_error()),
            helpers::Prepared::InvalidInput => {
                errors.push(helpers::invalid_input_error(
                    &req.raw_query,
                    &[&field.key],
                    &text,
                ));
                return Ok(Value::Null);
            }
        }
    }
    if instructors {
        let mut allowed = if req.authenticated {
            canvas_db::graphql_dashboard::participating_course_ids(pool, req.user_id)
                .await
                .map_err(db_err)?
        } else {
            Vec::new()
        };
        if !values.is_empty() {
            allowed.retain(|id| ids.contains(id));
        }
        let rows = if allowed.is_empty() {
            Vec::new()
        } else {
            canvas_db::graphql_dashboard::course_instructors(
                pool,
                &allowed,
                &["TeacherEnrollment", "TaEnrollment"],
                req.call.ctx.clock.now_naive(),
            )
            .await
            .map_err(db_err)?
        };
        let connection = ops_dashboard::instructor_connection(
            req,
            &rows,
            arg("first").as_ref().and_then(Value::as_i64),
            arg("after").as_ref().and_then(Value::as_str),
            true,
            true,
        )
        .await?;
        return Ok(settings::select(field, &connection));
    }
    let error = if raw.as_ref().is_none_or(Value::is_null) {
        Some("Must specify exactly one of ids or sisIds")
    } else if values.len() > 100 {
        Some("Cannot request more than 100 courses at once")
    } else {
        None
    };
    if let Some(message) = error {
        errors.push(json!({"message":message,"locations":[{"line":field.pos.line,"column":field.pos.column}],"path":[field.key]}));
        return Ok(Value::Null);
    }
    if !req.authenticated {
        return Ok(Value::Null);
    }
    ids.sort_unstable();
    ids.dedup();
    for id in ids {
        if let Some(c) = canvas_db::graphql_rows::find_course(pool, id)
            .await
            .map_err(db_err)?
            && ops_reads::course_rights_pair(req, id, "read", "read_as_admin")
                .await?
                .0
        {
            courses.push((id, c.name.unwrap_or_default()));
        }
    }
    if courses.len() > 1 {
        let nicknames = canvas_db::courses_rows::user_course_nicknames(pool, req.user_id)
            .await
            .map_err(db_err)?;
        for (id, name) in &mut courses {
            if let Some((_, nick)) = nicknames.iter().find(|(key, _)| key == &id.to_string()) {
                *name = nick.clone();
            }
        }
        let labels: Vec<_> = courses.iter().map(|(_, name)| name.clone()).collect();
        let order = canvas_db::users_rows::icu_order(pool, &labels)
            .await
            .map_err(db_err)?;
        courses.sort_by_key(|(_, name)| order.iter().position(|s| s == name));
    }
    Ok(Value::Array(
        courses
            .into_iter()
            .map(|(id, _)| node("Course", id))
            .collect(),
    ))
}
