//! `Submission#resubmit_to_turnitin` for text-entry and file-upload submissions,
//! Turnitin and VeriCite plagiarism services, and LTI outcome responses:
//! `reset_turnitin_assets`, the `save` with the callbacks a `turnitin_data`
//! change runs, then `retrieve_lti_tii_score` or `submit_to_plagiarism_later`.

use canvas_core::yaml::{self, RubyValue as R};
use canvas_db::turnitin_rows as tdb;
use canvas_jobs::queue::{Strand, priority};
use canvas_jobs::ruby::{PerformableMethod, RubyJob, RubyOptions, Sender, enqueue, shard_id_from_default};

use crate::api::{Call, Fallback};
use crate::routes::lti::tool_finder::{self, Match};

/// `Attachment::TURNITINABLE_MIME_TYPES`.
const TURNITINABLE_MIME_TYPES: &[&str] = &[
    "application/msword",
    "application/vnd.openxmlformats-officedocument.wordprocessingml.document",
    "application/pdf",
    "application/vnd.oasis.opendocument.text",
    "text/plain",
    "text/html",
    "application/rtf",
    "text/rtf",
    "text/richtext",
    "application/vnd.wordperfect",
    "application/vnd.ms-powerpoint",
    "application/vnd.openxmlformats-officedocument.presentationml.presentation",
];

#[derive(Clone, Copy, PartialEq, Eq)]
enum Service {
    VeriCite,
    Turnitin,
}

fn sym(s: &str) -> R {
    R::Symbol(s.to_string())
}

fn hash_get<'a>(h: &'a [(R, R)], key: &R) -> Option<&'a R> {
    h.iter().find(|(k, _)| k == key).map(|(_, v)| v)
}

/// Ruby `Hash#as_json`: symbols become strings recursively.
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

/// `account.turnitin_settings` up the chain: set where an account has an id and a
/// secret and `enable_turnitin`; an account with both but not enabled stops the walk.
pub(super) async fn turnitin_settings(pool: &canvas_db::PgPool, mut account_id: i64) -> Result<bool, Fallback> {
    let mut visited = std::collections::HashSet::new();
    while visited.insert(account_id) {
        let Some(a) = tdb::account(pool, account_id).await? else { return Ok(false) };
        if a.turnitin_account_id.as_deref().is_some_and(|i| !i.trim().is_empty()) && a.has_secret {
            let settings = canvas_policy::facts::Settings::parse(a.settings.as_deref());
            return Ok(settings.get("enable_turnitin").is_some_and(|v| v.as_bool() != Some(false) && !v.is_null()));
        }
        match a.parent_account_id {
            Some(p) => account_id = p,
            None => return Ok(false),
        }
    }
    Ok(false)
}

/// `Lti::ToolFinder.from_assignment(assignment)`.
async fn find_lti_tool(pool: &canvas_db::PgPool, course_id: i64, account_id: i64, assignment_id: i64) -> Result<Option<i64>, Fallback> {
    let Some(tag) = tdb::assignment_external_tool_tag(pool, assignment_id).await? else {
        return Ok(None);
    };
    if !matches!(tag.content_type.as_deref(), None | Some("ContextExternalTool")) {
        return Ok(None);
    }
    let contexts = tool_finder::course_contexts(pool, course_id, account_id).await?;
    let ranked = tool_finder::potential_matching_tools(pool, &contexts, false, tag.content_id, None).await?;
    // Prefer direct `tag.content` when it's an active LTI 1.3 tool available in context
    if let Some(cid) = tag.content_id {
        if let Some(r) = ranked.iter().find(|r| r.tool.id == cid) {
            if r.tool.workflow_state != "deleted" && r.tool.lti_version == "1.3" {
                return Ok(Some(r.tool.id));
            }
        }
    }
    let active: Vec<tool_finder::Ranked> = ranked.into_iter().filter(|r| r.tool.workflow_state != "deleted").collect();
    if let Some(url) = tag.url.as_deref().filter(|u| !u.is_empty()) {
        match tool_finder::find_matching_tool(url, &active) {
            Match::Tool(t) => return Ok(Some(t.id)),
            // Tie on all sort keys: Rails has no secondary tiebreak, so pick the first ranked tool
            Match::Ambiguous => return Ok(active.first().map(|r| r.tool.id)),
            Match::None => {}
        }
    }
    // `from_url` returns nil if no URL match
    Ok(None)
}

/// After the action's checks: Rails' writes and jobs.
pub(super) async fn resubmit(
    call: &Call,
    course_id: i64,
    account_id: i64,
    assignment_id: i64,
    turnitin_enabled: bool,
    submission_id: i64,
) -> Result<(), Fallback> {
    let pool = call.ctx.app.db.default_pool();
    let sub = tdb::submission(pool, submission_id).await?.ok_or(Fallback::NOT_FOUND)?;
    let submission_type = sub.submission_type.as_deref().unwrap_or("");
    let vericite_plugin = tdb::vericite_enabled(pool).await?;
    let service = if vericite_plugin {
        Some(Service::VeriCite)
    } else if turnitin_settings(pool, account_id).await? {
        Some(Service::Turnitin)
    } else {
        None
    };
    let vericite_enabled = if service == Some(Service::VeriCite) {
        tdb::assignment_vericite_enabled(pool, assignment_id).await?
    } else {
        false
    };
    let mut data: Vec<(R, R)> = match sub.turnitin_data.as_deref().filter(|d| !d.trim().is_empty()) {
        None => vec![],
        Some(raw) => match R::from(crate::api::raised::yaml(raw)?) {
            R::Hash(h) | R::HashWithIndifferentAccess(h) => h,
            R::Nil => vec![],
            _ => {
                return Err(Fallback::raised(
                    "ActiveRecord::SerializationTypeMismatch",
                    "Attribute was supposed to be a Hash".into(),
                ));
            }
        },
    };
    // Resolve LTI tool before any write if `turnitinable_by_lti?`
    let has_lti_outcome = data.iter().any(|(_, v)| matches!(v, R::Hash(h) if hash_get(h, &sym("outcome_response")).is_some()));
    let lti_tool_id = if has_lti_outcome {
        find_lti_tool(pool, course_id, account_id, assignment_id).await?
    } else {
        None
    };

    // `turnitin_assets`: `online_text_entry` -> [self], `online_upload` -> turnitinable attachments
    let asset_keys: Vec<String> = match submission_type {
        "online_text_entry" => vec![format!("submission_{}", sub.id)],
        "online_upload" => {
            let mut ids: Vec<i64> = sub
                .attachment_ids
                .as_deref()
                .unwrap_or("")
                .split(',')
                .filter_map(|s| s.trim().parse::<i64>().ok())
                .collect();
            if let Some(aid) = sub.attachment_id {
                if !ids.contains(&aid) {
                    ids.push(aid);
                }
            }
            let atts = tdb::submission_attachments(pool, sub.id, &ids).await?;
            atts.into_iter()
                .filter(|(_, ct)| ct.as_deref().is_some_and(|c| TURNITINABLE_MIME_TYPES.contains(&c)))
                .map(|(id, _)| format!("attachment_{id}"))
                .collect()
        }
        _ => vec![],
    };

    // `reset_turnitin_assets`
    data.retain(|(k, _)| !matches!(k, R::Symbol(s) if matches!(s.as_str(), "status" | "assignment_error" | "student_error")));
    let mut forced = false;
    for asset_str in &asset_keys {
        let key = R::Str(asset_str.clone());
        let mut asset: Vec<(R, R)> = match hash_get(&data, &key) {
            Some(R::Hash(h)) | Some(R::HashWithIndifferentAccess(h)) => h.clone(),
            None | Some(R::Nil) => vec![],
            Some(_) => return Err(Fallback::raised("TypeError", "no implicit conversion of Symbol into Integer".into())),
        };
        match asset.iter_mut().find(|(k, _)| *k == sym("status")) {
            Some(e) => e.1 = R::Str("pending".into()),
            None => asset.push((sym("status"), R::Str("pending".into()))),
        }
        asset.retain(|(k, _)| !matches!(k, R::Symbol(s) if matches!(s.as_str(), "error_code" | "error_message" | "public_error_message")));
        match data.iter_mut().find(|(k, _)| *k == key) {
            Some(e) => e.1 = R::Hash(asset),
            None => data.push((key, R::Hash(asset))),
        }
        forced = true;
    }

    // `prep_for_submitting_to_plagiarism` (before_save)
    let attempt = sub.attempt.unwrap_or(0) as i64;
    let can_submit = match service {
        Some(Service::VeriCite) => vericite_enabled && matches!(submission_type, "online_upload" | "online_text_entry"),
        Some(Service::Turnitin) => turnitin_enabled && matches!(submission_type, "online_upload" | "online_text_entry"),
        None => false,
    };
    let (last_is_less, last_equals_attempt) = match hash_get(&data, &sym("last_processed_attempt")) {
        None | Some(R::Nil) => (true, false),
        Some(R::Int(n)) => (*n < attempt, *n == attempt),
        Some(R::Float(f)) => (*f < attempt as f64, *f == attempt as f64),
        Some(_) => return Err(Fallback::raised("ArgumentError", "comparison with Integer failed".into())),
    };
    let save_job = service.is_some() && can_submit && last_is_less && sub.group_id.is_none();
    if save_job && !last_equals_attempt {
        match data.iter_mut().find(|(k, _)| *k == sym("last_processed_attempt")) {
            Some(e) => e.1 = R::Int(attempt),
            None => data.push((sym("last_processed_attempt"), R::Int(attempt))),
        }
    }
    let encoded = yaml::encode_ruby(&R::Hash(data.clone()));
    let changed = forced || sub.turnitin_data.as_deref().map(str::trim_end) != Some(encoded.trim_end());

    let now = call.ctx.clock.now_naive();
    let has_sub_or_exc = sub.submission_type.is_some() || sub.excused.unwrap_or(false);
    tdb::save(pool, sub.id, changed.then_some(encoded.as_str()), sub.user_id, assignment_id, has_sub_or_exc, now).await?;
    // `update_assignment` and `touch_graders`
    super::updates::enqueue_submission_save_jobs(pool, course_id, &[sub.id], now).await?;

    let default_shard = canvas_db::default_shard_id(pool).await?;
    let shard_id = shard_id_from_default(default_shard);

    // `after_save :submit_to_plagiarism_later` (when `prep` set `@submit_to_vericite` / `@submit_to_turnitin`)
    if let Some(svc) = service {
        if save_job {
            enqueue_plagiarism_job(pool, svc, sub.id, shard_id, now).await?;
        }
    }

    // Post-save: `@submit_to_turnitin = true; turnitinable_by_lti? ? retrieve_lti_tii_score : submit_to_plagiarism_later`
    if has_lti_outcome {
        if let Some(tool_id) = lti_tool_id {
            let mut conn = pool.acquire().await?;
            for (k, v) in &data {
                let R::Hash(h) = v else { continue };
                let Some(outcome) = hash_get(h, &sym("outcome_response")) else { continue };
                let asset_key = match k {
                    R::Str(s) | R::Symbol(s) => s.clone(),
                    _ => continue,
                };
                let s = |name: &str| R::Str(name.to_string());
                let ivars = vec![
                    (s("tool"), R::ActiveRecord { class: "ContextExternalTool".into(), id: tool_id }),
                    (s("assignment"), R::ActiveRecord { class: "Assignment".into(), id: assignment_id }),
                    (s("user"), R::ActiveRecord { class: "User".into(), id: sub.user_id }),
                    (s("outcomes_response_json"), ruby_as_json(outcome)),
                    (s("_turnitin_client"), R::Nil),
                ];
                let job = RubyJob::PerformableMethod(
                    PerformableMethod::on_object("Turnitin::OutcomeResponseProcessor", ivars, "update_originality_data")
                        .arg(R::ActiveRecord { class: "Submission".into(), id: sub.id })
                        .arg(R::Str(asset_key))
                        .sender(Sender::SelfObject),
                );
                let opts = RubyOptions {
                    run_at: Some(now),
                    strand: Strand::None,
                    max_attempts: 14,
                    shard_id,
                    ..RubyOptions::default()
                };
                enqueue(&mut conn, &job, &opts, now).await.map_err(Fallback::after_write)?;
            }
        }
    } else if let Some(svc) = service {
        let post_submit = match svc {
            Service::Turnitin => can_submit,
            // Line 1142 sets `@submit_to_turnitin = true`, so VeriCite only submits again if `prep` set `@submit_to_vericite`
            Service::VeriCite => can_submit && save_job,
        };
        if post_submit {
            enqueue_plagiarism_job(pool, svc, sub.id, shard_id, now).await?;
        }
    }
    Ok(())
}

async fn enqueue_plagiarism_job(
    pool: &canvas_db::PgPool,
    service: Service,
    submission_id: i64,
    shard_id: Option<i64>,
    now: chrono::NaiveDateTime,
) -> Result<(), Fallback> {
    let (setting_name, method_name, strand_name) = match service {
        Service::Turnitin => ("turnitin_submission_delay_seconds", "submit_to_turnitin", "turnitin"),
        Service::VeriCite => ("vericite_submission_delay_seconds", "submit_to_vericite", "vericite"),
    };
    let delay: i64 = canvas_db::settings::get(pool, setting_name)
        .await?
        .and_then(|v| v.trim().parse().ok())
        .unwrap_or(60);
    let mut conn = pool.acquire().await?;
    let job = RubyJob::PerformableMethod(
        PerformableMethod::on_record("Submission", submission_id, method_name).sender(Sender::SelfObject),
    );
    let opts = RubyOptions {
        run_at: Some(now + chrono::TimeDelta::seconds(delay)),
        strand: Strand::N(strand_name.into(), None),
        priority: priority::LOW,
        max_attempts: 2,
        shard_id,
        ..RubyOptions::default()
    };
    enqueue(&mut conn, &job, &opts, now).await.map_err(Fallback::after_write)?;
    Ok(())
}

/// `Submission#resubmit_to_vericite`: reset VeriCite assets, set `:provider => :vericite`
/// when non-empty, save, and enqueue `submit_to_vericite` when `vericiteable?`.
pub(super) async fn resubmit_vericite(
    call: &Call,
    course_id: i64,
    assignment_id: i64,
    submission_id: i64,
) -> Result<(), Fallback> {
    let pool = call.ctx.app.db.default_pool();
    let sub = tdb::submission(pool, submission_id)
        .await?
        .ok_or(Fallback::NOT_FOUND)?;
    let submission_type = sub.submission_type.as_deref().unwrap_or("");
    let vericite_enabled = tdb::assignment_vericite_enabled(pool, assignment_id).await?;
    let mut data: Vec<(R, R)> = match sub.turnitin_data.as_deref().filter(|d| !d.trim().is_empty()) {
        None => vec![],
        Some(raw) => match R::from(crate::api::raised::yaml(raw)?) {
            R::Hash(h) | R::HashWithIndifferentAccess(h) => h,
            R::Nil => vec![],
            _ => {
                return Err(Fallback::raised(
                    "ActiveRecord::SerializationTypeMismatch",
                    "Attribute was supposed to be a Hash".into(),
                ));
            }
        },
    };

    let asset_keys: Vec<String> = match submission_type {
        "online_text_entry" => vec![format!("submission_{}", sub.id)],
        "online_upload" => {
            let mut ids: Vec<i64> = sub
                .attachment_ids
                .as_deref()
                .unwrap_or("")
                .split(',')
                .filter_map(|s| s.trim().parse::<i64>().ok())
                .collect();
            if let Some(aid) = sub.attachment_id {
                if !ids.contains(&aid) {
                    ids.push(aid);
                }
            }
            let atts = tdb::submission_attachments(pool, sub.id, &ids).await?;
            atts.into_iter()
                .filter(|(_, ct)| ct.as_deref().is_some_and(|c| TURNITINABLE_MIME_TYPES.contains(&c)))
                .map(|(id, _)| format!("attachment_{id}"))
                .collect()
        }
        _ => vec![],
    };

    // `reset_vericite_assets`
    data.retain(|(k, _)| !matches!(k, R::Symbol(s) if matches!(s.as_str(), "status" | "assignment_error" | "student_error")));
    let mut forced = false;
    for asset_str in &asset_keys {
        let key = R::Str(asset_str.clone());
        let mut asset: Vec<(R, R)> = match hash_get(&data, &key) {
            Some(R::Hash(h)) | Some(R::HashWithIndifferentAccess(h)) => h.clone(),
            None | Some(R::Nil) => vec![],
            Some(_) => return Err(Fallback::raised("TypeError", "no implicit conversion of Symbol into Integer".into())),
        };
        match asset.iter_mut().find(|(k, _)| *k == sym("status")) {
            Some(e) => e.1 = R::Str("pending".into()),
            None => asset.push((sym("status"), R::Str("pending".into()))),
        }
        asset.retain(|(k, _)| !matches!(k, R::Symbol(s) if matches!(s.as_str(), "error_code" | "error_message" | "public_error_message")));
        match data.iter_mut().find(|(k, _)| *k == key) {
            Some(e) => e.1 = R::Hash(asset),
            None => data.push((key, R::Hash(asset))),
        }
        forced = true;
    }
    if !data.is_empty() {
        match data.iter_mut().find(|(k, _)| *k == sym("provider")) {
            Some(e) => e.1 = sym("vericite"),
            None => data.push((sym("provider"), sym("vericite"))),
        }
    }

    let encoded = yaml::encode_ruby(&R::Hash(data));
    let changed = forced || sub.turnitin_data.as_deref().map(str::trim_end) != Some(encoded.trim_end());
    let now = call.ctx.clock.now_naive();
    let has_sub_or_exc = sub.submission_type.is_some() || sub.excused.unwrap_or(false);
    tdb::save(pool, sub.id, changed.then_some(encoded.as_str()), sub.user_id, assignment_id, has_sub_or_exc, now).await?;
    super::updates::enqueue_submission_save_jobs(pool, course_id, &[sub.id], now).await?;

    let can_submit = vericite_enabled && matches!(submission_type, "online_upload" | "online_text_entry");
    if can_submit {
        let default_shard = canvas_db::default_shard_id(pool).await?;
        let shard_id = shard_id_from_default(default_shard);
        enqueue_plagiarism_job(pool, Service::VeriCite, sub.id, shard_id, now).await?;
    }
    Ok(())
}
