//! Group and account contexts for ExternalToolsController launches.
use super::*;

pub(in crate::routes::lti) enum Context {
    Group(db::GroupRow),
    Account(db::AccountRow),
}

pub(in crate::routes::lti) async fn launch(
    req: page::Req,
    parts: &Parts,
    context: Context,
    raw: Option<String>,
    selection: bool,
) -> Outcome {
    let pool = req.ctx.app.db.default_pool();
    let shell = launch_shell(&req).await?;
    let shard = canvas_db::default_shard_id(pool).await?;
    let (c, course, path) = match &context {
        Context::Account(a) => (
            eula::LaunchCtx {
                kind: "Account",
                id: a.id,
                name: a.name.clone(),
                label: None,
                lti_context_id: a.lti_context_id.clone(),
                account_id: a.id,
                root_account_id: a.resolved_root_id(),
            },
            None,
            "accounts",
        ),
        Context::Group(g) => {
            let group = canvas_db::lti_ags::find_nrps_group(pool, g.id)
                .await?
                .ok_or(Fallback::NOT_FOUND)?;
            let course = (g.context_type == "Course").then_some(g.context_id);
            (
                eula::LaunchCtx {
                    kind: "Group",
                    id: g.id,
                    name: group.name,
                    label: None,
                    lti_context_id: group.lti_context_id,
                    account_id: g.account_id,
                    root_account_id: g.root_account_id,
                },
                course,
                "groups",
            )
        }
    };
    let back = format!("{}/{path}/{}", req.base_url(), crate::shard::to_param(c.id));
    let accounts: Vec<_> = db::account_chain(pool, c.account_id)
        .await?
        .into_iter()
        .map(|a| a.id)
        .collect();
    let retrieve = raw.is_none();
    let mut placement = req.params.get("placement").or_else(|| req.params.get("launch_type"));
    if selection {
        placement = Some(if req.params.has("homework") {
            "homework_submission"
        } else if req.params.has("editor") {
            "editor_button"
        } else {
            placement.unwrap_or("resource_selection")
        });
    } else if !retrieve {
        placement = Some(placement.unwrap_or(if c.kind == "Group" {
            "group_navigation"
        } else {
            "account_navigation"
        }));
    }
    let preferred = req.params.get("url").filter(|_| retrieve);
    let found = if let Some(raw) = raw {
        if let Some(res) = unverified_redirect(&req, &shell, &parts.headers, placement.unwrap_or_default()).await? {
            return Ok(res);
        }
        let tid = parse_local_id(&raw, shard).unwrap_or_default();
        let tools = db::list_active_tools_for_contexts(pool, course.as_slice(), &accounts, &[]).await?;
        let placements: Vec<_> = db::placements_for_tools(pool, &[tid])
            .await?
            .into_iter()
            .map(|(_, p)| p)
            .collect();
        let mut tool = tools.into_iter().find(|t| {
            t.id == tid
                && placement
                    .is_some_and(|p| super::super::settings::ALL_PLACEMENTS.contains(&p) && has_placement(t, &placements, p))
        });
        if tool.as_ref().is_some_and(|t| t.lti_version == "1.3")
            && account_flag_enabled(&req.ctx, c.root_account_id, "lti_registrations_next").await?
        {
            let paths = super::super::lti_apps::context_control_paths(&accounts, course);
            let available = db::context_control_available_deployment_ids(pool, &paths).await?;
            tool = tool.filter(|t| available.contains(&t.id));
        }
        tool
    } else if let Some(url) = preferred {
        ranked_launch_tool(&req, &shell, course, &accounts, c.root_account_id, url, None).await?
    } else {
        None
    };
    let Some(tool) = found else {
        let (key, default) = if retrieve {
            (
                "application.errors.invalid_external_tool",
                "Couldn't find valid settings for this link",
            )
        } else {
            (
                "application.errors.invalid_external_tool_id",
                "Couldn't find valid settings for this tool",
            )
        };
        let msg = crate::i18n::t(&shell.locale, key, default, &[]);
        return crate::routes::auth::session_cookie::flash_redirect(&req.ctx, &back, "error", &msg, true);
    };
    let p = placement.unwrap_or_default();
    let settings = parse_settings(tool.settings.as_deref())?;
    let message = extension_setting_prop(&tool, &settings, p, "message_type");
    let form_id = (u32::from_str_radix(&random_hex(4), 16).unwrap_or(0) % 1000).to_string();
    let return_url = if selection && tool.lti_version == "1.3" {
        let mut url = format!("{}/deep_linking_cancel?include_host=true", req.base_url());
        if let Some(key) = req.params.get("placement").or_else(|| req.params.get("launch_type")) {
            url.push_str("&placement=");
            url.push_str(key);
        }
        url
    } else if selection {
        format!("{back}/external_content/success/external_tool_dialog")
    } else if retrieve {
        back.clone()
    } else {
        format!("{back}/external_content/success/external_tool_redirect")
    };
    let mut page = match &context {
        Context::Account(a) => AccountShell::load(&req, &shell, a.id, &[]).await?.page(Page::default()),
        Context::Group(g) => page::GroupShell::load(&req, &shell, g.id, &[]).await?.page(Page::default()),
    };
    let (url, fields) = if tool.lti_version == "1.3" {
        if deep_link_request(&req, parts, tool.developer_key_id, placement, &message).await? {
            deep_linking::resource_selection_login(
                &req,
                &shell,
                &c,
                &tool,
                &settings,
                p,
                req.params.get("secure_params"),
                &return_url,
                preferred,
            )
            .await?
        } else {
            let target_link_uri = match preferred {
                Some(url) => url.to_owned(),
                None => deep_linking::target_link_uri(&tool, &settings, p)?,
            };
            let spec = resource_link::CourseLaunch {
                student: None,
                parent_frame_context: req.params.value("parent_frame_context").map(|p| p.to_json()),
                placement,
                target_link_uri,
                return_url: &return_url,
                tag_id: None,
                assignment: None,
                resource_link: None,
                link_tag_title: None,
            };
            let form = resource_link::context_login(
                &req.ctx,
                &req.params,
                Some(&shell),
                &shell.default_host,
                &req.base_url(),
                &c,
                &tool,
                &settings,
                spec,
            )
            .await?;
            (form.action, form.params)
        }
    } else {
        let content = content_item::Message::prepare(&req, c.id, c.kind, &c.name, p, &message).await?;
        let url = preferred
            .map(str::to_string)
            .or_else(|| {
                extension_setting_prop(&tool, &settings, p, "url")
                    .as_str()
                    .filter(|s| !s.is_empty())
                    .map(str::to_owned)
            })
            .or_else(|| tool.url.clone())
            .filter(|s| !s.is_empty())
            .ok_or_else(|| missing_launch_url(c.kind, c.id))?;
        let zone = preflight_custom_fields_ctx(&req.ctx, &settings, placement, true).await?;
        let link = eula::context_opaque_id(&req.ctx, &c, shard).await?;
        let account;
        let lctx = match &context {
            Context::Group(g) => LtiContext::Group(g),
            Context::Account(a) => {
                account = LtiAccount {
                    id: a.id,
                    name: a.name.clone(),
                    root_account_id: c.root_account_id,
                    sis_source_id: db::account_sis_source_id(pool, a.id).await?,
                };
                LtiContext::Account(&account)
            }
        };
        let shape = LaunchShape {
            resource_link_id: &link,
            resource_link_title: &tool.name,
            resource_type: placement,
        };
        let mut params = lti1_html_params(
            &LaunchReq::of(&req, &shell).with_content(content.as_ref(), None),
            lctx,
            &tool,
            &settings,
            &url,
            &link,
            &return_url,
            &shape,
            shard,
            &zone,
        )
        .await?;
        if content.is_none() {
            for (k, v) in resource_type_keys(p) {
                params.insert((*k).into(), (*v).into());
            }
            if !resource_type_keys(p).is_empty() {
                params.insert("ext_content_return_url".into(), return_url);
            }
        }
        let compliant = account_flag_enabled(&req.ctx, c.root_account_id, "disable_lti_post_only").await?
            || settings.get("oauth_compliant").and_then(Value::as_bool).unwrap_or(false);
        let signed = sign_lti1_post_params(
            params,
            &url,
            &tool.consumer_key,
            &tool.shared_secret,
            compliant,
            req.ctx.clock.now().timestamp(),
            &random_hex(24),
        )
        .ok_or_else(|| invalid_launch_url(&url))?;
        let fields = oauth_body_order(&signed)
            .into_iter()
            .map(|(k, v)| (k.to_owned(), v.to_owned()))
            .collect();
        (url, fields)
    };
    if let Some(login) = req.ctx.login.as_ref() {
        db::log_asset_user_access_in(
            pool,
            login.user.id,
            c.kind,
            c.id,
            c.root_account_id,
            &format!("context_external_tool_{}", tool.id),
            "external_tools",
            "external_tools",
            Some(&tool.name),
            req.ctx.clock.now_naive(),
        )
        .await?;
    }
    let display = if selection || req.params.has("borderless") {
        "borderless"
    } else {
        req.params.get("display").unwrap_or_default()
    };
    page.account_external_tool = matches!(context, Context::Account(_));
    if retrieve {
        page.crumbs.push(Crumb {
            name: tool.name.clone(),
            url: None,
        });
    }
    page.no_headers = selection;
    let label = label_for(&tool, &settings, placement, "en");
    messages::render(
        &req,
        &shell,
        page,
        &label,
        &url,
        &fields,
        Some(&form_id),
        display,
        tool.tool_id.as_deref(),
    )
    .await
    .map_err(Fallback::after_write)
}
