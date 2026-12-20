//! Turnitin's LTI 1 outcome callbacks sign both the placement request and
//! the separate content download. Never store the client on a follow-up job.
use super::{Call, Env, JobError, R, dates::field, lti_download};
use canvas_core::{
    id::IDS_PER_SHARD,
    yaml::{self, Value as Y},
};
use canvas_db::{files_store as files, lti_rows, turnitin_rows};
use canvas_jobs::queue::Strand;
use canvas_jobs::ruby::{self, PerformableMethod, RubyJob, RubyOptions, Sender};
use canvas_web_core::{canvas_http, file_store, routes::lti::{crypto, tool_finder}};
use chrono::{DateTime, NaiveDateTime, TimeDelta};
use serde_json::Value;
use std::collections::BTreeMap;

fn invalid() -> JobError {
    JobError::new("Invalid Turnitin outcome response")
}
fn record(args: &R, name: &str, kind: &str) -> Result<i64, JobError> {
    match field(args, name) {
        Some(R::ActiveRecord { class, id }) if class == kind => Ok(*id),
        _ => Err(invalid()),
    }
}

struct Client {
    params: BTreeMap<String, String>,
    tool: lti_rows::ExternalToolRow,
    course: i64,
    account: i64,
    root: i64,
    assignment: i64,
    user: i64,
}
impl Client {
    async fn load(env: &Env<'_>, receiver: &R) -> Result<Self, JobError> {
        let user = record(receiver, "user", "User")?;
        let assignment = record(receiver, "assignment", "Assignment")?;
        let tool = record(receiver, "tool", "ContextExternalTool")?;
        Self::for_records(env, user, assignment, tool).await
    }

    /// `Turnitin::TiiClient.new(user, assignment, tool, _)`'s LTI params.
    async fn for_records(env: &Env<'_>, user: i64, assignment: i64, tool: i64) -> Result<Self, JobError> {
        let pool = env.pool;
        let tool = lti_rows::find_external_tool(pool, tool)
            .await?
            .ok_or_else(|| JobError::not_found("ContextExternalTool"))?;
        let (course,title,account,root,context):(i64,String,i64,i64,Option<String>)=sqlx::query_as(
            "SELECT c.id,c.name,c.account_id,c.root_account_id,c.lti_context_id FROM courses c JOIN assignments a ON a.context_id=c.id WHERE a.id=$1"
        ).bind(assignment).fetch_one(pool).await?;
        let shard = canvas_db::default_shard_id(pool).await?;
        let app = super::super::app();
        let opaque = |kind: &str, id: i64| {
            crypto::hmac_sha1_hex(
                &format!("{kind}_{}", shard * IDS_PER_SHARD + id),
                app.encryption_keys.current(),
            )
        };
        let uid = match lti_rows::user_lti_ids(pool, user).await?.1 {
            Some(id) => id,
            None => {
                let id = opaque("user", user);
                lti_rows::set_user_lti_context_id(pool, user, &id, env.now()).await?;
                id
            }
        };
        let cid = match context {
            Some(id) => id,
            None => {
                let id = opaque("course", course);
                lti_rows::set_course_lti_context_id(pool, course, &id, env.now()).await?;
                id
            }
        };
        let email = canvas_db::courses_rows::user_primary_email(pool, user)
            .await?
            .unwrap_or_default();
        let params = BTreeMap::from([
            ("roles".into(), "Learner".into()),
            ("lti_message_type".into(), "basic-lti-launch-request".into()),
            ("lti_version".into(), "LTI-1p0".into()),
            ("user_id".into(), uid),
            ("context_id".into(), cid),
            ("context_title".into(), title),
            ("lis_person_contact_email_primary".into(), email),
            ("oauth_callback".into(), "about:blank".into()),
        ]);
        Ok(Self {
            params,
            tool,
            course,
            account,
            root,
            assignment,
            user,
        })
    }
    async fn post(
        &self,
        env: &Env<'_>,
        url: &str,
    ) -> Result<canvas_http::HttpFullResponse, JobError> {
        let mut params = self.params.clone();
        params.insert("resource_link_id".into(), crypto::random_hex(32));
        let signed = crypto::sign_lti1_post_params(
            params,
            url,
            &self.tool.consumer_key,
            &self.tool.shared_secret,
            true,
            env.now().and_utc().timestamp(),
            &crypto::random_hex(16),
        )
        .ok_or_else(invalid)?;
        let body = signed
            .iter()
            .map(|(k, v)| format!("{}={}", crypto::oauth_escape(k), crypto::oauth_escape(v)))
            .collect::<Vec<_>>()
            .join("&");
        canvas_http::request_checked(
            "POST",
            url,
            &[("Content-Type", "application/x-www-form-urlencoded")],
            body.as_bytes(),
            env.local,
        )
        .await
        .map_err(|e| JobError::new(format!("{e:?}")))
    }

    async fn update(
        &self,
        env: &Env<'_>,
        id: i64,
        asset: &str,
        fields: Vec<(Y, Y)>,
        submitted: bool,
    ) -> Result<(), JobError> {
        let pool = env.pool;
        let sub = turnitin_rows::submission(pool, id)
            .await?
            .ok_or_else(|| JobError::not_found("Submission"))?;
        if sub.user_id != self.user {
            return Err(invalid());
        }
        let mut data = match sub.turnitin_data.as_deref() {
            Some(s) if !s.is_empty() => {
                yaml::decode(s).map_err(|e| JobError::new(e.ruby_message()))?
            }
            _ => Y::Hash(Vec::new()),
        };
        let Y::Hash(rows) = &mut data else {
            return Err(invalid());
        };
        let idx = rows
            .iter()
            .position(|(k, _)| k.as_str() == Some(asset))
            .unwrap_or_else(|| {
                rows.push((Y::Str(asset.into()), Y::Hash(Vec::new())));
                rows.len() - 1
            });
        let Y::Hash(report) = &mut rows[idx].1 else {
            return Err(invalid());
        };
        for (k, v) in fields {
            if let Some((_, old)) = report.iter_mut().find(|(key, _)| key == &k) {
                *old = v
            } else {
                report.push((k, v))
            }
        }
        let now = env.now();
        turnitin_rows::save(
            pool,
            id,
            Some(&yaml::encode(&data)),
            self.user,
            self.assignment,
            sub.submission_type.is_some() || sub.excused.unwrap_or(false),
            now,
        )
        .await?;
        canvas_web_core::routes::submissions::enqueue_submission_save_jobs(
            pool,
            self.course,
            &[id],
            now,
        )
        .await
        .map_err(|e| JobError::new(e.0))?;
        canvas_db::submissions_grading::refresh_plagiarism_version(
            pool,
            id,
            if submitted {
                canvas_db::submissions_grading::SUBMIT_LEADING
            } else {
                &["workflow_state", "grade", "id"]
            },
        )
        .await?;
        Ok(())
    }

    async fn attach(
        &self,
        env: &Env<'_>,
        filename: &str,
        display: &str,
        mime: &str,
        data: &[u8],
    ) -> Result<i64, JobError> {
        let name = file_store::sanitize_filename(filename);
        if name.is_empty() || matches!(name.as_str(), "." | "..") {
            return Err(invalid());
        }
        let store = file_store::LocalStore::from_env(env.local).map_err(|e| JobError::new(e.0))?;
        let att_root = crate::job_handlers::attachment_root(env.pool, self.root).await?;
        let att = files::insert_attachment_at_position(
            env.pool,
            &files::NewAttachment {
                context_type: "Assignment",
                context_id: self.assignment,
                root_account_id: att_root,
                user_id: Some(self.user),
                folder_id: None,
                filename: &name,
                display_name: display,
                content_type: mime,
                uuid: &file_store::generate_uuid(),
                locked: false,
                file_state: "available",
                workflow_state: "processed",
                category: "uncategorized",
                namespace: Some(&format!("account_{att_root}")),
                size: Some(data.len() as i64),
                md5: Some(&file_store::md5_hex(data)),
                now: env.now(),
            },
            None,
        )
        .await?;
        if let Err(e) = store.write(att.id, &name, data) {
            sqlx::query("DELETE FROM attachments WHERE id=$1")
                .bind(att.id)
                .execute(env.pool)
                .await?;
            return Err(JobError::new(e.to_string()));
        }
        if mime.starts_with("text/") {
            let shard = env.current_shard_id().await?;
            let mut tx = env.pool.begin().await?;
            file_store::enqueue_infer_encoding(&mut tx, att.id, shard, env.now())
                .await
                .map_err(|e| JobError::new(e.0))?;
            tx.commit().await?;
        }
        Ok(att.id)
    }
}

/// `OutcomesResponseTransformer#response` on a non-2xx status.
fn invalid_response(res: &canvas_http::HttpFullResponse) -> JobError {
    const KNOWN: [(&str, &str); 5] = [
        ("api_login_failed", "API Login failed: \"oauth_signature\" incorrect credentials and/or signature calculation"),
        ("api_product_inactive", "API product inactive or expired"),
        ("oauth_consumer_key", "\"oauth_consumer_key\" value is missing or not valid."),
        ("not_enabled", "This integration is not currently enabled. Contact your account administrator."),
        ("not_found", "The requested Object Result could not be found."),
    ];
    let body = String::from_utf8_lossy(&res.body);
    let name = KNOWN.iter().find(|(_, text)| body.contains(text)).map_or("unknown", |(name, _)| name);
    // `body&.truncate(100).inspect`
    let short: String = if body.chars().count() > 100 {
        body.chars().take(97).chain("...".chars()).collect()
    } else {
        body.to_string()
    };
    JobError::raised(
        "TurnitinApi::OutcomesResponseTransformer::InvalidResponse",
        format!(
            "TII returned {} code, content length={}, message {name}, body {}",
            res.status,
            res.body.len(),
            canvas_web_core::api::raised::ruby_inspect_str(&short)
        ),
    )
}

/// `Turnitin::AttachmentManager.update_attachment(submission, attachment)`:
/// download the original file again into the existing attachment.
pub(in crate::job_handlers) async fn update_attachment(
    env: &Env<'_>,
    submission: i64,
    attachment: i64,
) -> Result<(), JobError> {
    let pool = env.pool;
    let (assignment, user, raw): (i64, i64, Option<String>) =
        sqlx::query_as("SELECT assignment_id, user_id, turnitin_data FROM submissions WHERE id=$1")
            .bind(submission)
            .fetch_optional(pool)
            .await?
            .ok_or_else(|| JobError::not_found("Submission"))?;
    let (course, account): (i64, i64) = sqlx::query_as(
        "SELECT c.id, c.account_id FROM courses c JOIN assignments a ON a.context_id=c.id AND a.context_type='Course' WHERE a.id=$1",
    )
    .bind(assignment)
    .fetch_one(pool)
    .await?;
    // `assignment.external_tool_tag.content || Lti::ToolFinder.from_assignment(assignment)`
    let tagged = match turnitin_rows::assignment_external_tool_tag(pool, assignment).await? {
        Some(tag) if matches!(tag.content_type.as_deref(), None | Some("ContextExternalTool")) => match tag.content_id {
            Some(id) => lti_rows::find_external_tool(pool, id).await?.map(|t| t.id),
            None => None,
        },
        _ => None,
    };
    let tool = match tagged {
        Some(id) => Some(id),
        None => find_lti_tool(pool, course, account, assignment).await?,
    };
    let Some(tool) = tool else {
        return Err(JobError::raised("NoMethodError", "undefined method 'consumer_key' for nil"));
    };
    let client = Client::for_records(env, user, assignment, tool).await?;
    // `submission.turnitin_data[attachment.asset_string][:outcome_response]`
    let data = match raw.as_deref() {
        Some(s) if !s.is_empty() => yaml::decode(s).map_err(|e| JobError::new(e.ruby_message()))?,
        _ => Y::Nil,
    };
    let entry = |v: &Y, key: &str| match v {
        Y::Hash(rows) => rows
            .iter()
            .find(|(k, _)| matches!(k, Y::Str(s) | Y::Symbol(s) if s == key))
            .map(|(_, v)| v.clone()),
        _ => None,
    };
    let url = entry(&data, &format!("attachment_{attachment}"))
        .and_then(|a| entry(&a, "outcome_response"))
        .and_then(|o| entry(&o, "outcomes_tool_placement_url"));
    let Some(Y::Str(url)) = url else {
        return Err(JobError::raised("NoMethodError", "undefined method '[]' for nil"));
    };
    let res = client.post(env, &url).await?;
    if !(200..300).contains(&res.status) {
        return Err(invalid_response(&res));
    }
    let json: Value = serde_json::from_slice(&res.body).map_err(|_| invalid())?;
    let launch = json["outcome_originalfile"]["launch_url"].as_str().ok_or_else(invalid)?;
    let download = client.post(env, launch).await?;
    let Some(disposition) = download.header("content-disposition") else {
        return Err(JobError::raised(
            "Turnitin::Errors::OriginalSubmissionUnavailableError",
            format!("Turnitin::Errors::OriginalSubmissionUnavailableError, got {}", download.status),
        ));
    };
    // `content_disposition.match(/filename=("?)(.+)\1/)[2].tr("/", "-")`
    let name = disposition
        .split_once("filename=")
        .map(|(_, rest)| match rest.strip_prefix('"') {
            Some(q) if q.len() > 1 && q.ends_with('"') => &q[..q.len() - 1],
            _ => rest,
        })
        .filter(|n| !n.is_empty())
        .ok_or_else(|| JobError::raised("NoMethodError", "undefined method '[]' for nil"))?
        .replace('/', "-");
    let mime = download.header("content-type").unwrap_or("application/octet-stream");
    // `attachment.uploaded_data = ...; display_name = filename; user ||= user; save!`
    let stored = file_store::replacement_filename(&file_store::sanitize_filename(&name), env.now());
    let store = file_store::LocalStore::from_env(env.local).map_err(|e| JobError::new(e.0))?;
    store.write(attachment, &stored, &download.body).map_err(|e| JobError::new(e.to_string()))?;
    sqlx::query(
        "UPDATE attachments SET filename=$2, display_name=$3, content_type=$4, size=$5, md5=$6,
           user_id=COALESCE(user_id,$7), root_account_id=COALESCE(root_account_id,$8), updated_at=$9
         WHERE id=$1",
    )
    .bind(attachment)
    .bind(&stored)
    .bind(&name)
    .bind(mime)
    .bind(download.body.len() as i64)
    .bind(file_store::md5_hex(&download.body))
    .bind(user)
    .bind(canvas_jobs::worker::job_root_account(env.pool).await?)
    .bind(env.now())
    .execute(pool)
    .await?;
    if mime.starts_with("text/") {
        let shard = env.current_shard_id().await?;
        let mut tx = pool.begin().await?;
        file_store::enqueue_infer_encoding(&mut tx, attachment, shard, env.now())
            .await
            .map_err(|e| JobError::new(e.0))?;
        tx.commit().await?;
    }
    Ok(())
}

fn result_error(msg: &str) -> Vec<(Y, Y)> {
    vec![
        (Y::Symbol("status".into()), Y::Str("error".into())),
        (Y::Symbol("public_error_message".into()), Y::Str(msg.into())),
    ]
}
fn scored(report: &Value) -> Result<Vec<(Y, Y)>, JobError> {
    let number = |v: &Value| {
        v.as_f64()
            .or_else(|| v.as_str()?.parse().ok())
            .unwrap_or(0.)
    };
    let score = number(&report["numeric"]["score"]);
    let state = if score == 0. {
        "none"
    } else if score < 25. {
        "acceptable"
    } else if score < 50. {
        "warning"
    } else if score < 75. {
        "problem"
    } else {
        "failure"
    };
    let mut result = vec![(Y::Symbol("similarity_score".into()), Y::Float(score))];
    for (dest, source) in [
        ("web_overlap", "internet_score"),
        ("publication_overlap", "publications_score"),
        ("student_overlap", "submitted_works_score"),
    ] {
        result.push((
            Y::Symbol(dest.into()),
            Y::Float(number(&report["breakdown"][source])),
        ));
    }
    result.extend([
        (Y::Symbol("state".into()), Y::Str(state.into())),
        (
            Y::Symbol("report_url".into()),
            Y::Str(report["launch_url"].as_str().ok_or_else(invalid)?.into()),
        ),
        (Y::Symbol("status".into()), Y::Str("scored".into())),
    ]);
    Ok(result)
}

async fn enqueue(
    env: &Env<'_>,
    call: &Call,
    retry: Option<i32>,
    submission: Option<(i64, String)>,
) -> Result<(), JobError> {
    let R::Object { class, ivars } = &call.receiver else {
        return Err(invalid());
    };
    let mut fields = ivars.clone();
    let (method, sender, opts) = if let Some((id, asset)) = submission {
        fields.retain(|(k, _)| !matches!(k,R::Str(s) if s=="_turnitin_client"));
        fields.push((R::Str("_turnitin_client".into()), R::Nil));
        (
            PerformableMethod::on_object(class, fields, "update_originality_data")
                .arg(R::ActiveRecord {
                    class: "Submission".into(),
                    id,
                })
                .arg(R::Str(asset)),
            Sender::SelfObject,
            RubyOptions {
                max_attempts: 14,
                shard_id: call.shard_id,
                ..Default::default()
            },
        )
    } else {
        let attempt = retry.ok_or_else(invalid)?;
        fields.retain(|(k, _)| !matches!(k,R::Str(s) if s=="_turnitin_client"));
        (
            PerformableMethod::on_object(class, fields, "new_submission"),
            Sender::SameClass,
            RubyOptions {
                priority: 20,
                max_attempts: 14,
                shard_id: call.shard_id,
                run_at: Some(env.now() + TimeDelta::seconds(i64::from(attempt).pow(4) + 5)),
                ..Default::default()
            },
        )
    };
    let job =
        RubyJob::PerformableMethod(method.sender(if env.local { sender } else { Sender::Bypass }));
    let mut tx = env.pool.begin().await?;
    let canvas_jobs::queue::Enqueued::Inserted(queued) =
        ruby::enqueue(&mut tx, &job, &opts, env.now())
            .await
            .map_err(|e| JobError::new(format!("{e:?}")))?
    else {
        return Err(invalid());
    };
    if let Some(n) = retry {
        sqlx::query("UPDATE delayed_jobs SET attempts=$2 WHERE id=$1")
            .bind(queued)
            .bind(n)
            .execute(&mut *tx)
            .await?;
    }
    tx.commit().await?;
    Ok(())
}

fn parse_uploaded_at(raw: Option<&str>) -> Option<NaiveDateTime> {
    let s = raw?.trim();
    if s.is_empty() {
        return None;
    }
    if let Ok(dt) = DateTime::parse_from_rfc3339(s) {
        return Some(dt.naive_utc());
    }
    for fmt in [
        "%Y-%m-%d %H:%M:%S%.f UTC",
        "%Y-%m-%d %H:%M:%S UTC",
        "%Y-%m-%d %H:%M:%S%.f",
        "%Y-%m-%d %H:%M:%S",
    ] {
        if let Ok(dt) = NaiveDateTime::parse_from_str(s, fmt) {
            return Some(dt);
        }
    }
    None
}

fn ruby_as_json(v: &R) -> R {
    match v {
        R::Symbol(s) => R::Str(s.clone()),
        R::Array(items) => R::Array(items.iter().map(ruby_as_json).collect()),
        R::Hash(entries) | R::HashWithIndifferentAccess(entries) => R::Hash(
            entries
                .iter()
                .map(|(k, val)| {
                    let key = match k {
                        R::Symbol(s) | R::Str(s) => R::Str(s.clone()),
                        R::Int(n) => R::Str(n.to_string()),
                        other => ruby_as_json(other),
                    };
                    (key, ruby_as_json(val))
                })
                .collect(),
        ),
        other => other.clone(),
    }
}

async fn find_lti_tool(
    pool: &canvas_db::PgPool,
    course_id: i64,
    account_id: i64,
    assignment_id: i64,
) -> Result<Option<i64>, JobError> {
    let Some(tag) = turnitin_rows::assignment_external_tool_tag(pool, assignment_id).await? else {
        return Ok(None);
    };
    if !matches!(tag.content_type.as_deref(), None | Some("ContextExternalTool")) {
        return Ok(None);
    }
    let contexts = tool_finder::course_contexts(pool, course_id, account_id)
        .await
        .map_err(|e| JobError::new(format!("{e:?}")))?;
    let ranked = tool_finder::potential_matching_tools(pool, &contexts, false, tag.content_id, None)
        .await
        .map_err(|e| JobError::new(format!("{e:?}")))?;
    if let Some(cid) = tag.content_id {
        if let Some(r) = ranked.iter().find(|r| r.tool.id == cid) {
            if r.tool.workflow_state != "deleted" && r.tool.lti_version == "1.3" {
                return Ok(Some(r.tool.id));
            }
        }
    }
    let active: Vec<tool_finder::Ranked> = ranked
        .into_iter()
        .filter(|r| r.tool.workflow_state != "deleted")
        .collect();
    if let Some(url) = tag.url.as_deref().filter(|u| !u.is_empty()) {
        match tool_finder::find_matching_tool(url, &active) {
            tool_finder::Match::Tool(t) => return Ok(Some(t.id)),
            tool_finder::Match::Ambiguous => return Ok(active.first().map(|r| r.tool.id)),
            tool_finder::Match::None => {}
        }
    }
    Ok(None)
}

async fn retrieve_lti_tii_score(
    env: &Env<'_>,
    call: &Call,
    client: &Client,
    sub_id: i64,
    td_raw: Option<&str>,
) -> Result<(), JobError> {
    let Some(tool_id) =
        find_lti_tool(env.pool, client.course, client.account, client.assignment).await?
    else {
        return Ok(());
    };
    let entries: Vec<(R, R)> = match td_raw.filter(|d| !d.trim().is_empty()) {
        None => return Ok(()),
        Some(raw) => match R::from(yaml::decode(raw).map_err(|e| JobError::new(e.ruby_message()))?) {
            R::Hash(h) | R::HashWithIndifferentAccess(h) => h,
            _ => return Ok(()),
        },
    };
    let mut conn = env.pool.acquire().await?;
    let now = env.now();
    let outcome_sym = R::Symbol("outcome_response".into());
    for (k, v) in &entries {
        let (R::Hash(h) | R::HashWithIndifferentAccess(h)) = v else {
            continue;
        };
        let Some((_, outcome)) = h.iter().find(|(hk, _)| hk == &outcome_sym) else {
            continue;
        };
        let asset_key = match k {
            R::Str(s) | R::Symbol(s) => s.clone(),
            _ => continue,
        };
        let s = |name: &str| R::Str(name.to_string());
        let ivars = vec![
            (
                s("tool"),
                R::ActiveRecord {
                    class: "ContextExternalTool".into(),
                    id: tool_id,
                },
            ),
            (
                s("assignment"),
                R::ActiveRecord {
                    class: "Assignment".into(),
                    id: client.assignment,
                },
            ),
            (
                s("user"),
                R::ActiveRecord {
                    class: "User".into(),
                    id: client.user,
                },
            ),
            (s("outcomes_response_json"), ruby_as_json(outcome)),
            (s("_turnitin_client"), R::Nil),
        ];
        let sender = if env.local {
            Sender::SelfObject
        } else {
            Sender::Bypass
        };
        let job = RubyJob::PerformableMethod(
            PerformableMethod::on_object(
                "Turnitin::OutcomeResponseProcessor",
                ivars,
                "update_originality_data",
            )
            .arg(R::ActiveRecord {
                class: "Submission".into(),
                id: sub_id,
            })
            .arg(R::Str(asset_key))
            .sender(sender),
        );
        let opts = RubyOptions {
            run_at: Some(now),
            strand: Strand::None,
            max_attempts: 14,
            shard_id: call.shard_id,
            ..RubyOptions::default()
        };
        ruby::enqueue(&mut conn, &job, &opts, now)
            .await
            .map_err(|e| JobError::new(format!("{e:?}")))?;
    }
    Ok(())
}

pub(in crate::job_handlers) async fn perform(env: &Env<'_>, call: &Call) -> Result<(), JobError> {
    let client = Client::load(env, &call.receiver).await?;
    let response = field(&call.receiver, "outcomes_response_json").ok_or_else(invalid)?;
    let Some(R::Str(url)) = field(response, "outcomes_tool_placement_url") else {
        return Err(invalid());
    };
    let attempt: i32 = sqlx::query_scalar("SELECT attempts+1 FROM delayed_jobs WHERE id=$1")
        .bind(call.job_id)
        .fetch_one(env.pool)
        .await?;
    let res = client.post(env, url).await?;
    if !(200..300).contains(&res.status) {
        return Err(invalid_response(&res));
    }
    let data: Value = serde_json::from_slice(&res.body).map_err(|_| invalid())?;
    if call.method == "update_originality_data" {
        let [R::ActiveRecord { class, id }, R::Str(asset)] = call.args.as_slice() else {
            return Err(invalid());
        };
        if class != "Submission" {
            return Err(invalid());
        }
        let report = &data["outcome_originalityreport"];
        let score = &report["numeric"]["score"];
        let fields = if !score.is_null() && score.as_str() != Some("") {
            scored(report)?
        } else if attempt < 14 {
            return Err(JobError::new("Turnitin::Errors::SubmissionNotScoredError"));
        } else {
            result_error("Turnitin has not returned a score after 14 attempts to retrieve one.")
        };
        return client.update(env, *id, asset, fields, false).await;
    }
    let date = parse_uploaded_at(data["meta"]["date_uploaded"].as_str());
    if call.method == "process" {
        let lookup_ts = date.unwrap_or_else(|| env.now());
        let existing: Option<(i64, Option<String>)> = sqlx::query_as(
            "SELECT id, turnitin_data FROM submissions WHERE assignment_id=$1 AND user_id=$2 AND submitted_at=$3 LIMIT 1",
        )
        .bind(client.assignment)
        .bind(client.user)
        .bind(lookup_ts)
        .fetch_optional(env.pool)
        .await?;
        if let Some((sub_id, td_raw)) = existing {
            return retrieve_lti_tii_score(env, call, &client, sub_id, td_raw.as_deref()).await;
        }
    }
    let download = client
        .post(
            env,
            data["outcome_originalfile"]["launch_url"]
                .as_str()
                .ok_or_else(invalid)?,
        )
        .await?;
    let name = download
        .header("content-disposition")
        .and_then(|s| s.split_once("filename="))
        .map(|(_, s)| s.trim_matches('"').replace('/', "-"));
    let missing = name.is_none();
    let id = if let Some(name) = name {
        client
            .attach(
                env,
                &name,
                &name,
                download
                    .header("content-type")
                    .unwrap_or("application/octet-stream"),
                &download.body,
            )
            .await?
    } else if attempt < 14 {
        return enqueue(env, call, Some(attempt), None).await;
    } else {
        let message = format!(
            "An error occurred while attempting to contact Turnitin. Status code: {}",
            download.status
        );
        client
            .attach(
                env,
                "failed_turnitin.txt",
                "Failed turnitin submission",
                "text/plain",
                message.as_bytes(),
            )
            .await?
    };
    if missing && date.is_none() {
        return Err(JobError::new(
            "Turnitin::Errors::OriginalSubmissionUnavailableError",
        ));
    }
    let asset = format!("attachment_{id}");
    let options = R::Hash(vec![
        (
            R::Symbol("submission_type".into()),
            R::Str("online_upload".into()),
        ),
        (
            R::Symbol("submitted_at".into()),
            date.map(|dt| R::Time(ruby::naive_utc_to_yaml_time(dt)))
                .unwrap_or(R::Nil),
        ),
    ]);
    let sub = lti_download::submit(env, call, &client.assignment, &client.user, &id, &options)
        .await?
        .ok_or_else(invalid)?;
    sqlx::query("UPDATE assignments SET updated_at=$2 WHERE id=$1")
        .bind(client.assignment)
        .bind(env.now())
        .execute(env.pool)
        .await?;
    if missing {
        client
            .update(
                env,
                sub,
                &asset,
                result_error(
                    "Turnitin has not returned a submission after 14 attempts to retrieve one.",
                ),
                true,
            )
            .await?;
        return Err(JobError::new(
            "Turnitin::Errors::OriginalSubmissionUnavailableError",
        ));
    }
    let original = yaml::decode(&yaml::encode_ruby(response)).map_err(|_| invalid())?;
    client
        .update(
            env,
            sub,
            &asset,
            vec![
                (Y::Symbol("status".into()), Y::Str("pending".into())),
                (Y::Symbol("outcome_response".into()), original),
            ],
            true,
        )
        .await?;
    enqueue(env, call, None, Some((sub, asset))).await
}
