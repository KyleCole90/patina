//! Submission plagiarism polling and delivery. The repair route uses the
//! same Turnitin client but explicitly refreshes already scored assets.
use super::super::show_vericite::{get_sym, stale, truthy};
use super::{Call, Client, Fix, ID_LEAD, Y, db, put, remove, repair};
use crate::api::Fallback;
use canvas_jobs::{
    queue::{Strand, priority},
    ruby::{self, PerformableMethod, RubyJob, RubyOptions, RubyValue as R, Sender},
    worker::JobError,
};
fn error(e: Fallback) -> JobError {
    JobError::new(e.0)
}

async fn vericite_credentials(call: &Call) -> Result<(), JobError> {
    let pool = call.ctx.app.db.default_pool();
    let raw = canvas_db::settings::plugin_setting(pool, "vericite")
        .await?
        .and_then(|(raw, disabled)| if disabled == Some(true) { None } else { raw });
    let settings = canvas_policy::facts::Settings::parse(raw.as_deref());
    if !settings.truthy("account_id") {
        return Err(JobError::new("Account ID required"));
    }
    if !settings.truthy("shared_secret") {
        return Err(JobError::new("Shared secret required"));
    }
    Ok(())
}

pub async fn check(
    call: &Call,
    aid: i64,
    veri: bool,
    attempt: i64,
    data: &mut Y,
) -> Result<(bool, bool), JobError> {
    let now = call.ctx.clock.now().timestamp();
    let mut changed = !veri;
    let mut retry = false;
    let mut client: Option<Client> = None;
    let (Y::Hash(entries) | Y::HashWithIndifferentAccess(entries)) = data else {
        return Err(JobError::new("Expected plagiarism report"));
    };
    for (_, asset) in entries.iter_mut() {
        let Some(oid) = get_sym(asset, "object_id").filter(|v| truthy(Some(v))) else {
            continue;
        };
        let recheck = veri && stale(asset, now);
        if !recheck
            && truthy(get_sym(asset, "similarity_score"))
            && get_sym(asset, "similarity_score").and_then(Y::as_str) != Some("")
        {
            if get_sym(asset, "status").and_then(Y::as_str) != Some("scored") {
                put(asset, "status", Y::Str("scored".into()));
                changed = true;
            }
        } else if attempt >= if veri { 16 } else { 11 } {
            if !recheck {
                let provider = if veri { "VeriCite" } else { "Turnitin" };
                let message = format!(
                    "{provider} has not returned a score after 5 attempts to retrieve one."
                );
                changed |= get_sym(asset, "status").and_then(Y::as_str) != Some("error")
                    || get_sym(asset, "public_error_message").and_then(Y::as_str) != Some(&message);
                put(asset, "status", Y::Str("error".into()));
                put(asset, "public_error_message", Y::Str(message));
            }
        } else if veri {
            // vericite_api 1.5.3 fails while URI-encoding the request. The
            // client catches this before a response can contain a score.
            vericite_credentials(call).await?;
            put(asset, "similarity_score_check_time", Y::Int(now));
            retry = true;
        } else {
            let oid = oid
                .as_str()
                .map(str::to_owned)
                .or_else(|| oid.as_i64().map(|i| i.to_string()))
                .unwrap_or_default();
            if client.is_none() {
                client = Client::load(call, aid).await.map_err(error)?;
            }
            let c = client.as_mut().ok_or_else(|| {
                JobError::new("wrong number of arguments (given 0, expected 2..3)")
            })?;
            retry |= !c.report(call, oid, asset).await.map_err(error)?;
        }
    }
    if veri && !entries.is_empty() && get_sym(data, "provider").is_none() {
        put(data, "provider", Y::Symbol("vericite".into()));
        changed = true;
    }
    Ok((changed, retry))
}

pub async fn enqueue(
    call: &Call,
    id: i64,
    provider: &str,
    next: Option<i64>,
) -> Result<(), JobError> {
    let pool = call.ctx.app.db.default_pool();
    let now = call.ctx.clock.now_naive();
    let method = if next.is_some() {
        format!("submit_to_{provider}")
    } else {
        format!("check_{provider}_status")
    };
    let mut job = PerformableMethod::on_record("Submission", id, method).sender(Sender::SelfObject);
    if let Some(attempt) = next {
        job = job.arg(R::Int(attempt))
    }
    let opts = RubyOptions {
        run_at: Some(now + chrono::TimeDelta::minutes(5)),
        strand: Strand::N(provider.to_string(), None),
        priority: priority::LOW,
        max_attempts: 2,
        shard_id: ruby::shard_id_from_default(canvas_db::default_shard_id(pool).await?),
        ..Default::default()
    };
    let mut conn = pool.acquire().await?;
    ruby::enqueue(&mut conn, &RubyJob::PerformableMethod(job), &opts, now)
        .await
        .map_err(|e| JobError::new(format!("{e:?}")))?;
    Ok(())
}

fn report_for<'a>(data: &'a mut Y, key: String) -> Result<&'a mut Y, JobError> {
    let (Y::Hash(entries) | Y::HashWithIndifferentAccess(entries)) = data else {
        return Err(JobError::new("Expected report hash"));
    };
    let key = Y::Str(key);
    let i = entries
        .iter()
        .position(|(k, _)| *k == key)
        .unwrap_or_else(|| {
            entries.push((key, Y::Hash(Vec::new())));
            entries.len() - 1
        });
    let asset = &mut entries[i].1;
    remove(
        asset,
        &["error_code", "error_message", "public_error_message"],
    );
    put(asset, "status", Y::Str("pending".into()));
    Ok(asset)
}

pub async fn submit(
    call: &Call,
    aid: i64,
    sub: &db::TurnitinSubmission,
    veri: bool,
    attempt: i64,
    data: &mut Y,
) -> Result<(bool, bool), JobError> {
    let pool = call.ctx.app.db.default_pool();
    let mut files = Vec::new();
    let provider = if veri { "vericite" } else { "turnitin" };
    if sub.submission_type.as_deref() == Some("online_text_entry") {
        files.push((format!("submission_{}", sub.id), None));
    } else {
        let mut ids: Vec<i64> = sub
            .attachment_ids
            .as_deref()
            .unwrap_or_default()
            .split(',')
            .filter_map(|s| s.trim().parse().ok())
            .collect();
        ids.extend(sub.attachment_id);
        for (id, mime) in db::submission_attachments(pool, sub.id, &ids).await? {
            if veri
                || super::super::turnitin_resubmit::TURNITINABLE_MIME_TYPES
                    .contains(&mime.as_deref().unwrap_or_default())
            {
                files.push((format!("attachment_{id}"), Some(id)));
            }
        }
    }
    remove(data, &["assignment_error", "student_error", "status"]);
    for (k, _) in &files {
        report_for(data, k.clone())?;
    }
    let mut client = None;
    if veri {
        vericite_credentials(call).await?;
    } else {
        let Some(mut c) = Client::load(call, aid).await.map_err(error)? else {
            return Ok((false, false));
        };
        let settings =
            crate::api::raised::yaml(c.row.turnitin_settings.as_deref().unwrap_or("--- {}"))
                .map_err(error)?;
        if !matches!(settings.get("current"), Some(Y::Bool(true))) {
            repair(
                call,
                aid,
                if matches!(settings.get("created"), Some(Y::Bool(true))) {
                    Fix::Update
                } else {
                    Fix::Create
                },
            )
            .await
            .map_err(error)?;
            c = Client::load(call, aid)
                .await
                .map_err(error)?
                .ok_or_else(|| JobError::not_found("Assignment"))?;
        }
        c.ensure_ids(call, ID_LEAD).await.map_err(error)?;
        let settings =
            crate::api::raised::yaml(c.row.turnitin_settings.as_deref().unwrap_or("--- {}"))
                .map_err(error)?;
        let response = c
            .send_as(call, "3", "2", Vec::new(), Some(sub.user_id), None)
            .await
            .map_err(error)?;
        let enrollment = parse(&response);
        if !matches!(settings.get("created"), Some(Y::Bool(true))) || enrollment.is_err() {
            if attempt < 5 {
                enqueue(call, sub.id, provider, Some(attempt + 1)).await?;
                return Ok((false, false));
            }
            put(data, "status", Y::Str("error".into()));
            if let Some(err) = settings.get("error") {
                put(data, "assignment_error", err.clone());
            }
            if let Err(err) = enrollment {
                put(data, "student_error", err)
            }
            return Ok((true, false));
        }
        client = Some(c);
    }
    let mut update = false;
    let mut success = !files.is_empty();
    for (k, file) in files {
        let asset = report_for(data, k)?;
        if veri && file.is_some() && truthy(get_sym(asset, "similarity_score")) {
            continue;
        }
        update = true;
        let response = if let Some(c) = client.as_ref() {
            let mut params = Vec::new();
            let upload = if let Some(id) = file {
                let att = canvas_db::files_store::attachment_by_id(pool, id)
                    .await?
                    .ok_or_else(|| JobError::not_found("Attachment"))?;
                let (pid, name) = crate::file_store::resolve_storage_location(pool, &att)
                    .await?
                    .ok_or_else(|| JobError::not_found("Attachment"))?;
                if std::path::Path::new(&name)
                    .file_name()
                    .and_then(|s| s.to_str())
                    != Some(name.as_str())
                {
                    return Err(JobError::new("Invalid filename"));
                }
                let bytes = crate::file_store::LocalStore::from_env(call.ctx.app.test_mode)
                    .map_err(error)?
                    .read(pid, &name)
                    .map_err(|e| JobError::new(e.to_string()))?;
                params.push(("ptl", att.display_name.unwrap_or_else(|| name.clone())));
                params.push(("ptype", "2".into()));
                Some((name, bytes))
            } else {
                let s = canvas_db::submissions_grading::load_submission_by_id(pool, sub.id)
                    .await?
                    .ok_or_else(|| JobError::not_found("Submission"))?;
                params.extend([
                    ("ptl", c.row.title.clone()),
                    (
                        "pdata",
                        crate::stringex::strip_html_tags(s.body.as_deref().unwrap_or("")),
                    ),
                    ("ptype", "1".into()),
                ]);
                None
            };
            parse(
                &c.send_as(call, "5", "2", params, Some(sub.user_id), upload)
                    .await
                    .map_err(error)?,
            )
        } else {
            let mut err = Y::Hash(Vec::new());
            let message = "VeriCite error during submit_paper command, error: undefined method 'encode' for module URI";
            put(&mut err, "error_code", Y::Nil);
            for key in ["error_message", "public_error_message"] {
                put(&mut err, key, Y::Str(message.into()));
            }
            Err(err)
        };
        match response {
            Ok(Some(id)) => put(asset, "object_id", Y::Str(id)),
            result => {
                success = false;
                if let Err(Y::Hash(fields)) = result {
                    for (k, v) in fields {
                        if let Y::Symbol(name) = k {
                            put(asset, &name, v)
                        }
                    }
                }
                if attempt >= 5 {
                    put(asset, "status", Y::Str("error".into()))
                }
            }
        }
        if veri && get_sym(asset, "submit_time").is_none() {
            put(
                asset,
                "submit_time",
                Y::Int(call.ctx.clock.now().timestamp()),
            );
        }
    }
    if !veri || update {
        enqueue(call, sub.id, provider, None).await?;
        if veri {
            put(data, "provider", Y::Symbol(provider.into()));
        }
    }
    Ok((update, (!veri || update) && !success && attempt < 5))
}
fn parse(raw: &str) -> Result<Option<String>, Y> {
    let doc = roxmltree::Document::parse(raw).ok();
    let text = |key: &str| {
        doc.as_ref()?
            .root_element()
            .children()
            .find(|n| n.has_tag_name(key))?
            .text()
    };
    let code = text("rcode").and_then(|s| s.parse().ok()).unwrap_or(-1);
    if (1..=99).contains(&code) {
        return Ok(text("objectID").map(str::to_owned));
    }
    let mut err = Y::Hash(Vec::new());
    put(&mut err, "error_code", Y::Int(code));
    put(
        &mut err,
        "error_message",
        text("rmessage").map_or(Y::Nil, |s| Y::Str(s.into())),
    );
    put(
        &mut err,
        "public_error_message",
        Y::Str(public_error(code).into()),
    );
    Err(err)
}

pub fn prepare(data: &mut Y, attempt: i64) -> bool {
    if get_sym(data, "last_processed_attempt")
        .and_then(Y::as_i64)
        .is_some_and(|i| i >= attempt)
    {
        return false;
    }
    put(data, "last_processed_attempt", Y::Int(attempt));
    true
}

fn public_error(code: i64) -> &'static str {
    match code {
        216 => {
            "The student limit for this account has been reached. Please contact your account administrator."
        }
        217 => {
            "The turnitin product for this account has expired. Please contact your sales agent to renew the turnitin product."
        }
        414 => "The originality report for this submission is not available yet.",
        415 => "The originality score for this submission is not available yet.",
        1007 => "The uploaded file is too big.",
        1009 => {
            "Invalid file type. (Valid file types are MS Word, Acrobat PDF, Postscript, Text, HTML, WordPerfect (WPD) and Rich Text Format.)"
        }
        1013 => {
            "The student submission must be more than twenty words of text in order for it to be rated by turnitin."
        }
        1023 => {
            "The PDF file could not be read. Please make sure that the file is not password protected."
        }
        _ => {
            "There was an error submitting to the similarity detection service. Please try resubmitting the file before contacting support."
        }
    }
}
