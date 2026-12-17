//! LlmConversation::HttpClient and AiExperiences' conversation services.
use canvas_core::yaml::{self, Value as Y};
use canvas_db::{PgPool, accounts_rows as accounts, feature_flags::ContextRef, polls_ai as db};
use serde_json::{Value, json};

use crate::{
    api::Fallback,
    canvas_http::{self, HttpError},
    ctx::Ctx,
    routes::auth::redis_client::RedisClient,
};

pub(super) enum ServiceError {
    Conversation(String),
    Conflict(String),
}

impl From<String> for ServiceError {
    fn from(message: String) -> Self {
        Self::Conversation(message)
    }
}

impl From<&str> for ServiceError {
    fn from(message: &str) -> Self {
        Self::Conversation(message.to_owned())
    }
}

impl ServiceError {
    pub(super) fn message(self) -> Result<String, Fallback> {
        match self {
            Self::Conversation(message) => Ok(message),
            Self::Conflict(message) => Err(Fallback::raised("LlmConversation::Errors::ConflictError", message)),
        }
    }
}

pub(super) struct Client {
    pub(super) base: Option<String>,
    pool: PgPool,
    account_id: i64,
    account_uuid: String,
    pub root_uuid: Option<String>,
    pub user_uuid: Option<String>,
    bearer: Option<String>,
    refresh: Option<String>,
    cache_key: Option<String>,
    test_mode: bool,
    now: chrono::NaiveDateTime,
}

impl Client {
    pub async fn load(ctx: &Ctx, account_id: i64) -> Result<Self, Fallback> {
        Self::load_for(ctx, account_id, false).await
    }

    async fn load_for(ctx: &Ctx, account_id: i64, initial: bool) -> Result<Self, Fallback> {
        let pool = ctx.app.db.default_pool();
        let test_mode = ctx.app.test_mode;
        let mut client = Self {
            base: canvas_db::settings::get(pool, "llm_conversation_base_url").await?,
            pool: pool.clone(),
            account_id,
            account_uuid: String::new(),
            root_uuid: None,
            user_uuid: None,
            bearer: None,
            refresh: None,
            cache_key: None,
            test_mode,
            now: ctx.clock.now_naive(),
        };
        if client.base.is_none() {
            return Ok(client);
        }
        let account = accounts::find_account(pool, account_id)
            .await?
            .ok_or(Fallback::NOT_FOUND)?;
        client.root_uuid = if account.is_root() {
            account.uuid.clone()
        } else {
            accounts::find_account(pool, account.root_account_id)
                .await?
                .and_then(|a| a.uuid)
        };
        client.account_uuid = account.uuid.unwrap_or_default();
        if let Some(login) = &ctx.login {
            client.user_uuid = canvas_db::users::profile(pool, login.user.id)
                .await?
                .and_then(|u| u.uuid);
        }
        if initial {
            client.bearer = crate::inst_access::credentials_section("llm_conversation_service", test_mode)
                .and_then(|section| section["initial_token"].as_str().map(str::to_owned));
            return Ok(client);
        }
        let v2 = v2_enabled(ctx, account_id).await?;
        if v2 {
            let global = crate::routes::speedgrader::common::global_id(pool, account_id).await?;
            let key = format!("llm_conversation_service:auth:{global}:api_token");
            let setting = account
                .settings
                .as_deref()
                .map(crate::api::raised::yaml)
                .transpose()?;
            let tokens = setting
                .as_ref()
                .and_then(|s| s.get("llm_conversation_service"));
            let token = |k| {
                tokens
                    .and_then(|s| s.get(k))
                    .and_then(Y::as_str)
                    .map(str::to_owned)
            };
            client.refresh = token("refresh_jwt_token");
            client.bearer = RedisClient::connect(test_mode)
                .ok()
                .and_then(|mut redis| redis.get(&key).ok().flatten());
            client.cache_key = Some(key);
            if client.bearer.is_none() {
                client.bearer = token("api_jwt_token");
                client.store_token();
            }
        } else {
            client.bearer =
                crate::inst_access::credentials_section("llm_conversation_bearer_token", test_mode)
                    .and_then(|s| s.as_str().map(str::to_owned));
        }
        Ok(client)
    }

    fn store_token(&self) {
        if let Some(token) = self.bearer.as_deref().filter(|v| !v.is_empty())
            && let Some(key) = &self.cache_key
            && let Ok(mut redis) = RedisClient::connect(self.test_mode)
        {
            let _ = redis.setex(key, 3600, token);
        }
    }

    async fn send(
        &self,
        method: &'static str,
        path: &str,
        body: Option<&Value>,
        token: Option<&str>,
    ) -> Result<(u16, Vec<u8>), String> {
        let base = self
            .base
            .as_deref()
            .ok_or("llm_conversation_base_url setting is not configured")?;
        let token = token.ok_or("Bearer token not configured for LLM Conversation Service")?;
        let url = format!("{base}{path}");
        let body = body.map_or_else(Vec::new, |payload| payload.to_string().into_bytes());
        let response = canvas_http::service_request(
            method,
            &url,
            &[
                ("Content-Type", "application/json"),
                ("Authorization", &format!("Bearer {token}")),
                ("x-account-id", &self.account_uuid),
            ],
            &body,
        )
        .await
        .map_err(|e| match e {
            HttpError::OpenTimeout => "Net::OpenTimeout".into(),
            HttpError::ReadTimeout => "Net::ReadTimeout".into(),
            HttpError::Unresolvable => "getaddrinfo: Name or service not known".into(),
            HttpError::Io(message) => message,
            _ => format!("bad URI(is not URI?): {url:?}"),
        })?;
        Ok((response.status, response.body))
    }

    async fn refresh_token(&mut self) -> Result<(), String> {
        let token = self
            .refresh
            .as_deref()
            .filter(|t| !t.is_empty())
            .ok_or("No refresh token available for account")?;
        let (status, body) = self
            .send("POST", "/token/refresh", None, Some(token))
            .await?;
        if !(200..300).contains(&status) {
            return Err("Token refresh failed".to_owned());
        }
        let data: Value = serde_json::from_slice(&body).map_err(|e| e.to_string())?;
        self.save_tokens(&data).await
    }

    async fn save_tokens(&mut self, data: &Value) -> Result<(), String> {
        self.bearer = data["api_token"].as_str().map(str::to_owned);
        self.refresh = data["refresh_token"].as_str().map(str::to_owned);
        let account = accounts::find_account(&self.pool, self.account_id)
            .await
            .map_err(|e| e.to_string())?
            .ok_or("Account not found")?;
        let mut settings = account
            .settings
            .as_deref()
            .map(yaml::decode)
            .transpose()
            .map_err(|e| e.to_string())?
            .unwrap_or(Y::Hash(Vec::new()));
        let value = Y::Hash(vec![
            (
                Y::Symbol("api_jwt_token".into()),
                self.bearer.clone().map_or(Y::Nil, Y::Str),
            ),
            (
                Y::Symbol("refresh_jwt_token".into()),
                self.refresh.clone().map_or(Y::Nil, Y::Str),
            ),
        ]);
        if let Y::Hash(attrs) | Y::HashWithIndifferentAccess(attrs) = &mut settings {
            if let Some((_, v)) = attrs
                .iter_mut()
                .find(|(k, _)| matches!(k, Y::Str(s)|Y::Symbol(s) if s=="llm_conversation_service"))
            {
                *v = value;
            } else {
                attrs.push((Y::Symbol("llm_conversation_service".into()), value));
            }
        }
        accounts::update_account_settings(
            &self.pool,
            self.account_id,
            &yaml::encode(&settings),
            self.now,
        )
        .await
        .map_err(|e| e.to_string())?;
        self.store_token();
        Ok(())
    }

    pub async fn request(
        &mut self,
        method: &'static str,
        path: &str,
        payload: Option<Value>,
    ) -> Result<Value, ServiceError> {
        let (mut status, mut body) = self
            .send(method, path, payload.as_ref(), self.bearer.as_deref())
            .await?;
        if status == 401 && self.cache_key.is_some() {
            self.refresh_token().await?;
            (status, body) = self
                .send(method, path, payload.as_ref(), self.bearer.as_deref())
                .await?;
        }
        if !(200..300).contains(&status) {
            let data: Value = serde_json::from_slice(&body).unwrap_or_default();
            let message = data["message"]
                .as_str()
                .or_else(|| data["error"].as_str())
                .map_or_else(
                    || String::from_utf8_lossy(&body).into_owned(),
                    str::to_owned,
                );
            return Err(if status == 409 {
                ServiceError::Conflict(message)
            } else {
                ServiceError::Conversation(message)
            });
        }
        if body.iter().all(u8::is_ascii_whitespace) {
            return Ok(Value::Null);
        }
        serde_json::from_slice(&body).map_err(|e| ServiceError::Conversation(e.to_string()))
    }

    pub async fn messages(
        &mut self,
        id: &str,
        feedback: bool,
        progress: Option<&Value>,
    ) -> Result<Value, ServiceError> {
        let path = format!("/conversations/{id}");
        let user = self.user_uuid.as_deref().filter(|_| feedback);
        let query = user
            .map(|s| {
                format!(
                    "?include_feedback_from={}",
                    form_urlencoded::byte_serialize(s.as_bytes()).collect::<String>()
                )
            })
            .unwrap_or_default();
        let include_feedback = user.is_some();
        let response = self
            .request("GET", &format!("{path}/messages{query}"), None)
            .await?;
        let rows = response["data"].as_array().ok_or("Missing messages")?;
        let mut messages = Vec::new();
        for row in rows {
            let role = if row["is_llm_message"] == true {
                "Assistant"
            } else {
                "User"
            };
            let mut msg = json!({"id": row["id"], "role": role, "text": row["text"]});
            if include_feedback {
                msg["feedback"] = row["feedback"].as_array().map_or(json!([]), |a| json!(a));
            }
            messages.push(msg);
        }
        let last = rows
            .last()
            .map(|m| &m["learning_objective_progress"])
            .filter(|v| !v.is_null());
        let details;
        let objectives = match progress {
            Some(p) if feedback && !p.is_null() => Some(p),
            Some(p) => last.or(Some(p)),
            None if last.is_none() => {
                details = self.request("GET", &path, None).await?;
                Some(&details["data"]["learning_objective_progress"])
            }
            None => last,
        };
        Ok(
            json!({"messages": messages, "progress": objectives.filter(|v| !v.is_null()).map(format_progress)}),
        )
    }

    pub async fn start(
        &mut self,
        exp: &db::AiExperienceRow,
    ) -> Result<(Option<String>, Value), ServiceError> {
        let root = self.root_uuid.as_deref().unwrap_or("default");
        let mut data = json!({"root_account_id":root, "account_id":root, "user_id":self.user_uuid.as_deref().unwrap_or("anonymous"),
            "prompt_code":"alpha", "workflow_state":"active", "auto_initialize":true});
        if let Some(id) = &exp.llm_conversation_context_id {
            data["conversation_context_id"] = json!(id);
        } else {
            data["variables"] = json!({"scenario":exp.pedagogical_guidance, "facts":exp.facts, "learning_objectives":exp.learning_objective});
        }
        let response = self.request("POST", "/conversations", Some(data)).await?;
        let id = response["data"]["id"].as_str();
        let messages = self
            .messages(
                id.unwrap_or(""),
                false,
                Some(&response["data"]["learning_objective_progress"]),
            )
            .await?;
        Ok((id.map(str::to_owned), messages))
    }
}

fn format_progress(data: &Value) -> Value {
    let objectives = data["objectives"].as_array().map_or(&[][..], Vec::as_slice);
    let current = objectives
        .iter()
        .filter(|item| item["status"] == "covered")
        .count();
    let percentage = if objectives.is_empty() {
        0
    } else {
        (current as f64 / objectives.len() as f64 * 100.0).round() as usize
    };
    json!({"current":current, "total":objectives.len(), "percentage":percentage, "objectives":objectives})
}

/// Status polling updates only context_index_status, preserving updated_at.
pub(super) async fn sync_status(
    ctx: &Ctx,
    account: i64,
    experiences: &mut [db::AiExperienceRow],
    index: bool,
) -> Result<Vec<String>, Fallback> {
    let mut failed = Vec::new();
    let mut client = None;
    for exp in experiences {
        if index && exp.context_index_status != "in_progress" {
            continue;
        }
        let Some(id) = exp
            .llm_conversation_context_id
            .as_deref()
            .filter(|s| !s.is_empty())
        else {
            continue;
        };
        if client.is_none() {
            // The service constructor runs outside sync_index_status's rescue.
            let loaded = Client::load(ctx, account).await?;
            if loaded.base.is_none() {
                return Err(Fallback::raised("LlmConversation::Errors::ConversationError",
                    "llm_conversation_base_url setting is not configured".into()));
            }
            client = Some(loaded);
        }
        let Some(service) = &mut client else { continue };
        let Ok(data) = service
            .request("GET", &format!("/contexts/{id}/documents"), None)
            .await
        else {
            continue;
        };
        let Some(docs) = data["documents"].as_array().filter(|v| !v.is_empty()) else {
            continue;
        };
        let status = if docs.iter().all(|d| d["status"] == "completed") {
            "completed"
        } else if docs.iter().any(|d| d["status"] == "failed") {
            "failed"
        } else {
            "in_progress"
        };
        let ids = docs
            .iter()
            .filter(|d| d["status"] == "failed")
            .filter_map(|d| d["id"].as_str().map(str::to_owned))
            .collect::<Vec<_>>();
        exp.context_index_status = status.to_owned();
        failed.extend(
            db::set_context_status(ctx.app.db.default_pool(), exp.id, status, &ids)
                .await
                .map_err(Fallback::after_write)?,
        );
    }
    Ok(failed)
}

/// AiExperience#sync_context_files. Resolve all attachment URLs and DB
/// lookups first. Failed document calls abort the save. Prompt/context
/// failures are logged and ignored by the model.
#[allow(clippy::too_many_arguments)]
pub(super) async fn sync_context(
    ctx: &Ctx,
    course: &db::CourseRow,
    existing: Option<&db::AiExperienceRow>,
    upload: bool,
    changes: Option<&[i64]>,
    files: &[Value],
    guidance: &str,
    facts: Option<&str>,
    objective: &str,
) -> Result<db::ContextSync, Fallback> {
    let mut plan = db::ContextSync::default();
    let changed = existing.is_some_and(|exp| {
        exp.facts.as_deref() != facts
            || exp.learning_objective != objective
            || exp.pedagogical_guidance != guidance
    });
    if let Some(exp) = existing
        && (exp.llm_conversation_context_id.is_none() || (!changed && changes.is_none()))
    {
        return Ok(plan);
    }
    let pool = ctx.app.db.default_pool();
    let current = match existing {
        Some(exp) if changes.is_some() => db::context_documents(pool, exp.id).await?,
        _ => Vec::new(),
    };
    let shard = canvas_db::default_shard_id(pool).await?;
    let global = |id| crate::routes::gradebook::global_id(shard, id);
    let mut client = Client::load(ctx, course.account_id).await?;
    let mut data = json!({"scenario":guidance, "facts":facts, "learning_objectives":objective, "root_account_uuid":client.root_uuid});
    if upload {
        data["context_files"] = json!([]);
    }
    if existing.is_none() {
        let Ok(prompt) = client.request("GET", "/prompts/by-code/alpha", None).await else {
            return Ok(plan);
        };
        let payload = json!({"type":"assignment","data":data,"prompt_id":prompt["data"]["id"]});
        let Ok(result) = client
            .request("POST", "/conversation-context", Some(payload))
            .await
        else {
            return Ok(plan);
        };
        plan.created_id = result["data"]["id"].as_str().map(str::to_owned);
    }
    let Some(context) = existing
        .and_then(|exp| exp.llm_conversation_context_id.as_deref())
        .or(plan.created_id.as_deref())
    else {
        return Ok(plan);
    };
    let invalid = |error: ServiceError| {
        let message = match error.message() {
            Ok(message) => message,
            Err(f) => return f,
        };
        Fallback::raised(
            "ActiveRecord::RecordInvalid",
            format!("Validation failed: {message}"),
        )
    };
    if let Some(incoming) = changes {
        for (attachment, document) in &current {
            if !incoming.contains(attachment)
                && let Some(doc) = document.as_deref().filter(|s| !s.is_empty())
            {
                client
                    .request(
                        "DELETE",
                        &format!("/contexts/{context}/documents/{doc}"),
                        None,
                    )
                    .await
                    .map_err(&invalid)?;
            }
        }
    }
    if upload {
        let mut docs = Vec::new();
        for file in files {
            let Some(id) = file["id"].as_str().and_then(|s| s.parse::<i64>().ok()) else {
                continue;
            };
            if changes.is_some() && !current.iter().any(|(old, _)| *old == id) {
                let body = json!({"url":file["url"], "sourceType":"file"});
                let doc = client
                    .request(
                        "POST",
                        &format!("/contexts/{context}/documents"),
                        Some(body),
                    )
                    .await
                    .map_err(&invalid)?;
                plan.documents.push((
                    id,
                    doc["id"]
                        .as_str()
                        .filter(|s| !s.is_empty())
                        .map(str::to_owned),
                ));
            }
            docs.push(json!({"source":"canvas","sourceType":"file","sourceId":format!("file-{}", global(id)),
                "metadata":{"courseId":global(course.id).to_string(),"title":file["display_name"]},"url":file["url"]}));
        }
        data["context_files"] = Value::Array(docs);
    }
    if changed || changes.is_some() {
        let _ = client
            .request(
                "PATCH",
                &format!("/conversation-context/{context}"),
                Some(json!({"data":data})),
            )
            .await;
    }
    Ok(plan)
}

async fn v2_enabled(ctx: &Ctx, account_id: i64) -> Result<bool, Fallback> {
    let pool = ctx.app.db.default_pool();
    let test_mode = ctx.app.test_mode;
    let env = canvas_flags::Env {
        pool,
        registry: &ctx.app.flags,
        site_admin_id: Some(crate::site_admin::id(ctx).await?),
        domain_root_account_id: Some(ctx.domain_root_account.id),
        local: test_mode,
    };
    let mut v2 = false;
    if let Some(target) = canvas_flags::Target::load(&env, ContextRef::Account(account_id))
        .await
        .map_err(super::eval_fallback)?
    {
        v2 = env
            .feature_enabled(&target, "ai_experiences_v2_auth")
            .await
            .map_err(super::eval_fallback)?;
    }
    Ok(v2)
}

/// Use the bootstrap credential for provisioning. A 409 means the
/// account already exists, so the saved credentials remain untouched.
pub async fn provision_account(ctx: &Ctx, account_id: i64) -> Result<(), String> {
    if !v2_enabled(ctx, account_id)
        .await
        .map_err(|e| e.0.to_owned())?
    {
        let account = accounts::find_account(ctx.app.db.default_pool(), account_id)
            .await
            .map_err(|e| e.to_string())?
            .ok_or("Account not found")?;
        return Err(format!(
            "Account {} attempted to provision while AI Experiences V2 Auth Feature Flag was disabled",
            account.uuid.unwrap_or_default()
        ));
    }
    let mut client = Client::load_for(ctx, account_id, true)
        .await
        .map_err(|e| e.0.to_owned())?;
    let payload = json!({"account_id":client.account_uuid, "root_account_id":client.root_uuid});
    let result = match client.request("POST", "/provision", Some(payload)).await {
        Ok(value) => value,
        Err(ServiceError::Conflict(_)) => return Ok(()),
        Err(ServiceError::Conversation(message)) => return Err(message),
    };
    let global = crate::routes::speedgrader::common::global_id(&client.pool, account_id)
        .await
        .map_err(|e| e.0.to_owned())?;
    client.cache_key = Some(format!("llm_conversation_service:auth:{global}:api_token"));
    client
        .save_tokens(
            result
                .get("data")
                .filter(|v| !v.is_null())
                .unwrap_or(&result),
        )
        .await
}
