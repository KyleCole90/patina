//! IMS LTI 2 registration, update and resource launches.
use super::super::{crypto, ims_services};
use super::*;
use db::messages::{LaunchMessage, Target};

type Fields = Vec<(String, String)>;

pub(in crate::routes::lti) enum Action {
    Register(String),
    Update(i64),
    Basic(i64),
    Resource(String),
}

/// Same RedisCacheStore entry read by ims_services::registration_request.
/// Rails uses the NullStore in test and a one-hour expiry elsewhere.
fn remember(req: &page::Req, ctx: &ContextKind, shard: i64, key: &str, password: &str, url: &str) {
    use canvas_core::marshal::{self, Encoding, RHash, Value as M};
    if req.ctx.app.test_mode {
        return;
    }
    let gid = canvas_db::shards::global_id(shard, ctx.id());
    let key = format!("rails80:lti_registration_request/{}/{gid}/{key}", ctx.db_type());
    let data = M::Hash(
        RHash {
            entries: vec![
                (M::Symbol("reg_password".into()), M::str(password, Encoding::Utf8)),
                (M::Symbol("registration_url".into()), M::str(url, Encoding::Utf8)),
            ],
            default: None,
        }
        .into(),
    );
    let mut body = b"\x00\x04\x08[\x07".to_vec();
    body.extend_from_slice(&marshal::encode(&data)[2..]);
    let expiry = (req.ctx.clock.now().timestamp() + 3600).to_string();
    body.extend_from_slice(&[b'f', expiry.len() as u8 + 5]);
    body.extend_from_slice(expiry.as_bytes());
    if let Some(mut redis) = RedisClient::connect() {
        let _ = redis.set_ex(&key, &body, 3600);
    }
}

pub(in crate::routes::lti) async fn launch(req: page::Req, ctx: ContextKind, action: Action, xhr: bool) -> Outcome {
    let pool = req.ctx.app.db.default_pool();
    let shell = launch_shell(&req).await?;
    let shard = canvas_db::default_shard_id(pool).await?;
    let path = format!("{}/{}", ctx.url_segment(), ctx.id());
    let base = req.base_url();
    let api = format!("{base}/api/lti/{path}");
    let at = || Fallback::not_found_at(page::error_pages::ErrorAt::new(ctx.db_type(), ctx.id(), None));
    let registration = |fields: &mut Fields| {
        fields.push(("tc_profile_url".into(), format!("{api}/tool_consumer_profile")));
        fields.push((
            "launch_presentation_return_url".into(),
            format!("{base}/{path}/lti/registration_return"),
        ));
    };
    let mut fields = Fields::new();
    let (url, label, handler, borderless) = if let Action::Register(url) = action {
        let key = random_uuid_v4();
        let password = random_uuid_v4();
        let root = db::find_account(pool, ctx.root_account_id()).await?.ok_or_else(at)?;
        remember(&req, &ctx, shard, &key, &password, &url);
        fields.push(("lti_message_type".into(), "ToolProxyRegistrationRequest".into()));
        fields.push(("lti_version".into(), "LTI-2p0".into()));
        fields.push(("reg_key".into(), key.clone()));
        fields.push(("reg_password".into(), password));
        registration(&mut fields);
        fields.push(("tool_proxy_guid".into(), key));
        fields.push(("tool_proxy_url".into(), format!("{api}/tool_proxy")));
        fields.push(("launch_presentation_document_target".into(), "iframe".into()));
        fields.push(("oauth2_access_token_url".into(), format!("{api}/authorize")));
        fields.push(("ext_tool_consumer_instance_guid".into(), root.lti_guid.unwrap_or_default()));
        fields.push(("ext_api_domain".into(), shell.default_host.clone()));
        (url, "Register Tool".into(), None, true)
    } else {
        let target = match &action {
            Action::Basic(id) => Target::Basic(*id),
            Action::Update(id) => Target::Update(*id),
            Action::Resource(link) => Target::Resource(link),
            Action::Register(_) => unreachable!(),
        };
        let (mh, link) = db::messages::resolve(pool, ctx.db_type(), ctx.id(), ctx.account_id(), target)
            .await?
            .ok_or_else(at)?;
        let proxy = db::find_tool_proxy_by_id(pool, mh.tool_proxy_id).await?.ok_or_else(at)?;
        let raw = ims_services::parse_raw_data(&proxy.raw_data)?;
        let url = link
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(|| mh.launch_path.clone());
        if host_of_url(&url) != host_of_url(&mh.launch_path) {
            let body = json!({"errors": {"invalid_launch_url": {
                "message": "resource url must match the resource handler's domain"
            }}});
            let response = (StatusCode::BAD_REQUEST, [(header::CONTENT_TYPE, "application/json; charset=utf-8")], body.to_string()).into_response();
            return Ok(super::super::web_index::cache_buster(xhr, response));
        }
        let update = matches!(action, Action::Update(_));
        if update {
            fields.push(("lti_message_type".into(), "ToolProxyUpdateRequest".into()));
            fields.push(("lti_version".into(), "LTI-2p0".into()));
            registration(&mut fields);
            fields.push(("launch_presentation_document_target".into(), "iframe".into()));
        } else {
            if proxy.workflow_state != "active" {
                return Err(at());
            }
            let link = match action {
                Action::Resource(link) => Some(link),
                _ => None,
            };
            fields = basic_fields(&req, &shell, &ctx, &mh, &raw, link, shard).await?;
        }
        fields = sign(&req, &proxy, &raw, &url, fields).ok_or_else(|| invalid_launch_url(&url))?;
        if !update && let Some(login) = &req.ctx.login {
            db::log_asset_user_access_in(
                pool,
                login.user.id,
                ctx.db_type(),
                ctx.id(),
                ctx.root_account_id(),
                &format!("lti/tool_proxy_{}", proxy.id),
                "external_tools",
                "external_tools",
                proxy.name.as_deref(),
                req.ctx.clock.now_naive(),
            )
            .await?;
        }
        (url, mh.name.unwrap_or_default(), (!update).then_some(mh.id), update)
    };
    let display = if borderless {
        "borderless"
    } else {
        req.params.get("display").unwrap_or_default()
    };
    let mut page = Page::default();
    page.js_env_from_view = true;
    page.active_tab = handler.map(|id| format!("lti/message_handler_{id}").into());
    let page = match ctx {
        ContextKind::Course(c) => CourseShell::load(&req, &shell, c.id, &[]).await?.page(page),
        ContextKind::Account(a) => AccountShell::load(&req, &shell, a.id, &[]).await?.page(page),
    };
    render(&req, &shell, page, &label, &url, &fields, None, display, None)
        .await
        .map_err(Fallback::after_write)
}

fn sign(req: &page::Req, proxy: &db::ToolProxyRow, raw: &Value, url: &str, mut fields: Fields) -> Option<Fields> {
    let profiles = &raw["tool_profile"]["security_profile"];
    let now = req.ctx.clock.now().timestamp();
    if profiles
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or(std::slice::from_ref(profiles))
        .iter()
        .any(|p| p["security_profile_name"] == "lti_jwt_message_security")
    {
        let mut ims = json!({"custom":{}, "ext":{}});
        for (k, v) in fields {
            if let Some(name) = k.strip_prefix("custom_") {
                ims["custom"][name] = json!(v);
            } else if let Some(name) = k.strip_prefix("ext_") {
                ims["ext"][name] = json!(v);
            } else if k == "roles" {
                ims[k] = json!(v.split(',').collect::<Vec<_>>());
            } else {
                ims[k] = json!(v);
            }
        }
        let payload = json!({"iss":req.host.split(':').next(),"sub":proxy.guid,"aud":url,"iat":now,"exp":now+300,
            "jti":random_uuid_v4(),"org.imsglobal.lti.message":ims});
        return Some(vec![("jwt".into(), crypto::sign_jwt_hs256(&payload, &proxy.shared_secret))]);
    }
    let mut params: BTreeMap<_, _> = fields.iter().cloned().collect();
    params.insert("oauth_callback".to_string(), "about:blank".to_string());
    let signed = sign_lti1_post_params(params, url, &proxy.guid, &proxy.shared_secret, true, now, &random_hex(16))?;
    let mut result: Fields = [
        "oauth_callback",
        "oauth_consumer_key",
        "oauth_nonce",
        "oauth_signature_method",
        "oauth_timestamp",
        "oauth_version",
        "oauth_signature",
    ]
    .into_iter()
    .map(|k| (k.into(), signed[k].clone()))
    .collect();
    result.append(&mut fields);
    Some(result)
}

async fn basic_fields(
    req: &page::Req,
    shell: &Shell,
    ctx: &ContextKind,
    mh: &LaunchMessage,
    raw: &Value,
    link: Option<String>,
    shard: i64,
) -> Result<Fields, Fallback> {
    let pool = req.ctx.app.db.default_pool();
    let login = req.ctx.login.as_ref().ok_or(Fallback::NOT_FOUND)?;
    let user = &login.user;
    let gid = |id: i64| canvas_db::shards::global_id(shard, id);
    let secret = req.ctx.app.encryption_keys.current();
    let secure = req
        .params
        .get("secure_params")
        .and_then(|token| crypto::decode_canvas_jwt(token, req.ctx.clock.now(), false).ok());
    let assignment = secure
        .as_ref()
        .and_then(|c| c.get("lti_assignment_id"))
        .and_then(Value::as_str);
    let link = link.or_else(|| assignment.map(str::to_owned)).unwrap_or_else(|| {
        let mut text = format!("{}_{},MessageHandler_{}", ctx.db_type(), gid(ctx.id()), gid(mh.id));
        if let Some(fragment) = req.params.get("resource_link_fragment") {
            text.push(',');
            text.push_str(fragment);
        }
        hmac_sha1_hex(&text, secret)
    });
    let course = match ctx {
        ContextKind::Course(c) => Some((c.id, c.name.as_str(), c.course_code.as_deref())),
        _ => None,
    };
    let course_id = course.map(|v| v.0);
    let title = match ctx {
        ContextKind::Course(c) => &c.name,
        ContextKind::Account(a) => &a.name,
    };
    let profile = canvas_db::lti13_launch::user(pool, user.id).await?.ok_or(Fallback::NOT_FOUND)?;
    let vars = variables::Vars13::launch(
        user.id,
        user.name.as_deref(),
        profile.sortable_name.as_deref(),
        course,
        title,
        ctx.account_id(),
        ctx.root_account_id(),
        shard,
        &shell.default_host,
    );
    let computed = hmac_sha1_hex(&format!("user_{}", gid(user.id)), secret);
    let opaque = user_opaque_identifier(pool, user.id, ctx.db_type(), ctx.id(), computed, req.ctx.clock.now_naive()).await?;
    let mut params = Map::new();
    let mut custom = Map::new();
    let decode = |s: Option<&str>| s.map(ims_services::parse_raw_data).transpose().map(|v| v.unwrap_or_default());
    let capabilities = decode(mh.capabilities.as_deref())?;
    let parameters = decode(mh.parameters.as_deref())?;
    let mut names = raw["enabled_capability"]
        .as_array()
        .into_iter()
        .flatten()
        .chain(capabilities.as_array().into_iter().flatten())
        .filter_map(Value::as_str)
        .collect::<Vec<_>>();
    let enabled = names.len();
    names.extend(
        parameters
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|p| p["variable"].as_str()),
    );
    let mut expanded = Map::new();
    for (index, name) in names.into_iter().enumerate() {
        let field = match name {
            "Context.title" => "context_title",
            "Context.id" => "context_id",
            "User.id" => "user_id",
            "Membership.role" => "roles",
            "Person.name.full" => "lis_person_name_full",
            "Person.name.given" => "lis_person_name_given",
            "Person.name.family" => "lis_person_name_family",
            "Person.email.primary" => "lis_person_contact_email_primary",
            "Person.sourcedId" => "lis_person_sourcedid",
            "CourseOffering.sourcedId" => "lis_course_offering_sourcedid",
            "Message.documentTarget" => "launch_presentation_document_target",
            "Message.locale" => "launch_presentation_locale",
            "ToolConsumerInstance.guid" => "tool_consumer_instance_guid",
            "com.instructure.contextLabel" => "context_label",
            "com.instructure.Assignment.anonymous_grading" => "com_instructure_assignment_anonymous_grading",
            _ => "",
        };
        if index < enabled && field.is_empty() {
            continue;
        }
        let value = match name {
            "User.id" => json!(opaque),
            "Message.documentTarget" => json!("iframe"),
            "Message.locale" => json!(shell.locale),
            "Person.email.primary" => json!(canvas_db::lti13_launch::email(pool, user.id).await?),
            "Person.sourcedId" => json!(
                canvas_db::lti13_launch::sis_pseudonym(pool, user.id, course_id, ctx.root_account_id())
                    .await?
                    .and_then(|p| p.sis_user_id)
            ),
            "CourseOffering.sourcedId" if course_id.is_some() => {
                json!(canvas_db::lti13_launch::course_sis_source_id(pool, ctx.id()).await?)
            }
            "Membership.role" => json!(
                compute_lti_roles(pool, user.id, course_id, ctx.account_id(), ctx.root_account_id())
                    .await?
                    .roles
            ),
            "ToolConsumerInstance.guid" => {
                json!(db::find_account(pool, ctx.root_account_id()).await?.and_then(|a| a.lti_guid))
            }
            "Context.id" => {
                let context = match ctx {
                    ContextKind::Course(c) => eula::LaunchCtx::course(c),
                    ContextKind::Account(a) => eula::LaunchCtx {
                        kind: "Account",
                        id: a.id,
                        name: a.name.clone(),
                        label: None,
                        lti_context_id: a.lti_context_id.clone(),
                        account_id: a.id,
                        root_account_id: ctx.root_account_id(),
                    },
                };
                json!(eula::context_opaque_id(&req.ctx, &context, shard).await?)
            }
            _ => vars.expand(&json!(format!("${name}")))?,
        };
        if index < enabled && !value.is_null() && value != format!("${name}") {
            params.insert(field.into(), value.clone());
        }
        expanded.insert(name.into(), value);
    }
    for p in parameters.as_array().into_iter().flatten() {
        let Some(name) = p["name"].as_str() else { continue };
        let value = if !p["fixed"].is_null() && p["fixed"] != "" {
            p["fixed"].clone()
        } else {
            let variable = p["variable"].as_str().ok_or_else(|| Fallback::nil_method("[]"))?;
            expanded
                .get(variable)
                .filter(|v| !v.is_null())
                .cloned()
                .unwrap_or_else(|| json!(format!("${variable}")))
        };
        custom.insert(name.into(), value);
    }
    for (kind, id, resource) in [
        (None, None, None),
        (Some(ctx.db_type()), Some(ctx.id()), None),
        (Some(ctx.db_type()), Some(ctx.id()), Some(link.as_str())),
    ] {
        if let Some(setting) = db::find_tool_setting_by_scope(pool, mh.tool_proxy_id, kind, id, resource).await? {
            custom.extend(super::super::tool_settings::decode_custom(setting.custom.as_deref()));
        }
    }
    let mut fields: Fields = custom
        .into_iter()
        .filter_map(|(k, v)| v.as_str().map(|s| (format!("custom_{k}"), s.to_owned())))
        .collect();
    fields.push(("lti_message_type".into(), "basic-lti-launch-request".into()));
    fields.push(("lti_version".into(), "LTI-2p0".into()));
    fields.push(("resource_link_id".into(), link));
    fields.push(("user_id".into(), opaque));
    if let Some(id) = assignment {
        fields.push(("ext_lti_assignment_id".into(), id.to_owned()));
    }
    for k in [
        "roles",
        "context_id",
        "context_title",
        "context_label",
        "lis_person_name_given",
        "lis_person_name_family",
        "lis_person_name_full",
        "lis_person_contact_email_primary",
        "lis_person_sourcedid",
        "lis_course_offering_sourcedid",
        "launch_presentation_document_target",
        "launch_presentation_locale",
        "tool_consumer_instance_guid",
    ] {
        if let Some(Value::String(v)) = params.remove(k) {
            fields.push((k.to_string(), v));
        }
    }
    Ok(fields)
}

pub(super) async fn render(
    req: &page::Req,
    shell: &Shell,
    mut page: Page,
    label: &str,
    url: &str,
    fields: &Fields,
    form_id: Option<&str>,
    display: &str,
    analytics: Option<&str>,
) -> Outcome {
    let borderless = display == "borderless";
    page.title = Some(label.to_owned());
    page.js_bundles.push("external_tools_show");
    page.js_bundles.push("edit_rubric");
    page.borderless_lti = borderless;
    if !borderless {
        page.body_classes.push("ic-framed-lti-tool");
    }
    if let Some(id) = form_id {
        page.env.insert("LTI_TOOL_FORM_ID".into(), json!(id));
    }
    let delay_key = format!("interop_8200_delay_form_submit_{}", shell.global_id(shell.root.id));
    if let Some(delay) = canvas_db::settings::get(req.ctx.app.db.default_pool(), &delay_key)
        .await?
        .filter(|s| !s.is_empty())
    {
        page.env.insert("LTI_FORM_SUBMIT_DELAY".into(), json!(delay));
    }
    let host = host_of_url(url).unwrap_or_else(|| "unknown".into());
    page.content = render_lti_message_html(
        url,
        fields.iter().map(|(k, v)| (k, v)),
        form_id,
        &random_uuid_v4(),
        if borderless { "self" } else { "" },
        analytics.unwrap_or(&host),
        &path_of_url(url),
        "tool_launch",
        label,
        "100%",
        "100%",
    );
    page::render(req, shell, page).await
}
