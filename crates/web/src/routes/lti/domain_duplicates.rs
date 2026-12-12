//! `Lti::RegistrationsController#check_domain_duplicates` behind
//! `gates::account_checks`: `Lti::CheckDomainDuplicatesService`.

use axum::extract::{Path, Request, State};
use axum::response::Response;
use canvas_db::lti_reg_rows::{self as rows, DomainHit};
use serde_json::{Map, Value, json};

use super::deployments::param;
use super::gates::{self, Family};
use crate::AppState;
use crate::api::{self, Fallback, Param};

/// `domain.strip.downcase`, `None` when blank.
fn normalized(raw: &str) -> Result<Option<String>, Fallback> {
    let d = raw.trim_matches(|c: char| matches!(c, '\0' | '\t' | '\n' | '\x0b' | '\x0c' | '\r' | ' '));
    if d.contains('\0') {
        return Err(Fallback::raised("ArgumentError", "string contains null byte".into()));
    }
    Ok((!d.is_empty()).then(|| d.to_lowercase()))
}

fn hits(out: &mut Vec<Value>, rows: Vec<DomainHit>) {
    for (id, name, admin_nickname) in rows {
        let mut m = Map::new();
        m.insert("id".into(), json!(id));
        m.insert("name".into(), json!(name));
        if let Some(n) = admin_nickname {
            m.insert("admin_nickname".into(), json!(n));
        }
        out.push(Value::Object(m));
    }
}

pub async fn check_domain_duplicates(State(app): State<AppState>, Path(p): Path<Vec<(String, String)>>, req: Request) -> Response {
    let raw = param(&p, "account_id").to_string();
    let json = gates::api_json(&req);
    api::serve_json(app, req, move |call| async move {
        let (e, acc) = gates::pass!(gates::account_checks(&call, json, &raw, Family::RegistrationsAnyAccount(None)).await?);
        let domain = match e.call.params.value("domain") {
            None | Some(Param::Null) => None,
            Some(Param::Str(s)) => normalized(s)?,
            // `domain.blank?` returns `[]`; anything else that isn't a string raises on `strip`
            Some(v) if v.blank() || matches!(v, Param::Bool(false)) => None,
            Some(v) => return Err(Fallback::no_method_on("strip", v)),
        };
        let mut out = Vec::new();
        if let Some(d) = domain {
            let templates = e.account_flag(acc.resolved_root_id(), "lti_registrations_templates").await?;
            hits(&mut out, rows::account_domain_hits(e.pool, acc.id, templates, &d).await?);
            if !templates {
                hits(&mut out, rows::forced_on_domain_hits(e.pool, e.site_admin, &d).await?);
                let forced = rows::forced_on_ids(e.pool, e.site_admin).await?;
                let mut ids = rows::inherited_on_ids(e.pool, acc.id, e.site_admin, canvas_core::id::IDS_PER_SHARD).await?;
                // `Array#-`: every copy of a forced-on id goes
                ids.retain(|id| !forced.contains(id));
                if ids.iter().any(|id| *id > canvas_core::id::IDS_PER_SHARD) {
                    return Err(Fallback("lti domain duplicates bound to another shard's registration"));
                }
                if !ids.is_empty() {
                    hits(&mut out, rows::ids_domain_hits(e.pool, &ids, &d).await?);
                }
            }
        }
        Ok(e.call.json(json!({ "duplicates": out })))
    })
    .await
}
