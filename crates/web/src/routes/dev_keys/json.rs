//! `Api::V1::DeveloperKey#developer_key_json` and
//! `DeveloperKeyAccountBindingSerializer`.

use canvas_db::dev_keys_store::{Binding, Key};
use chrono::{NaiveDateTime, TimeZone, Utc};
use serde_json::{Map, Value, json};

use crate::api::Fallback;
use crate::api::json::time;

/// What every key in one response shares.
pub struct Opts {
    /// The account `developer_key_json` gets (`account_context`).
    pub context: i64,
    /// `context.primary_settings_root_account?`
    pub context_is_root: bool,
    pub inherited: bool,
    pub include_tool_config: bool,
    /// `DeveloperKey.test_cluster_checks_enabled?`
    pub test_cluster_checks: bool,
    /// The default shard's id, for `global_id`.
    pub shard: i64,
}

impl Opts {
    pub fn global(&self, id: i64) -> i64 {
        self.shard * canvas_core::id::IDS_PER_SHARD + id
    }
}

/// `DeveloperKeyAccountBindingSerializer.new(binding, context).as_json`.
pub fn binding_json(b: &Binding, context: i64, opts: &Opts) -> Value {
    json!({
        "id": opts.global(b.id),
        "account_id": opts.global(b.account_id),
        "developer_key_id": opts.global(b.developer_key_id),
        "workflow_state": b.workflow_state,
        "account_owns_binding": b.account_id == context,
    })
}

/// A key the port can print: no LTI registration or tool configuration.
pub fn plain(k: &Key) -> Result<(), Fallback> {
    if k.is_lti_key || k.lti_registration_id.is_some() || k.lti_attached {
        return Err(Fallback("LTI developer key"));
    }
    Ok(())
}

/// What `developer_key_json` reads through the key's LTI associations.
pub struct Lti {
    /// `lti_registration_workflow_state`, when `lti_deactivate_registrations`
    /// is on and the key `is_lti_key`.
    pub registration_workflow_state: Option<Value>,
    /// `key.lti_registration&.canvas_configuration(context:)` (with `include_tool_config`).
    pub tool_configuration: Value,
    /// `key.ims_registration` as JSON (with `include_tool_config`).
    pub ims_registration: Value,
    /// `key.ims_registration?`
    pub has_ims_registration: bool,
}

pub fn key_json(k: &Key, binding: Option<&Binding>, opts: &Opts, lti: Lti) -> Result<Value, Fallback> {
    let mut h = Map::new();
    let at = |t: NaiveDateTime| json!(time(Utc.from_utc_datetime(&t)));
    // api_json(only: ...): the attributes in the list's order
    if opts.inherited {
        h.insert("name".into(), json!(k.name));
        h.insert("created_at".into(), at(k.created_at));
        h.insert("icon_url".into(), json!(k.icon_url));
        h.insert("workflow_state".into(), json!(k.workflow_state));
        h.insert("lti_registration_id".into(), json!(k.lti_registration_id));
    } else {
        h.insert("name".into(), json!(k.name));
        h.insert("created_at".into(), at(k.created_at));
        h.insert("email".into(), json!(k.email));
        h.insert("user_id".into(), json!(k.user_id));
        h.insert("user_name".into(), json!(k.user_name));
        h.insert("icon_url".into(), json!(k.icon_url));
        h.insert("notes".into(), json!(k.notes));
        h.insert("workflow_state".into(), json!(k.workflow_state));
        h.insert("scopes".into(), json!(super::scopes::parse(k.scopes.as_deref())?));
        h.insert("require_scopes".into(), json!(k.require_scopes));
        h.insert("client_credentials_audience".into(), json!(k.client_credentials_audience));
        h.insert("lti_registration_id".into(), json!(k.lti_registration_id));
    }
    if opts.test_cluster_checks {
        h.insert("test_cluster_only".into(), json!(k.test_cluster_only));
    }
    // the caller already passed `context.grants_right?(user, :manage_developer_keys)`
    if !opts.inherited {
        h.insert("api_key".into(), json!(k.api_key));
        h.insert("redirect_uri".into(), json!(k.redirect_uri));
        h.insert("redirect_uris".into(), json!(k.redirect_uris.join("\n")));
        h.insert("access_token_count".into(), json!(k.access_token_count));
        h.insert("last_used_at".into(), k.last_used_at.map_or(Value::Null, at));
        h.insert("unified_tool_id".into(), json!(k.unified_tool_id));
        h.insert("vendor_code".into(), json!(k.vendor_code));
        let jwk = match &k.public_jwk {
            Some(text) => serde_json::from_str(text).map_err(|_| Fallback("public_jwk"))?,
            None => Value::Null,
        };
        h.insert("public_jwk".into(), jwk);
        h.insert("public_jwk_url".into(), json!(k.public_jwk_url));
        h.insert("allow_includes".into(), json!(k.allow_includes));
    }
    if let Some(b) = binding {
        h.insert("developer_key_account_binding".into(), binding_json(b, opts.context, opts));
    }
    if let Some(ws) = lti.registration_workflow_state {
        h.insert("lti_registration_workflow_state".into(), ws);
    }
    if opts.inherited {
        let from = if k.account_id.is_some() { "federated_parent" } else { "global" };
        h.insert("inherited_from".into(), json!(from));
        if !opts.context_is_root {
            h.insert("inherited_to".into(), json!("child_account"));
        }
    } else {
        h.insert("account_name".into(), json!(k.account_name));
        h.insert("visible".into(), json!(k.visible));
    }
    if opts.include_tool_config {
        h.insert("tool_configuration".into(), lti.tool_configuration);
        h.insert("lti_registration".into(), lti.ims_registration);
    }
    h.insert("is_lti_key".into(), json!(k.is_lti_key));
    h.insert("is_lti_registration".into(), json!(lti.has_ims_registration));
    h.insert("id".into(), json!(opts.global(k.id)));
    Ok(Value::Object(h))
}
