//! Student assignment drafts are per attempt. Selecting a new type retains
//! the other editors' values. Validation can leave a new, empty draft.
use super::super::super::super::{ops_reads, ops_w12_outcomes::val_errors_json};
use super::*;
use crate::routes::lti::launches;
use canvas_db::{
    graphql_reads as reads,
    graphql_rows::drafts::{self, Edit},
};

pub(super) fn supported(field: &Sel) -> bool {
    field.sub
        && field.children.iter().all(|c| match c.name.as_str() {
            "body" => !c.sub && c.args.iter().all(|(name, _)| name == "rewriteUrls"),
            "attachments" => {
                c.sub
                    && c.children.iter().all(|f| {
                        !f.sub
                            && matches!(
                                f.name.as_str(),
                                "__typename"
                                    | "_id"
                                    | "id"
                                    | "displayName"
                                    | "mimeClass"
                                    | "thumbnailUrl"
                                    | "filename"
                                    | "size"
                                    | "contentType"
                            )
                    })
            }
            "externalTool" => {
                c.sub
                    && c.children.iter().all(|f| match f.name.as_str() {
                        "settings" => {
                            f.sub
                                && f.children
                                    .iter()
                                    .all(|s| matches!(s.name.as_str(), "iconUrl" | "__typename"))
                        }
                        "__typename" | "_id" | "name" | "description" => !f.sub,
                        _ => false,
                    })
            }
            "mediaObject" => {
                c.sub
                    && c.children.iter().all(|f| match f.name.as_str() {
                        "mediaSources" | "mediaTracks" => f.sub,
                        "_id" | "id" | "__typename" | "mediaType" | "title" => !f.sub,
                        _ => false,
                    })
            }
            _ => !c.sub && c.args.is_empty(),
        })
}

fn validation(payload: &mut Value, key: Option<&str>, message: &str) {
    payload["errors"] = val_errors_json(&[(key, message.to_owned())]);
}

pub(super) async fn apply(
    req: &GqlRequest,
    op: &Op,
    field: &Sel,
    mut input: Value,
    payload: &mut Value,
) -> Result<(), Outcome> {
    let id = helpers::prepared_find_id(
        req,
        &helpers::id_text(&input["submissionId"]),
        "Submission",
        &field.key,
    )?;
    input["submissionId"] = json!(id.to_string());
    let mut files = Vec::new();
    if let Some(ids) = input.get_mut("fileIds").and_then(Value::as_array_mut) {
        for value in ids {
            let file =
                helpers::prepared_find_id(req, &helpers::id_text(value), "Attachment", &field.key)?;
            *value = json!(file.to_string());
            if !files.contains(&file) {
                files.push(file);
            }
        }
    }
    let missing = || settings::failure(req, field, "not found");
    let pool = req.call.ctx.app.db.default_pool();
    let error = |e| Err(db_err(e));
    let s = reads::student_submission(pool, id)
        .await
        .map_err(error)?
        .filter(|s| s.workflow_state != "deleted")
        .ok_or_else(missing)?;
    let a = reads::student_assignment(pool, s.assignment_id)
        .await
        .map_err(error)?
        .ok_or_else(missing)?;
    for right in ["read", "submit"] {
        if !ops_reads::submission_permission(req, a.context_id, a.id, &s, right)
            .await
            .map_err(Err)?
            .0
        {
            return Err(missing());
        }
    }
    let course = rows::find_course(pool, a.context_id)
        .await
        .map_err(error)?
        .ok_or_else(missing)?;
    let next = s.attempt.unwrap_or_default().saturating_add(1);
    let attempt = input["attempt"].as_i64().map_or(next, |n| n as i32);
    let locale = crate::api::locale::infer(&req.call.ctx, crate::api::locale::Context::None)
        .await
        .map_err(Err)?;
    let translate = |msg: &str| crate::i18n::t_inferred(&locale, msg, &[]);
    if attempt > next {
        validation(
            payload,
            None,
            &translate(
                "submission draft cannot be more then one attempt ahead of the current submission",
            ),
        );
        return Ok(());
    }
    let mut denied = false;
    let kind = input["activeSubmissionType"].as_str().unwrap_or_default();
    let edit = match kind {
        "online_text_entry" => {
            let body = input["body"]
                .as_str()
                .map(crate::user_content::sanitize)
                .transpose()
                .map_err(Err)?;
            Some(Edit::Body(body))
        }
        "online_url" => {
            let value = match input["url"].as_str() {
                None => None,
                Some(raw) => Some(
                    crate::ruby_uri::validate_url_with_encoding(pool, raw)
                        .await
                        .map_err(error)?
                        .unwrap_or_else(|| raw.to_owned()),
                ),
            };
            Some(Edit::Url(value))
        }
        "online_upload" => {
            let (invalid, active) = drafts::draft_files(pool, &files, req.user_id)
                .await
                .map_err(error)?;
            if !invalid.is_empty() {
                let text = invalid
                    .iter()
                    .map(|id| format!("\"{id}\""))
                    .collect::<Vec<_>>()
                    .join(", ");
                validation(
                    payload,
                    Some("message"),
                    &crate::i18n::t_inferred(
                        &locale,
                        "No attachments found for the following ids: %{ids}",
                        &[("ids", &format!("[{text}]"))],
                    ),
                );
            } else {
                let allowed =
                    ops_reads::allowed_extensions(a.allowed_extensions.as_deref()).map_err(Err)?;
                let extensions = allowed.as_array().filter(|list| !list.is_empty());
                let mut invalid_type = false;
                for (file, name, mime) in &active {
                    if crate::routes::files::attachment_read(&req.call, *file)
                        .await
                        .map_err(Err)?
                        != Some(true)
                    {
                        denied = true;
                        break;
                    }
                    if let Some(list) = extensions {
                        let ext = name
                            .as_deref()
                            .and_then(|v| v.rsplit_once('.'))
                            .map(|(_, e)| e)
                            .or_else(|| {
                                mime.as_deref()
                                    .and_then(crate::file_store::extension_for_mime)
                            })
                            .unwrap_or_default()
                            .to_lowercase();
                        invalid_type |= !list.iter().any(|item| item == &ext);
                    }
                }
                if invalid_type {
                    validation(payload, Some("message"), &translate("Invalid file type"));
                }
            }
            Some(Edit::Files(active.into_iter().map(|f| f.0).collect()))
        }
        "media_recording" => {
            let mid = input
                .get("mediaId")
                .filter(|v| !v.is_null())
                .map(helpers::id_text);
            if let Some(media) = mid.as_deref().filter(|m| !m.trim().is_empty())
                && reads::media_object_with_tracks(pool, media)
                    .await
                    .map_err(error)?
                    .is_none()
            {
                validation(
                    payload,
                    None,
                    &translate("the media_object_id must match an existing media object"),
                );
            }
            Some(Edit::Media(mid))
        }
        "basic_lti_launch" => {
            let url = input["ltiLaunchUrl"].as_str().unwrap_or_default();
            let raw = input
                .get("externalToolId")
                .filter(|v| !v.is_null())
                .map(helpers::id_text)
                .unwrap_or_default();
            if url.trim().is_empty() || raw.trim().is_empty() {
                validation(payload, Some("message"), "SubmissionError");
                None
            } else {
                let chain =
                    canvas_db::enrollments_store::account_chain_ids(pool, course.account_id)
                        .await
                        .map_err(error)?;
                let tools = launches::launch_candidates(pool, Some(course.id), &chain)
                    .await
                    .map_err(Err)?;
                if let Some(tool) = launches::find_tool_from_url(&tools, url, raw.parse().ok()) {
                    let url = crate::ruby_uri::validate_url_with_encoding(pool, url)
                        .await
                        .map_err(error)?
                        .unwrap_or_else(|| url.into());
                    let uuid = input["resourceLinkLookupUuid"].as_str().and_then(|raw| {
                        let hex = raw.trim_matches(['{', '}']).replace('-', "");
                        (hex.len() == 32 && hex.bytes().all(|b| b.is_ascii_hexdigit()))
                            .then_some(hex)
                    });
                    Some(Edit::Tool(tool.id, url, uuid))
                } else {
                    validation(
                        payload,
                        Some("message"),
                        &translate("no matching external tool found"),
                    );
                    None
                }
            }
        }
        "student_annotation" => Some(Edit::Annotation),
        _ => return Err(settings::failure(req, field, "Invalid submission type")),
    };
    for key in ["body", "url", "ltiLaunchUrl"] {
        if matches!(
            (kind, key),
            ("online_text_entry", "body")
                | ("online_url", "url")
                | ("basic_lti_launch", "ltiLaunchUrl")
        ) && input[key]
            .as_str()
            .is_some_and(|v| !v.trim().is_empty() && v.chars().count() > 65535)
        {
            validation(
                payload,
                Some(key),
                "is too long (maximum is 65535 characters)",
            );
        }
    }
    let edit = edit.filter(|_| !denied && payload["errors"].is_null());
    let draft = drafts::save(pool, id, attempt, edit)
        .await
        .map_err(|e| Err(Fallback::after_write(e)))?;
    if denied {
        return Err(missing());
    }
    if !payload["errors"].is_null() {
        return Ok(());
    }
    super::super::audit::log(
        req,
        "CreateSubmissionDraft",
        &input,
        &[(course.root_account_id, format!("submission_{id}"))],
    )
    .await
    .map_err(Err)?;
    if field.children.iter().any(|c| c.name == "submissionDraft") {
        let mut data = ops_reads::draft_json(req, &a, id, attempt)
            .await
            .map_err(|e| Err(Fallback::after_write(e)))?;
        let needs_rewrite = field
            .children
            .iter()
            .filter(|child| child.name == "submissionDraft")
            .flat_map(|child| &child.children)
            .any(|body| rewrite_body(req, op, body));
        if needs_rewrite && let Some(html) = data["body"].as_str() {
            let rewritten = crate::routes::calendar::rewrite_api_user_content(
                &req.call,
                html,
                "Course",
                course.id,
                None,
                Some(&format!("submission_draft_{draft}")),
                Some(req.user_id),
                false,
            )
            .await
            .map_err(|e| Err(Fallback::after_write(e)))?;
            data["rewrittenBody"] = json!(rewritten);
        }
        payload["submissionDraft"] = data;
    }
    Ok(())
}

fn rewrite_body(req: &GqlRequest, op: &Op, body: &Sel) -> bool {
    body.name == "body"
        && !body
            .args
            .iter()
            .any(|(_, arg)| super::super::argument(req, op, arg) == Some(Value::Bool(false)))
}

pub(super) fn project_body(
    req: &GqlRequest,
    op: &Op,
    field: &Sel,
    data: &Value,
    selected: &mut Value,
) {
    for body in field
        .children
        .iter()
        .filter(|child| rewrite_body(req, op, child))
    {
        selected[&body.key] = data["rewrittenBody"].clone();
    }
}
