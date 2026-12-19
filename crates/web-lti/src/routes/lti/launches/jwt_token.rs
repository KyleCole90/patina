//! `GET /api/lti/courses/:course_id/jwt_token` (`external_tools#jwt_token`):
//! a launch's non-OAuth params (the login form for 1.3), plus `consumer_key` and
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
        jwt_token(&e, ContextKind::Course(course)).await
    })
    .await
}

pub(crate) async fn jwt_token(e: &Env<'_>, ctx: ContextKind) -> Outcome {
    let call = e.call;
    // `Lti::ToolFinder.from_url(params[:tool_launch_url], @context, preferred_tool_id: params[:tool_id])`
    let Some(url) = call.params.get("tool_launch_url").filter(|u| !u.is_empty()) else {
        return e.render(ApiError::NotFound);
    };
    let preferred = match call.params.get("tool_id").filter(|s| !s.is_empty()) {
        Some(raw) => Some(e.local_id(raw)?),
        None => None,
    };
    let (tools, root_account_id, return_url) = match &ctx {
        ContextKind::Course(course) => {
            let chain = db::account_chain(e.pool, course.account_id).await?;
            let account_ids: Vec<i64> = chain.iter().map(|a| a.id).collect();
            let tools = launch_candidates(e.pool, Some(course.id), &account_ids).await?;
            (tools, course.root_account_id, format!("{}/courses/{}", call.origin, crate::shard::to_param(course.id)))
        }
        ContextKind::Account(account) => {
            let chain = db::account_chain(e.pool, account.id).await?;
            let account_ids: Vec<i64> = chain.iter().map(|a| a.id).collect();
            let tools = launch_candidates(e.pool, None, &account_ids).await?;
            let root_id = account.root_account_id.filter(|r| *r != 0).unwrap_or(account.id);
            (tools, root_id, format!("{}/accounts/{}", call.origin, account.id))
        }
    };
    let Some(tool) = find_tool_from_url(&tools, url, preferred) else {
        return e.render(ApiError::NotFound);
    };
    let settings = parse_settings(tool.settings.as_deref())?;
    if tool.lti_version == "1.3" {
        let (name, label, opaque) = match &ctx {
            ContextKind::Course(c) => (c.name.clone(), c.course_code.clone(), c.lti_context_id.clone()),
            ContextKind::Account(a) => (a.name.clone(), None, a.lti_context_id.clone()),
        };
        let launch_ctx = eula::LaunchCtx {
            kind: ctx.db_type(), id: ctx.id(), name, label, lti_context_id: opaque,
            account_id: ctx.account_id(), root_account_id,
        };
        let spec = resource_link::CourseLaunch {
            student: None,
            parent_frame_context: None,
            placement: None,
            target_link_uri: tool.url.clone().unwrap_or_default(),
            return_url: &return_url,
            tag_id: None,
            assignment: None,
            resource_link: None,
            link_tag_title: None,
        };
        let host = call.ctx.test_host.as_deref().unwrap_or("localhost");
        let form = resource_link::context_login(&call.ctx, &call.params, None, host, &call.origin, &launch_ctx, &tool, &settings, spec).await?;
        let mut claims = Map::new();
        for (key, value) in form.params {
            // The HTML form stringifies client_id, while the JWT preserves its integer type.
            let value = if key == "client_id" { json!(api::paginate::ruby_to_i(&value)) } else { Value::String(value) };
            claims.insert(key, value);
        }
        return Ok(signed_token(call, &tool, claims));
    }
    let tz_iana = preflight_custom_fields_ctx(&call.ctx, &settings, None, true).await?;
    // `default_launch_url(nil)`: the tool's url
    let effective_url = tool.url.as_deref().unwrap_or_default();
    let key = call.ctx.app.encryption_keys.current();
    let link_code = match &ctx {
        ContextKind::Course(course) => match course.lti_context_id.clone() {
            Some(id) => id,
            None => {
                let computed = hmac_sha1_hex(&format!("course_{}", canvas_db::shards::global_id(e.shard, course.id)), key);
                db::set_course_lti_context_id(e.pool, course.id, &computed, call.ctx.clock.now_naive()).await?;
                computed
            }
        },
        ContextKind::Account(account) => match account.lti_context_id.clone() {
            Some(id) => id,
            None => {
                let computed = hmac_sha1_hex(&format!("account_{}", canvas_db::shards::global_id(e.shard, account.id)), key);
                db::set_account_lti_context_id(e.pool, account.id, &computed, call.ctx.clock.now_naive()).await?;
                computed
            }
        },
    };
    let (scheme, host) = call.origin.split_once("://").expect("api::Call builds origin as scheme://host");
    let lr = LaunchReq { shell: None, params: &call.params, assignment_id: None, tag_id: None, ctx: &call.ctx, host, scheme, student: None, content: None, selection: call.params.get("selection") };
    let shape = LaunchShape { resource_link_id: &link_code, resource_link_title: &tool.name, resource_type: None };
    let params = match &ctx {
        ContextKind::Course(course) => {
            lti1_html_params(&lr, LtiContext::Course(course), &tool, &settings, effective_url, &link_code, &return_url, &shape, e.shard, &tz_iana).await?
        }
        ContextKind::Account(account) => {
            let lti_account = LtiAccount {
                id: account.id,
                name: account.name.clone(),
                root_account_id,
                sis_source_id: db::account_sis_source_id(e.pool, account.id).await?,
            };
            lti1_html_params(&lr, LtiContext::Account(&lti_account), &tool, &settings, effective_url, &link_code, &return_url, &shape, e.shard, &tz_iana).await?
        }
    };
    let disable_post_only = e.account_flag(root_account_id, "disable_lti_post_only").await?
        || settings.get("oauth_compliant").and_then(Value::as_bool).unwrap_or(false);
    let now = call.ctx.clock.now().timestamp();
    if effective_url.is_empty() {
        return Err(Fallback::raised("RuntimeError", "URL required for generating LTI content".into()));
    }
    let Some(signed) = sign_lti1_post_params(params, effective_url, &tool.consumer_key, &tool.shared_secret, disable_post_only, now, &random_hex(24)) else {
        return Ok(call.json(json!({"error": "There was an error generating the tool launch"})));
    };
    // `launch.params.reject { |p| p.starts_with?("oauth_") }` (sorted, as the
    // signed body lists them), then `consumer_key` and `iat`
    let kept: BTreeMap<String, String> = signed.into_iter().filter(|(k, _)| !k.starts_with("oauth_")).collect();
    let mut claims = Map::new();
    for (k, v) in kept {
        claims.insert(k, Value::String(v));
    }
    Ok(signed_token(call, &tool, claims))
}

fn signed_token(call: &api::Call, tool: &ExternalToolRow, mut claims: Map<String, Value>) -> Response {
    let now = call.ctx.clock.now().timestamp();
    claims.insert("consumer_key".into(), json!(tool.consumer_key));
    claims.insert("iat".into(), json!(now));
    let token = sign_jwt_hs256(&Value::Object(claims), &tool.shared_secret);
    call.json(json!({ "jwt_token": token }))
}
