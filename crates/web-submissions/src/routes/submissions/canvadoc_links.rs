//! `submissions/show_preview`'s Canvadocs preview link for an uploaded file:
//! `Attachment#canvadocable?`, the button's wording, and
//! `AttachmentHelper#doc_preview_attributes`, whose `canvadoc_session_url` is
//! `canvadoc_url`'s signed blob (`preview_params`).

pub use canvas_web_core::routes::submissions::canvadoc_links::*;
use canvas_db::canvadoc_rows::CanvadocAttachment;
use minijinja::{Value as Tpl, context};
use serde_json::{Value, json};

use crate::api::Fallback;

/// What every attachment's link shares.
pub(super) struct Canvadocs {
    /// `Canvadocs.annotations_supported?`
    pub annotations_supported: bool,
    pub iwork: bool,
    /// `preview_url_opts` as `canvadoc_url` reads them, then `user_id`.
    pub anonymous_instructor_annotations: Value,
    pub submission_id: i64,
    pub enrollment_type: Option<String>,
    pub user_global_id: i64,
    /// `@current_user.unread_submission_annotations?(@submission)`
    pub unread: bool,
    pub access_token: Option<String>,
    pub hmac_key: String,
    pub base_url: String,
}

/// `Canvas::Plugin.value_to_boolean(Canvadocs.config["annotations_supported"])`.
pub(super) fn annotations_supported(settings: Option<&str>) -> bool {
    use canvas_core::yaml::RubyValue as R;
    let Some(Ok(R::Hash(entries) | R::HashWithIndifferentAccess(entries))) = settings.map(|s| canvas_core::yaml::decode(s).map(R::from)) else {
        return false;
    };
    let value = entries.into_iter().find(|(k, _)| matches!(k, R::Str(k) | R::Symbol(k) if k == "annotations_supported"));
    match value.map(|(_, v)| v) {
        Some(R::Bool(b)) => b,
        Some(R::Int(n)) => n == 1,
        Some(R::Str(s)) => matches!(s.to_ascii_lowercase().as_str(), "yes" | "true" | "on" | "1"),
        _ => false,
    }
}

/// `ERB::Util.html_escape`.
fn h(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;").replace('\'', "&#39;")
}

impl Canvadocs {
    fn canvadocable(&self, a: &CanvadocAttachment) -> bool {
        canvadocable(a, self.iwork)
    }

    /// The template's `att.canvadoc`, or none when the file isn't canvadocable.
    pub(super) fn link(&self, a: &CanvadocAttachment, display_name: &str) -> Result<Option<Tpl>, Fallback> {
        if !self.canvadocable(a) {
            return Ok(None);
        }
        let (preview_document, button_text) = if a.has_canvadoc && (self.annotations_supported || a.canvadoc_annotations) {
            let doc = if self.unread {
                "Preview your submission and view teacher feedback. There are unread comments."
            } else {
                "Preview your submission and view teacher feedback, if available"
            };
            (doc, "View Feedback")
        } else {
            ("Preview your submission", "Preview")
        };
        // `preview_params`: `url_opts.merge(user_id:, attachment_id:, type:).to_json`, in that order
        let blob = format!(
            "{{\"anonymous_instructor_annotations\":{},\"enable_annotations\":true,\"submission_id\":{},\"enrollment_type\":{},\"user_id\":{},\"attachment_id\":{},\"type\":\"canvadoc\"}}",
            self.anonymous_instructor_annotations,
            self.submission_id,
            json!(self.enrollment_type),
            self.user_global_id,
            a.id
        );
        let hmac = crate::routes::lti::crypto::hmac_sha1_hex(&blob, &self.hmac_key);
        let mut session_url = format!("/api/v1/canvadoc_session?blob={}&hmac={}", uri_escape(&blob), uri_escape(&hmac));
        if let Some(ref tok) = self.access_token {
            session_url.push_str("&access_token=");
            session_url.push_str(&uri_escape(tok));
        }
        let context = match (a.context_type.as_deref(), a.context_id) {
            (Some("User"), Some(id)) => format!("users/{id}"),
            (Some("Course"), Some(id)) => format!("courses/{id}"),
            (Some("Group"), Some(id)) => format!("groups/{id}"),
            (Some("Account"), Some(id)) => format!("accounts/{id}"),
            _ => String::new(),
        };
        let ping_url = if context.is_empty() {
            format!("{}/files/{}/inline_view", self.base_url, a.id)
        } else {
            format!("{}/{context}/files/{}/inline_view", self.base_url, a.id)
        };
        let mut attrs = vec![
            ("canvadoc_session_url", session_url),
            ("attachment_name", display_name.to_string()),
            ("attachment_id", a.id.to_string()),
            ("mimetype", crate::file_store::mimetype(a.filename.as_deref().unwrap_or("")).to_string()),
            ("attachment_view_inline_ping_url", ping_url),
        ];
        if matches!(a.workflow_state.as_deref(), Some("pending_upload" | "processing")) {
            attrs.push(("attachment_preview_processing", "true".into()));
        }
        let attributes = attrs.iter().map(|(k, v)| format!("data-{k}=\"{}\"", h(v))).collect::<Vec<_>>().join(" ");
        Ok(Some(context! {
            preview_document,
            button_text,
            unread => self.unread,
            attributes => Tpl::from_safe_string(attributes),
        }))
    }

    /// `annotation_context.attachment.canvadoc_url(@current_user, preview_url_opts)`
    pub(super) fn annotation_iframe_url(&self, attachment_id: i64, launch_id: &str) -> String {
        let blob = format!(
            "{{\"anonymous_instructor_annotations\":{},\"enable_annotations\":true,\"submission_id\":{},\"enrollment_type\":{},\"annotation_context\":{},\"user_id\":{},\"attachment_id\":{},\"type\":\"canvadoc\"}}",
            self.anonymous_instructor_annotations,
            self.submission_id,
            json!(self.enrollment_type),
            json!(launch_id),
            self.user_global_id,
            attachment_id
        );
        let hmac = crate::routes::lti::crypto::hmac_sha1_hex(&blob, &self.hmac_key);
        let mut session_url = format!(
            "/api/v1/canvadoc_session?blob={}&hmac={}",
            uri_escape(&blob),
            uri_escape(&hmac)
        );
        if let Some(ref tok) = self.access_token {
            session_url.push_str("&access_token=");
            session_url.push_str(&uri_escape(tok));
        }
        session_url
    }
}
