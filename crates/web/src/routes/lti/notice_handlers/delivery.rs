//! Lti::PlatformNotificationService#send_notice_batch.
use super::*;
use super::super::{authorize, crypto, launches::{self, eula::{self, CLAIM}}, settings};
use chrono::{NaiveDateTime, SecondsFormat};

pub(in crate::routes::lti) struct Delivery<'a> {
    pub app: &'a AppState,
    pub pool: &'a canvas_db::PgPool,
    pub now: NaiveDateTime,
    pub shard: i64,
    pub request_id: &'a str,
    pub host: &'a str,
}

pub(in crate::routes::lti) struct Contribution {
    pub version: i64,
    pub status: &'static str,
    pub actor: Option<i64>,
}

fn iso(t: NaiveDateTime) -> String {
    t.and_utc().to_rfc3339_opts(SecondsFormat::Secs, true)
}

impl Delivery<'_> {
    async fn context(&self, kind: &str, id: i64) -> Result<(String, Value), Fallback> {
        let (stored, mut claim) = if kind == "Course" {
            let course = db::find_course(self.pool, id).await?.ok_or(Fallback::NOT_FOUND)?;
            let claim = eula::LaunchCtx::course(&course).claim("");
            (course.lti_context_id, claim)
        } else {
            let account = db::find_account(self.pool, id).await?.ok_or(Fallback::NOT_FOUND)?;
            (account.lti_context_id, json!({"type":["Account"], "title":account.name}))
        };
        let opaque = match stored {
            Some(value) => value,
            None => save_opaque_id(self.pool, self.app.encryption_keys.current(), self.shard, kind, id, self.now).await?,
        };
        claim["id"] = json!(opaque);
        Ok((opaque, claim))
    }

    async fn claims(&self, tool: &db::ExternalToolRow, kind: &str, course_id: Option<i64>) -> Result<Map<String,Value>, Fallback> {
        let key = tool.developer_key_id.ok_or_else(|| Fallback::nil_method("global_id"))?;
        let aud = (self.shard * IDS_PER_SHARD + key).to_string();
        let (opaque, mut context) = self.context(tool.context_type.as_deref().unwrap_or("Account"), tool.context_id.ok_or(Fallback::NOT_FOUND)?).await?;
        if let Some(id) = course_id {
            context = self.context("Course", id).await?.1;
        }
        let now = self.now.and_utc().timestamp();
        let mut claims = Map::new();
        claims.insert(format!("{CLAIM}version"), json!("1.3.0"));
        claims.insert(format!("{CLAIM}notice"), json!({"id":crypto::random_uuid_v4(), "timestamp":iso(self.now), "type":kind}));
        claims.insert(format!("{CLAIM}deployment_id"), json!(settings::deployment_id(tool.id, &opaque)));
        claims.insert(format!("{CLAIM}context"), context);
        claims.insert("aud".into(), json!(aud));
        claims.insert("azp".into(), json!(aud));
        claims.insert("exp".into(), json!(now+3600));
        claims.insert("iat".into(), json!(now));
        claims.insert("iss".into(), json!(crate::security_yml::lti_iss().unwrap_or_default()));
        claims.insert("nonce".into(), json!(crypto::random_uuid_v4()));
        Ok(claims)
    }

    async fn send(&self, url: &str, batch: &[Map<String,Value>]) -> Result<(), Fallback> {
        let raw = authorize::present_key_raw(self.pool, self.app.test_mode).await.ok_or_else(unsigned_notice)?;
        let jwk: Map<String,Value> = serde_json::from_str(&raw).map_err(|e| Fallback::raised("JSON::ParserError", e.to_string()))?;
        let mut notices = Vec::new();
        for claims in batch {
            let jwt = crypto::sign_jwt_rs256_jwk(&Value::Object(claims.clone()), &jwk).ok_or_else(unsigned_notice)?;
            notices.push(json!({"jwt":jwt}));
        }
        crate::routes::auth::send_notification(self.app, self.now.and_utc(), self.request_id,
            &format!("pns-notify/{}", crypto::random_uuid_v4()), &json!({"notices": notices}).to_string(),
            "webhook", &json!({"url":url}).to_string(), false).await
    }

    pub(super) async fn hello(&self, tool: &db::ExternalToolRow, url: &str) -> Result<(), Fallback> {
        let mut claims = self.claims(tool, HELLO_WORLD, None).await?;
        claims.insert("https://www.instructure.com/hello_world".into(), json!({
            "title":"Hello World!", "message":"Congratulations! You have successfully subscribed to LtiHelloWorldNotice in Canvas."
        }));
        self.send(url, &[claims]).await
    }

    pub(in crate::routes::lti) async fn assets(
        &self, processor: i64, handler: &rows::SupportNoticeHandler, assignment: &rows::ApAssignmentCtx,
        sub: Option<&rows::ApSubmissionRow>, entries: &[Contribution], files: &[i64],
    ) -> Result<(), Fallback> {
        let tool = db::find_external_tool(self.pool, handler.context_external_tool_id).await?.ok_or(Fallback::NOT_FOUND)?;
        let course = db::find_course(self.pool, assignment.context_id).await?.ok_or(Fallback::NOT_FOUND)?;
        let (id, title, custom) = rows::notice_activity(self.pool, processor).await?;
        let saved = match sub {
            Some(s) => canvas_db::submissions_grading::load_submission_by_id(self.pool, s.id).await?,
            None => None,
        };
        let mut batch = Vec::new();
        let base = format!("http://{}/api/lti/asset_processors/{processor}", self.host);
        for i in 0..entries.len().max(1) {
            let mut claims = self.claims(&tool, &handler.notice_type, Some(course.id)).await?;
            let mut locators = Vec::new();
            let (actor, author, suffix) = if let Some(entry) = entries.get(i) {
                let e = rows::notice_contribution(self.pool, entry.version).await?;
                let mut value = json!({"id":e.lti_id, "created":iso(e.created_at), "updated":iso(e.updated_at), "status":entry.status});
                if let Some(parent) = e.parent { value["parent"] = json!(parent); }
                claims.insert(format!("{CLAIM}contribution"), value);
                locators.push(rows::AssetLocator::Entry(entry.version));
                locators.extend(e.attachment_id.map(rows::AssetLocator::File));
                (entry.actor.unwrap_or(e.user_id), e.user_id, format!("{}:{}",entry.version,e.attachment_id.map(|n| n.to_string()).unwrap_or_default()))
            } else {
                let s = sub.ok_or(Fallback::NOT_FOUND)?;
                if s.submission_type.as_deref() == Some("online_text_entry") {
                    locators.push(rows::AssetLocator::Text(s.attempt.unwrap_or_default()));
                } else {
                    locators.extend(files.iter().copied().map(rows::AssetLocator::File));
                }
                (s.user_id, s.user_id, s.attempt.map(|n| n.to_string()).unwrap_or_default())
            };
            let (lti, legacy) = db::user_lti_ids(self.pool, actor).await?;
            let subject = db::find_past_lti_user_id(self.pool, actor, "Course", course.id).await?.or(lti.clone());
            claims.insert("sub".into(),json!(subject));
            if legacy.is_some() && legacy != lti {
                claims.insert(format!("{CLAIM}lti1p1"),json!({"user_id":legacy}));
            }
            let roles = eula::all_roles_lti13(self.pool, actor, Some(course.id), course.account_id, course.root_account_id).await?;
            claims.insert(format!("{CLAIM}roles"),json!(roles));
            launches::notice_fields(self.pool,&tool,&course,actor,self.shard,self.host,custom.as_deref(),&mut claims).await?;
            claims.insert(format!("{CLAIM}for_user"),json!({"user_id":db::user_lti_ids(self.pool, author).await?.0}));
            claims.insert(format!("{CLAIM}activity"),json!({"id":id,"title":title}));
            claims.insert(format!("{CLAIM}eulaservice"),json!({
                "url":format!("http://{}/api/lti/asset_processor_eulas/{}",self.host,tool.id),
                "scope":[eula::EULA_USER_SCOPE,eula::EULA_DEPLOYMENT_SCOPE]
            }));
            let mut assets = Vec::new();
            if let Some(s) = &saved {
                claims.insert(format!("{CLAIM}submission"),json!({"id":format!("{}:{suffix}",s.lti_id.as_deref().unwrap_or_default())}));
                for loc in locators {
                    let Some(a) = rows::notice_asset(self.pool,s.id,loc).await? else { continue };
                    let size = if matches!(loc, rows::AssetLocator::Text(_)) {
                        sub.and_then(|s| s.body.as_ref()).map(|b| b.len() as i64)
                    } else { a.size };
                    let mut asset = json!({"asset_id":a.uuid, "sha256_checksum":a.digest, "timestamp":a.timestamp.map(iso),
                        "size":size, "content_type":a.content_type, "url":format!("{base}/assets/{}",a.uuid)});
                    if let Some(title) = a.title { asset["title"] = json!(title); asset["filename"] = json!(title); }
                    assets.push(asset);
                }
            }
            if !assets.is_empty() {
                claims.insert(format!("{CLAIM}assetreport"),json!({"scope":["https://purl.imsglobal.org/spec/lti/scope/report"],"report_url":format!("{base}/reports")}));
            }
            claims.insert(format!("{CLAIM}assetservice"),json!({"scope":["https://purl.imsglobal.org/spec/lti/scope/asset.readonly"],"assets":assets}));
            batch.push(claims);
        }
        for chunk in batch.chunks(handler.max_batch_size.map_or(batch.len(), |n| n.max(1) as usize)) {
            self.send(&handler.url,chunk).await?;
        }
        Ok(())
    }
}
