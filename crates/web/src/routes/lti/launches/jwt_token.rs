//! `GET /api/lti/courses/:course_id/jwt_token` (`external_tools#jwt_token`):
//! a 1.1 launch's params, without the OAuth ones, plus `consumer_key` and
//! `iat`, as a JWT signed with the tool's shared secret.

use std::collections::BTreeMap;

use super::super::crypto::sign_jwt_hs256;
use super::*;

pub async fn course_jwt_token(State(app): State<AppState>, Path(course_id): Path<String>, req: Request) -> Response {
    api::serve(app, req, move |call| async move {
        let e = Env::new(&call).await?;
        let cid = e.local_id(path_id(&course_id)?)?;
        // `require_context`, then `require_access_to_context`
        let Some(course) = db::find_course(e.pool, cid).await? else {
            return e.render(ApiError::NotFound);
        };
        if course.workflow_state == "deleted" {
            return e.render(ApiError::NotFound);
        }
        if !e.grants_context(&ContextKind::Course(course.clone()), "read").await? {
            return e.render(e.unauthorized_error());
        }
        jwt_token(&e, course).await
    })
    .await
}

async fn jwt_token(e: &Env<'_>, course: db::CourseRow) -> Outcome {
    let call = e.call;
    if call.params.get("selection").is_some() {
        return Err(Fallback("jwt_token selection param"));
    }
    // `Lti::ToolFinder.from_url(params[:tool_launch_url], @context, preferred_tool_id: params[:tool_id])`
    let Some(url) = call.params.get("tool_launch_url").filter(|u| !u.is_empty()) else {
        return e.render(ApiError::NotFound);
    };
    let preferred = match call.params.get("tool_id").filter(|s| !s.is_empty()) {
        Some(raw) => Some(e.local_id(raw)?),
        None => None,
    };
    let chain = db::account_chain(e.pool, course.account_id).await?;
    let account_ids: Vec<i64> = chain.iter().map(|a| a.id).collect();
    let tools = db::list_active_tools_for_contexts(e.pool, &[course.id], &account_ids, &[]).await?;
    let Some(tool) = find_tool_from_url(&tools, url, preferred) else {
        return e.render(ApiError::NotFound);
    };
    if tool.lti_version != "1.1" {
        return Err(Fallback("jwt_token 1.3 tool"));
    }
    // `lis_person_contact_email_primary` and the public-only params
    if matches!(tool.workflow_state.as_str(), "public" | "email_only") {
        return Err(Fallback("jwt_token public tool"));
    }
    let settings = parse_settings(tool.settings.as_deref())?;
    if has_unported_html_variables(&settings, None) {
        return Err(Fallback("lti custom variable expansion"));
    }
    // `default_launch_url(nil)`: the tool's url
    let effective_url = tool.url.clone().filter(|s| !s.is_empty()).ok_or(Fallback("jwt_token tool without a url"))?;
    let key = call.ctx.app.encryption_keys.first().ok_or(Fallback("missing encryption key"))?;
    let link_code = match course.lti_context_id.clone() {
        Some(id) => id,
        None => {
            let computed = hmac_sha1_hex(&format!("course_{}", e.shard * IDS_PER_SHARD + course.id), key);
            db::set_course_lti_context_id(e.pool, course.id, &computed, call.ctx.clock.now_naive()).await?;
            computed
        }
    };
    let (scheme, host) = call.origin.split_once("://").ok_or(Fallback("request origin"))?;
    let lr = LaunchReq { ctx: &call.ctx, host, scheme };
    // `@return_url ||= url_for(@context)`
    let return_url = format!("{}/courses/{}", call.origin, course.id);
    let shape = LaunchShape { resource_link_id: &link_code, resource_link_title: &tool.name, resource_type: None };
    let params = lti1_html_params(&lr, &course, &tool, &settings, &effective_url, &link_code, &return_url, &shape, e.shard).await?;
    let disable_post_only = e.account_flag(course.root_account_id, "disable_lti_post_only").await?
        || settings.get("oauth_compliant").and_then(Value::as_bool).unwrap_or(false);
    let now = call.ctx.clock.now().timestamp();
    let signed = sign_lti1_post_params(params, &effective_url, &tool.consumer_key, &tool.shared_secret, disable_post_only, now, &random_hex(24))
        .ok_or(Fallback("invalid lti launch url"))?;
    // `launch.params.reject { |p| p.starts_with?("oauth_") }` (sorted, as the
    // signed body lists them), then `consumer_key` and `iat`
    let kept: BTreeMap<String, String> = signed.into_iter().filter(|(k, _)| !k.starts_with("oauth_")).collect();
    let mut claims = Map::new();
    for (k, v) in kept {
        claims.insert(k, Value::String(v));
    }
    claims.insert("consumer_key".into(), json!(tool.consumer_key));
    claims.insert("iat".into(), json!(now));
    let token = sign_jwt_hs256(&Value::Object(claims), &tool.shared_secret);
    Ok(call.json(json!({ "jwt_token": token })))
}
