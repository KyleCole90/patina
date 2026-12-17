//! Graph requests use verified TLS and never forward authorization to redirects.
use super::{Failure, Result};
use canvas_web_core::canvas_http::service_request;
use serde_json::{Value, json};
const GRAPH: &str = "https://graph.microsoft.com/v1.0/";
const LOGIN: &str = "https://login.microsoftonline.com";

pub(super) struct Graph {
    tenant: String,
    token: Option<String>,
    base: String,
    login: String,
}

fn form(fields: &[(&str, &str)]) -> String {
    form_urlencoded::Serializer::new(String::new())
        .extend_pairs(fields.iter().copied())
        .finish()
}

impl Graph {
    pub fn new(settings: &Value) -> Self {
        let tenant = if settings["microsoft_sync_enabled"] == true {
            settings["microsoft_sync_tenant"].as_str().unwrap_or_default()
        } else {
            ""
        };
        let mut base = GRAPH.to_string();
        let mut login = LOGIN.to_string();
        if super::super::app().test_mode
            && let Ok(port) = std::env::var("CANVAS_GRAPH_TEST_PORT")
            && let Ok(port) = port.parse::<u16>()
        {
            login = format!("http://127.0.0.1:{port}");
            base = format!("{login}/v1.0/");
        }
        Self {
            tenant: tenant.into(),
            token: None,
            base,
            login,
        }
    }

    async fn authorize(&mut self) -> Result<()> {
        if self.token.is_some() {
            return Ok(());
        }
        if self.tenant.is_empty()
            || !self
                .tenant
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'.' | b'-'))
        {
            return Err(Failure::cancel(
                "SyncerSteps::TenantMissingOrSyncDisabled",
                "Tenant missing or sync disabled. Check the Microsoft sync integration settings for the course and account.",
            ));
        }
        let credential = |key| std::env::var(key).map_err(|_| Failure::internal("MicrosoftSync not configured"));
        let body = form(&[
            ("scope", "https://graph.microsoft.com/.default"),
            ("grant_type", "client_credentials"),
            ("client_id", &credential("MICROSOFT_SYNC_CLIENT_ID")?),
            ("client_secret", &credential("MICROSOFT_SYNC_CLIENT_SECRET")?),
        ]);
        let response = service_request(
            "POST",
            &format!("{}/{}/oauth2/v2.0/token", self.login, self.tenant),
            &[("Content-Type", "application/x-www-form-urlencoded")],
            body.as_bytes(),
        )
        .await
        .map_err(|_| Failure::retry("Microsoft login failed"))?;
        if !(200..300).contains(&response.status) {
            return Err(Failure::http(response.status, response.header("retry-after")));
        }
        let data: Value = serde_json::from_slice(&response.body)
            .map_err(|_| Failure::internal("Invalid Microsoft login response"))?;
        self.token = Some(
            data["access_token"]
                .as_str()
                .ok_or_else(|| Failure::internal("Missing Microsoft access token"))?
                .into(),
        );
        Ok(())
    }

    pub async fn request(&mut self, method: &'static str, path: &str, data: Value) -> Result<Value> {
        self.authorize().await?;
        let auth = format!("Bearer {}", self.token.as_deref().unwrap_or_default());
        let bytes = if data.is_null() {
            vec![]
        } else {
            data.to_string().into_bytes()
        };
        let url = format!("{}{path}", self.base);
        let response = service_request(
            method,
            &url,
            &[("Authorization", &auth), ("Content-Type", "application/json")],
            &bytes,
        )
        .await
        .map_err(|_| Failure::retry("Microsoft Graph request failed"))?;
        if !(200..300).contains(&response.status) {
            let message = String::from_utf8_lossy(&response.body);
            if path == "teams" && response.status == 409 && message.contains("already provisioned") {
                return Ok(Value::Null);
            }
            if path == "teams" && response.status == 400 && message.contains("one or more owners") {
                return Err(Failure::retry("GroupHasNoOwners"));
            }
            return Err(Failure::http(response.status, response.header("retry-after")));
        }
        if response.body.is_empty() {
            return Ok(Value::Null);
        }
        serde_json::from_slice(&response.body).map_err(|_| Failure::internal("Invalid Microsoft Graph response"))
    }

    pub async fn list(&mut self, path: &str, options: &[(&str, &str)]) -> Result<Vec<Value>> {
        let mut path = format!("{path}?{}", form(options));
        let mut values = vec![];
        loop {
            let data = self.request("GET", &path, Value::Null).await?;
            values.extend(
                data["value"]
                    .as_array()
                    .ok_or_else(|| Failure::internal("Invalid Graph list"))?
                    .iter()
                    .cloned(),
            );
            let Some(next) = data["@odata.nextLink"].as_str() else {
                break;
            };
            path = next
                .strip_prefix(GRAPH)
                .ok_or_else(|| Failure::internal("Invalid Graph pagination host"))?
                .to_owned();
        }
        Ok(values)
    }

    pub async fn change(&mut self, id: &str, add: bool, members: &[String], owners: &[String]) -> Result<Vec<String>> {
        let mut missing = vec![];
        let paths = owners
            .iter()
            .map(|v| ("owners", v))
            .chain(members.iter().map(|v| ("members", v)))
            .collect::<Vec<_>>();
        for batch in paths.chunks(20) {
            let directory = |user: &str| format!("{GRAPH}directoryObjects/{user}");
            if add {
                let mut body = json!({});
                for &(role, user) in batch {
                    let key = format!("{role}@odata.bind");
                    if body[&key].is_null() {
                        body[&key] = json!([]);
                    }
                    body[&key].as_array_mut().unwrap().push(json!(directory(user)));
                }
                match self.request("PATCH", &format!("groups/{id}"), body).await {
                    Ok(_) => continue,
                    Err(e) if matches!(e.status, 400 | 404) => {}
                    Err(e) => return Err(e),
                }
            }
            let mut requests = vec![];
            for role in ["members", "owners"] {
                for &(_, user) in batch.iter().filter(|(r, _)| *r == role) {
                    let key = format!("{role}_{user}");
                    requests.push(if add {json!({"id":key,"method":"POST","url":format!("/groups/{id}/{role}/$ref"),"headers":{"Content-Type":"application/json"},"body":{"@odata.id":directory(user)}})}
                        else{json!({"id":key,"method":"DELETE","url":format!("/groups/{id}/{role}/{user}/$ref")})});
                }
            }
            let result = self.request("POST", "$batch", json!({"requests":requests})).await?;
            for item in result["responses"]
                .as_array()
                .ok_or_else(|| Failure::internal("Invalid Graph batch"))?
            {
                let code = item["status"].as_u64().unwrap_or_default() as u16;
                let message = item["body"]["error"]["message"].as_str().unwrap_or_default();
                if add
                    && code == 404
                    && let Some((_, user)) = item["id"].as_str().and_then(|v| v.split_once('_'))
                    && message.contains(user)
                {
                    missing.push(user.to_owned());
                } else if !((200..300).contains(&code)
                    || (!add && code == 404)
                    || (add && code == 400 && message.contains("already exist")))
                {
                    let retry_after = item["headers"].as_object().and_then(|h| {
                        h.iter()
                            .find(|(k, _)| k.eq_ignore_ascii_case("retry-after"))
                            .and_then(|(_, v)| {
                                v.as_str()
                                    .map(str::to_owned)
                                    .or_else(|| v.as_i64().map(|n| n.to_string()))
                            })
                    });
                    return Err(Failure::http(code, retry_after.as_deref()));
                }
            }
        }
        Ok(missing)
    }
}
