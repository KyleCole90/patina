//! FilesController#render_attachment, format.json. The caller authorizes
//! metadata separately and records the view after serialization succeeds.

use axum::response::Response;
use canvas_db::files_store::AttachmentRow;
use canvas_policy::Policy;
use canvas_policy::ids::AccountId;
use canvas_serializers::attachment::{
    AttachmentNeed, AttachmentOpts, AttachmentRows, AttachmentUrlOpts, attachment_json,
};
use serde_json::{Map, Value};

use super::{
    FilePerm, check_attachment_access, google_docs_previewable, public_download_url, viewer_id,
};
use crate::api::{Call, Fallback};

pub(super) struct Preview {
    pub response: Response,
    pub module_read: bool,
    pub log_access: bool,
}

pub(super) async fn render(
    call: &Call,
    perm: &mut FilePerm<'_>,
    att: &AttachmentRow,
) -> Result<Preview, Fallback> {
    let viewer = viewer_id(call);
    let pool = call.ctx.app.db.default_pool();
    let domain_root = AccountId(call.ctx.domain_root_account.id);
    let now = call.ctx.clock.now_naive();
    let verifier = call.params.get("verifier");
    let ct = att.content_type.as_deref().unwrap_or_default().to_owned();
    let mut out = Map::new();
    out.insert(
        "workflow_state".into(),
        att.workflow_state
            .clone()
            .map_or(Value::Null, Value::String),
    );
    out.insert(
        "content_type".into(),
        att.content_type.clone().map_or(Value::Null, Value::String),
    );
    if let Some(m) = &att.media_entry_id {
        out.insert("media_entry_id".into(), Value::String(m.clone()));
    }
    if !check_attachment_access(
        pool,
        perm,
        att,
        viewer,
        verifier,
        call.params.get("location"),
        "download",
        domain_root,
        now,
    )
    .await?
    {
        return Ok(Preview {
            response: call.json(serde_json::json!({"attachment": out})),
            module_read: false,
            log_access: call.params.has("module_item_id"),
        });
    }
    let services = canvas_db::accounts::layout(pool, domain_root.0)
        .await?
        .and_then(|a| a.allowed_services);
    let previewable = google_docs_previewable(services.as_deref(), &ct);
    let public_url = if previewable {
        Some(public_download_url(call, perm, att, None).await?)
    } else {
        None
    };

    let includes = if matches!(att.context_type.as_deref(), Some("User" | "Course")) {
        vec!["enhanced_preview_url".to_string()]
    } else {
        vec![]
    };
    let in_app = call
        .ctx
        .login
        .as_ref()
        .is_some_and(|l| matches!(l.source, crate::Source::Session));
    let need = AttachmentNeed {
        attachments: vec![att.id],
        folders: vec![],
        include_users: false,
        include_canvadoc_id: false,
        can_view_hidden: None,
        now: Some(now),
    };
    let arows = AttachmentRows::load(pool, &need, domain_root.0).await?;
    let enc_key = call.ctx.app.encryption_keys.first().map(String::as_str);
    super::attachment_json_raises(&arows, att.id, viewer, &includes)?;
    let mut retried = false;
    let body = loop {
        let facts = &perm.facts;
        let r = perm
            .flags
            .settle(&perm.env, |features| {
                let p = Policy::new(facts, features, now);
                attachment_json(
                    &p,
                    &arows,
                    viewer,
                    domain_root.0,
                    &call.origin,
                    att.id,
                    &AttachmentUrlOpts {
                        verifier,
                        location: None,
                    },
                    &AttachmentOpts {
                        includes: &includes,
                        in_app,
                        encryption_key: enc_key,
                        avatar_api_request: Some(call.ctx.api),
                        ..AttachmentOpts::default()
                    },
                )
            })
            .await
            .map_err(crate::api::raised::db_err)?;
        match r {
            Err(u) if u.0 == super::MODULE_GATED_ATTACHMENT && !retried => {
                retried = true;
                let locks = super::module_gate_locks(&call.ctx, &perm.facts, att.id, viewer).await?;
                perm.facts.files.gated_tag_locks.extend(locks);
            }
            r => break r.map_err(super::attachment_json_unported)?,
        }
    };

    if let Some(u) = public_url {
        out.insert("public_url".into(), Value::String(u));
    }
    out.extend(body);
    // `doc_preview_json`: `canvadoc_session_url` unless locked
    let iwork = perm
        .ask(|p| p.feature_enabled(domain_root, "docviewer_enable_iwork_files"))
        .await?;
    let cd_url = crate::file_store::doc_preview_canvadoc_url(
        &arows,
        att,
        viewer,
        iwork,
        enc_key,
        call.params.get("access_token"),
    );
    let module_read = previewable || cd_url.is_some();
    if out.get("locked_for_user") != Some(&Value::Bool(true)) {
        out.insert(
            "canvadoc_session_url".into(),
            cd_url.map_or(Value::Null, Value::String),
        );
    }
    let mut wrapper = Map::new();
    wrapper.insert("attachment".into(), Value::Object(out));

    Ok(Preview {
        response: call.json(Value::Object(wrapper)),
        module_read,
        log_access: true,
    })
}
