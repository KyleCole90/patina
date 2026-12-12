//! LTI 1.1 Content-Item messages. The basic launch and Content-Item
//! requests share a user, context, roles, and custom substitutions, but
//! ContentItemSelectionRequest has its own allowlist for privacy fields.

use super::*;

pub(super) enum Message {
    Request(BTreeMap<String, String>, &'static str),
    Response { kind: String, content: String },
    UnsupportedPlacement,
    UnsupportedExport,
}

impl Message {
    pub(super) fn supported(&self) -> bool {
        matches!(self, Self::Request(..) | Self::Response { .. })
    }

    pub(super) async fn prepare(
        req: &page::Req,
        context_id: i64,
        kind: &str,
        name: &str,
        placement: &str,
        message: &Value,
    ) -> Result<Option<Self>, Fallback> {
        match message.as_str() {
            Some("ContentItemSelectionRequest") => Self::request(req, kind, context_id, placement)
                .await
                .map(Some),
            Some(mt @ ("ContentItemSelection" | "ContentItemSelectionResponse")) => {
                Self::response(req, kind, context_id, name, mt)
                    .await
                    .map(Some)
            }
            _ => Ok(None),
        }
    }

    async fn request(
        req: &page::Req,
        kind: &str,
        id: i64,
        placement: &str,
    ) -> Result<Self, Fallback> {
        let mut params = BTreeMap::new();
        let segment = if kind == "Course" {
            "courses"
        } else {
            "accounts"
        };
        let mut url = format!(
            "{}/{segment}/{id}/external_content/success/external_tool_dialog",
            req.base_url()
        );
        if let Some(parent) = req.params.get("parent_frame_context") {
            url.push_str("?parent_frame_context=");
            url.push_str(&cgi_escape(parent));
        }
        params.insert("content_item_return_url".into(), url);
        params.insert(
            "lti_message_type".into(),
            "ContentItemSelectionRequest".into(),
        );
        params.insert("accept_multiple".into(), "false".into());
        let pool = req.ctx.app.db.default_pool();
        let assignment = if let Some(raw) = req
            .params
            .get("assignment_id")
            .filter(|v| !v.trim().is_empty())
        {
            let aid = api::find::find_id(raw)?.ok_or(Fallback::NOT_FOUND)?;
            let row = db::find_active_course_assignment(pool, id, aid)
                .await?
                .ok_or(Fallback::NOT_FOUND)?;
            let me = req
                .ctx
                .login
                .as_ref()
                .map(|l| l.user.id)
                .ok_or_else(|| selection_unauthorized(id))?;
            if !assignment_allowed(
                &req.ctx,
                crate::site_admin::id(&req.ctx).await?,
                id,
                aid,
                me,
                false,
            )
            .await?
            {
                return Err(selection_unauthorized(id));
            }
            Some(row)
        } else {
            None
        };
        let mut lti_id = match &assignment {
            Some(a) => db::find_assignment_by_id(pool, a.id)
                .await?
                .and_then(|a| a.lti_context_id),
            None => None,
        };
        if lti_id.is_none()
            && let Some(raw) = req.params.get("secure_params")
        {
            lti_id = super::super::crypto::decode_canvas_jwt(raw, req.ctx.clock.now(), false)
                .ok()
                .and_then(|claims| {
                    claims
                        .get("lti_assignment_id")
                        .and_then(Value::as_str)
                        .map(str::to_string)
                });
        }
        params.insert("ext_lti_assignment_id".into(), lti_id.unwrap_or_default());
        let options = match placement {
            "editor_button" => {
                params.insert("accept_multiple".into(), "true".into());
                Some((
                    "image/*,text/html,application/vnd.ims.lti.v1.ltilink,*/*",
                    "embed,frame,iframe,window",
                    true,
                    false,
                ))
            }
            "migration_selection" => {
                params.insert("accept_copy_advice".into(), "true".into());
                params.insert(
                    "ext_content_file_extensions".into(),
                    "zip,imscc,mbz,xml".into(),
                );
                Some((
                    "application/vnd.ims.imsccv1p1,application/vnd.ims.imsccv1p2,application/vnd.ims.imsccv1p3,application/zip,application/xml",
                    "download",
                    true,
                    false,
                ))
            }
            "resource_selection"
            | "link_selection"
            | "assignment_selection"
            | "submission_type_selection" => Some((
                "application/vnd.ims.lti.v1.ltilink",
                "frame,window",
                true,
                false,
            )),
            "collaboration" => Some(("application/vnd.ims.lti.v1.ltilink", "window", false, true)),
            "homework_submission" => {
                let Some(a) = assignment else {
                    return Err(Fallback::raised(
                        "NoMethodError",
                        "undefined method 'submission_types' for nil".into(),
                    ));
                };
                let types = a.submission_types.as_deref().unwrap_or_default();
                let mut targets = Vec::new();
                if types.contains("online_url") {
                    targets.push("window");
                }
                if types.contains("online_upload") {
                    targets.push("none");
                }
                params.insert(
                    "accept_copy_advice".into(),
                    types.contains("online_upload").to_string(),
                );
                params.insert(
                    "accept_presentation_document_targets".into(),
                    targets.join(","),
                );
                let mut media = "*/*".to_owned();
                if types.trim() == "online_upload" {
                    let exts = canvas_db::serializer_assignment_rows::yaml_string_array(
                        a.allowed_extensions.as_deref(),
                    )
                    .map_err(crate::api::raised::db_err)?
                    .unwrap_or_default();
                    if !exts.is_empty() {
                        params.insert("ext_content_file_extensions".into(), exts.join(","));
                        media = exts
                            .iter()
                            .map(|ext| crate::file_store::mimetype(&format!("f.{ext}")))
                            .filter(|v| *v != "unknown/unknown")
                            .collect::<Vec<_>>()
                            .join(",");
                    }
                }
                params.insert("accept_media_types".into(), media);
                None
            }
            "assignment_index_menu"
            | "assignment_group_menu"
            | "discussion_topic_index_menu"
            | "file_index_menu"
            | "module_index_menu"
            | "module_group_menu"
            | "quiz_index_menu"
            | "wiki_index_menu" => None,
            _ => return Ok(Self::UnsupportedPlacement),
        };
        if let Some((media, targets, unsigned, auto_create)) = options {
            params.insert("accept_media_types".into(), media.into());
            params.insert(
                "accept_presentation_document_targets".into(),
                targets.into(),
            );
            params.insert("accept_unsigned".into(), unsigned.to_string());
            params.insert("auto_create".into(), auto_create.to_string());
        }
        Ok(Self::Request(
            params,
            crate::security_yml::jwt_encryption_key()?,
        ))
    }

    async fn response(
        req: &page::Req,
        context: &str,
        course_id: i64,
        name: &str,
        mt: &str,
    ) -> Result<Self, Fallback> {
        if req
            .params
            .get("export_type")
            .is_some_and(|t| t != "common_cartridge")
        {
            return Ok(Self::UnsupportedExport);
        }
        let pool = req.ctx.app.db.default_pool();
        let mut url = format!(
            "{}/api/v1/courses/{course_id}/content_exports?export_type=common_cartridge",
            req.base_url()
        );
        let mut selections = Vec::new();
        let mut file = None;
        for (key, kind) in [
            ("assignments", "assignment"),
            ("discussion_topics", "discussion_topic"),
            ("files", "file"),
            ("module_items", "module_item"),
            ("modules", "module"),
            ("pages", "page"),
            ("quizzes", "quiz"),
        ] {
            let Some(api::Param::List(raw)) = req.params.value(key) else {
                continue;
            };
            let mut ids = Vec::new();
            for id in raw {
                let api::Param::Str(id) = id else {
                    return Ok(Self::UnsupportedExport);
                };
                let Some(parsed) = api::find::where_id(id) else {
                    return Ok(Self::UnsupportedExport);
                };
                ids.push(parsed);
                url.push_str(&format!("&select%5B{key}%5D%5B%5D={}", cgi_escape(id)));
            }
            let Some(&first) = ids.first() else { continue };
            if kind == "file" {
                let files = canvas_db::files_store::attachments_by_ids(pool, &ids).await?;
                if files.len() != ids.len() {
                    return Ok(Self::UnsupportedExport);
                }
                file = files.into_iter().find(|f| f.id == first);
                selections.push((
                    kind,
                    first,
                    file.as_ref().and_then(|f| f.display_name.clone()),
                ));
            } else {
                let rows =
                    canvas_db::lti_gates_rows::export_items(pool, course_id, key, &ids).await?;
                if rows.len() != ids.len() {
                    return Ok(Self::UnsupportedExport);
                }
                let title = rows
                    .into_iter()
                    .find(|(id, _)| *id == first)
                    .and_then(|(_, t)| t);
                selections.push((kind, first, title));
            }
        }
        let (mut media, mut id, title) = match selections.as_slice() {
            [single] => single.clone(),
            _ => ("course", course_id, Some(name.to_owned())),
        };
        if media == "module_item" {
            let tag = canvas_db::modules_rows::content_tags_by_ids(pool, &[id])
                .await?
                .into_iter()
                .next()
                .ok_or(Fallback::NOT_FOUND)?;
            id = tag.content_id.unwrap_or_default();
            media = match tag.content_type_str() {
                "Assignment" => "assignment",
                "DiscussionTopic" => "discussion_topic",
                "Quizzes::Quiz" => "quiz",
                "WikiPage" => "page",
                _ => "",
            };
        }
        if media == "assignment"
            && account_flag_enabled(
                &req.ctx,
                crate::site_admin::id(&req.ctx).await?,
                "new_quizzes_media_type",
            )
            .await?
            && canvas_db::graphql_rows::assignment_new_quiz_flags(pool, &[id])
                .await?
                .iter()
                .any(|q| q.quiz_lti)
        {
            media = "quizzesnext";
        }
        let media = if let Some(file) = file {
            check_file(req, context, course_id, &file).await?;
            url = format!(
                "{}/files/{}/download?download_frd=1&verifier={}",
                req.base_url(),
                file.id,
                cgi_escape(file.uuid.as_deref().unwrap_or_default())
            );
            json!(file.content_type)
        } else {
            json!(format!(
                "application/vnd.instructure.api.content-exports.{media}"
            ))
        };
        let item = if mt == "ContentItemSelectionResponse" {
            json!({
                "@context": "http://purl.imsglobal.org/ctx/lti/v1/ContentItemPlacement",
                "@graph": [{"@type": "ContentItemPlacement", "placementOf": {
                    "@type": "FileItem", "@id": url, "mediaType": media, "title": title
                }}]
            })
        } else {
            json!({
                "@context": "http://purl.imsglobal.org/ctx/lti/v1/ContentItem",
                "@graph": [{"@type": "FileItem", "url": url, "mediaType": media, "title": title, "copyAdvice": true}]
            })
        };
        Ok(Self::Response {
            kind: mt.to_owned(),
            content: api::json::escape_html_entities(&item.to_string()),
        })
    }

    pub(super) fn apply(&self, params: &mut BTreeMap<String, String>, launch_url: &str) {
        params.retain(|key, _| {
            matches!(
                key.as_str(),
                "context_id"
                    | "context_title"
                    | "tool_consumer_instance_guid"
                    | "roles"
                    | "ext_roles"
                    | "launch_presentation_locale"
                    | "launch_presentation_document_target"
                    | "oauth_callback"
                    | "user_id"
                    | "lti_version"
            ) || match self {
                Self::Request(..) => key.starts_with("lis_") || key == "context_label",
                Self::Response { .. } => matches!(
                    key.as_str(),
                    "resource_link_id"
                        | "launch_presentation_return_url"
                        | "tool_consumer_instance_name"
                        | "tool_consumer_instance_contact_email"
                ),
                Self::UnsupportedPlacement | Self::UnsupportedExport => false,
            }
        });
        match self {
            Self::Request(opts, jwt_key) => {
                params.extend(opts.clone());
                let data = json!({"default_launch_url": launch_url});
                params.insert(
                    "data".into(),
                    super::super::crypto::sign_jwt_hs256(&data, jwt_key),
                );
            }
            Self::Response { kind, content } => {
                params.insert("lti_message_type".into(), kind.clone());
                params.insert("content_items".into(), content.clone());
            }
            Self::UnsupportedPlacement | Self::UnsupportedExport => {}
        }
    }
}

/// ContentItemResponse#file checks the parent context and the same locks
/// as an attachment download (including sequential module requirements).
async fn check_file(
    req: &page::Req,
    kind: &str,
    context: i64,
    file: &canvas_db::files_store::AttachmentRow,
) -> Result<(), Fallback> {
    use crate::routes::modules::progression::{ItemTag, gated_tag_locks_including_pending};
    use canvas_policy::files_facts::{AttachmentLock, FilesScope, load_files};
    use canvas_policy::ids::{AccountId, UserId};
    let pool = req.ctx.app.db.default_pool();
    let me = req
        .ctx
        .login
        .as_ref()
        .ok_or(Fallback::LOGIN_REQUIRED)?
        .user
        .id;
    let belongs = match (kind, file.context_type.as_deref()) {
        ("Account", ty) => ty == Some("User") && file.context_id == Some(me),
        (_, Some("Course")) => file.context_id == Some(context),
        (_, Some("Group")) => db::find_group(pool, file.context_id.unwrap_or_default())
            .await?
            .is_some_and(|g| g.context_type == kind && g.context_id == context),
        _ => true,
    };
    if !belongs {
        return Err(Fallback::NOT_FOUND);
    }
    let site = crate::site_admin::id(&req.ctx).await?;
    let scope = FilesScope {
        attachments: vec![file.id],
        users: vec![UserId(me)],
        accounts: vec![AccountId(site), AccountId(req.ctx.domain_root_account.id)],
        ..Default::default()
    };
    let mut facts = load_files(pool, &scope).await?;
    let env = canvas_flags::Env {
        pool,
        registry: &req.ctx.app.flags,
        site_admin_id: Some(site),
        domain_root_account_id: Some(req.ctx.domain_root_account.id),
        local: req.ctx.app.test_mode,
    };
    let mut flags = crate::policy_flags::PolicyFlags::new(&req.ctx.app.flags);
    for pass in 0..2 {
        let att = facts
            .files
            .attachments
            .get(&file.id)
            .ok_or(Fallback::NOT_FOUND)?;
        let lock = flags
            .settle(&env, |f| {
                canvas_policy::Policy::new(&facts, f, req.ctx.clock.now_naive())
                    .attachment_locked_for(att, Some(UserId(me)), true)
            })
            .await?;
        match lock {
            None => return Ok(()),
            Some(AttachmentLock::ContextModule { complex: true, .. }) if pass == 0 => {
                let mut courses = BTreeMap::<i64, Vec<ItemTag>>::new();
                for t in facts
                    .files
                    .attachment_module_tags
                    .get(&file.id)
                    .into_iter()
                    .flatten()
                {
                    courses.entry(t.course_id.0).or_default().push(ItemTag {
                        tag_id: t.tag_id,
                        context_module_id: t.module_id,
                        position: t.position,
                    });
                }
                for (cid, items) in courses {
                    facts.files.gated_tag_locks.extend(
                        gated_tag_locks_including_pending(&req.ctx, cid, me, &items, false).await?,
                    );
                }
            }
            _ => break,
        }
    }
    Err(selection_unauthorized(context))
}
