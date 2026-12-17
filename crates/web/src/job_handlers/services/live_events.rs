//! `Canvas::LiveEvents` bulk jobs and `DataFixup::ResendPlagiarismEvents`.
use super::super::{Call, live};
use canvas_core::yaml::RubyValue as R;
use canvas_db::submissions_grading as grades;
use canvas_jobs::worker::{Env, JobError};
use chrono::NaiveDateTime;
use serde_json::{Map, Value, json};

pub(super) const RESEND: &str = "DataFixup::ResendPlagiarismEvents.trigger_plagiarism_resubmit_by_time";
pub(super) const TAGS: &[&str] = &[
    RESEND,
    "Canvas::LiveEvents.assignments_bulk_updated",
    "Canvas::LiveEvents.submissions_bulk_updated",
    "Canvas::LiveEvents.users_bulk_updated",
    "Canvas::LiveEvents.attachments_bulk_deleted",
];

pub(super) async fn perform(env: &Env<'_>, call: &Call) -> Result<(), JobError> {
    // `find_each` batches with `COPY (SELECT ...)`: no ORDER BY, so rows come in heap order.
    if call.tag == RESEND {
        return resend(env, call).await;
    }
    let ids = ids(call.args.first());
    let Some(kinesis) = live::kinesis(env).await? else { return Ok(()) };
    let ctx = live::job_context(env, call).await?;
    let p = Payloads::new(env).await?;
    let mut events = vec![];
    match call.method.as_str() {
        "assignments_bulk_updated" => {
            let found: Vec<i64> = sqlx::query_scalar(
                "SELECT id FROM assignments WHERE id = ANY($1) AND type = 'Assignment'",
            )
            .bind(&ids)
            .fetch_all(env.pool)
            .await?;
            for id in found {
                events.push(live::stringified(env, &ctx, "assignment_updated", p.assignment(id).await?));
            }
        }
        "submissions_bulk_updated" => {
            let found: Vec<i64> = sqlx::query_scalar("SELECT id FROM submissions WHERE id = ANY($1)")
                .bind(&ids)
                .fetch_all(env.pool)
                .await?;
            for id in found {
                let (body, course_id) = p.submission(id).await?;
                let context = p.amended_context(&ctx, course_id).await?;
                events.push(live::stringified(env, &context, "submission_updated", body));
            }
        }
        "users_bulk_updated" => {
            let found: Vec<i64> = sqlx::query_scalar("SELECT id FROM users WHERE id = ANY($1)")
                .bind(&ids)
                .fetch_all(env.pool)
                .await?;
            for id in found {
                events.push(live::stringified(env, &ctx, "user_updated", p.user(id).await?));
            }
        }
        "attachments_bulk_deleted" => {
            let found: Vec<i64> = sqlx::query_scalar("SELECT id FROM attachments WHERE id = ANY($1)")
                .bind(&ids)
                .fetch_all(env.pool)
                .await?;
            for id in found {
                events.push(live::stringified(env, &ctx, "attachment_deleted", p.attachment(id).await?));
            }
        }
        other => return Err(JobError::new(format!("Unknown LiveEvents job {other}"))),
    }
    kinesis.put(env, events).await
}

/// `Canvas::LiveEvents.submission_event` for a submission the job just saved.
pub(super) async fn submission_event(env: &Env<'_>, call: &Call, event: &str, submission_id: i64) -> Result<(), JobError> {
    let Some(kinesis) = live::kinesis(env).await? else { return Ok(()) };
    let ctx = live::job_context(env, call).await?;
    let p = Payloads::new(env).await?;
    let (body, course_id) = p.submission(submission_id).await?;
    let context = p.amended_context(&ctx, course_id).await?;
    kinesis.put(env, vec![live::stringified(env, &context, event, body)]).await
}

/// Ids from an array of integers or records, or a single one.
fn ids(arg: Option<&R>) -> Vec<i64> {
    fn id(v: &R) -> Option<i64> {
        match v {
            R::Int(i) => Some(*i),
            R::ActiveRecord { id, .. } => Some(*id),
            R::Str(s) => s.parse().ok(),
            _ => None,
        }
    }
    match arg {
        Some(R::Array(items)) => items.iter().filter_map(id).collect(),
        Some(v) => id(v).into_iter().collect(),
        None => vec![],
    }
}

async fn resend(env: &Env<'_>, call: &Call) -> Result<(), JobError> {
    let login = env.login_pool();
    let mut tx = canvas_db::shards::job_transaction(&login).await?;
    sqlx::query(
        "UPDATE delayed_jobs SET run_at=$1, updated_at=$2
         WHERE id=(SELECT id FROM delayed_jobs WHERE strand='plagiarism_event_resend'
                   AND locked_at IS NULL ORDER BY id LIMIT 1)",
    )
    .bind(env.now() + chrono::TimeDelta::minutes(3))
    .bind(env.now())
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    let [start, end] = call.args.as_slice() else {
        return Err(JobError::new("Expected a plagiarism resend interval"));
    };
    let timestamp = super::super::grading::scheduled::timestamp;
    let (Some(start), Some(end)) = (timestamp(start), timestamp(end)) else {
        return Err(JobError::new("Expected a plagiarism resend interval"));
    };
    if start >= end {
        return Err(JobError::new("start_time must be less than end_time"));
    }
    let only_errors = match call.field("kwargs") {
        Some(R::Hash(fields)) => fields
            .iter()
            .any(|(k, v)| matches!(k, R::Symbol(k) | R::Str(k) if k == "only_errors") && !matches!(v, R::Nil | R::Bool(false))),
        _ => false,
    };
    let (join, filter) = if only_errors { ("INNER", "AND ors.workflow_state = 'error'") } else { ("LEFT", "") };
    let report = if only_errors { "TRUE" } else { "ors.id IS NULL OR ors.workflow_state = 'pending'" };
    let ids: Vec<i64> = sqlx::query_scalar(&format!(
        "WITH configured AS (
           SELECT s.id FROM submissions s
           WHERE s.workflow_state <> 'deleted' AND s.submitted_at >= $1 AND s.submitted_at < $2
             AND EXISTS (SELECT 1 FROM assignment_configuration_tool_lookups l WHERE l.assignment_id = s.assignment_id))
         SELECT id FROM submissions WHERE id IN (
           (SELECT s.id FROM submissions s
            JOIN attachment_associations aa ON aa.context_type = 'Submission' AND aa.context_id = s.id
            {join} JOIN originality_reports ors ON s.id = ors.submission_id AND aa.attachment_id = ors.attachment_id {filter}
            WHERE s.id IN (SELECT id FROM configured) AND s.submission_type <> 'online_text_entry' AND ({report}))
           UNION
           (SELECT s.id FROM submissions s
            {join} JOIN originality_reports ors ON s.id = ors.submission_id AND s.submitted_at = ors.submission_time
              AND ors.attachment_id IS NULL {filter}
            WHERE s.id IN (SELECT id FROM configured) AND s.submission_type = 'online_text_entry' AND ({report})))
         ORDER BY submitted_at DESC"
    ))
    .bind(start)
    .bind(end)
    .fetch_all(env.pool)
    .await?;
    let Some(kinesis) = live::kinesis(env).await? else { return Ok(()) };
    let ctx = live::job_context(env, call).await?;
    let p = Payloads::new(env).await?;
    let mut events = vec![];
    for id in ids {
        let (body, course_id) = p.submission(id).await?;
        let mut context = p.amended_context(&ctx, course_id).await?;
        // `ResendPlagiarismEvents.context_for_event`
        let (user_id, name): (i64, Option<String>) =
            sqlx::query_as("SELECT u.id, u.name FROM users u JOIN submissions s ON s.user_id = u.id WHERE s.id = $1")
                .bind(id)
                .fetch_one(env.pool)
                .await?;
        let pseudonym: Option<(Option<String>, i64)> = sqlx::query_as(
            "SELECT unique_id, account_id FROM pseudonyms WHERE user_id = $1 ORDER BY position, id LIMIT 1",
        )
        .bind(user_id)
        .fetch_optional(env.pool)
        .await?;
        let mut uuid = [0u8; 16];
        getrandom::fill(&mut uuid).map_err(|_| JobError::new("Cannot generate a job id"))?;
        uuid[6] = (uuid[6] & 0x0f) | 0x40;
        uuid[8] = (uuid[8] & 0x3f) | 0x80;
        let hex: String = uuid.iter().map(|b| format!("{b:02x}")).collect();
        let uuid = format!("{}-{}-{}-{}-{}", &hex[..8], &hex[8..12], &hex[12..16], &hex[16..20], &hex[20..]);
        context.insert("job_id".into(), format!("manual_plagiarism_resubmit:{uuid}").into());
        let login = match &pseudonym {
            Some((Some(unique_id), _)) => Some(unique_id.clone()),
            _ => name,
        };
        context.insert("user_login".into(), json!(login));
        let account = pseudonym.map_or(user_id, |(_, account)| account);
        context.insert("user_account_id".into(), json!(p.global(account)));
        context.insert("hostname".into(), json!(p.domain));
        context.insert("context_role".into(), "StudentEnrollment".into());
        context.insert("producer".into(), "canvas".into());
        events.push(live::stringified(env, &context, "plagiarism_resubmit", body));
    }
    kinesis.put(env, events).await
}

/// The `Canvas::LiveEvents.get_*_data` payload builders.
struct Payloads<'a> {
    env: &'a Env<'a>,
    base: i64,
    /// `Account#environment_specific_domain`
    domain: Option<String>,
    text_limit: usize,
}

fn time(t: Option<NaiveDateTime>) -> Value {
    json!(t.map(|t| t.format("%Y-%m-%dT%H:%M:%SZ").to_string()))
}

impl<'a> Payloads<'a> {
    async fn new(env: &'a Env<'a>) -> Result<Self, JobError> {
        let base = env.current_shard_id().await? * canvas_core::id::IDS_PER_SHARD;
        let domain = canvas_web_core::routes::context_pages::extra::domain_config(env.local).0.clone();
        let limit: Option<String> = sqlx::query_scalar("SELECT value FROM settings WHERE name = 'live_events_text_max_length'")
            .fetch_optional(env.pool)
            .await?;
        let text_limit = limit.and_then(|v| v.trim().parse().ok()).unwrap_or(8192);
        Ok(Self { env, base, domain, text_limit })
    }

    fn global(&self, id: i64) -> i64 {
        self.base + id
    }

    fn truncate(&self, s: Option<String>) -> Value {
        json!(s.map(|s| truncate(&s, self.text_limit)))
    }

    /// `Canvas::LiveEvents.amended_context(course)`
    async fn amended_context(&self, ctx: &Map<String, Value>, course_id: i64) -> Result<Map<String, Value>, JobError> {
        let (account_id, sis, root_id, uuid, guid): (i64, Option<String>, i64, Option<String>, Option<String>) =
            sqlx::query_as(
                "SELECT c.account_id, c.sis_source_id, a.id, a.uuid, a.lti_guid
                 FROM courses c JOIN accounts a ON a.id = c.root_account_id WHERE c.id = $1",
            )
            .bind(course_id)
            .fetch_one(self.env.pool)
            .await?;
        let mut context = ctx.clone();
        context.insert("context_type".into(), "Course".into());
        context.insert("context_id".into(), json!(self.global(course_id)));
        context.insert("context_account_id".into(), json!(self.global(account_id)));
        context.insert("context_sis_source_id".into(), json!(sis));
        context.insert("root_account_uuid".into(), json!(uuid));
        context.insert("root_account_id".into(), json!(self.global(root_id)));
        context.insert("root_account_lti_guid".into(), json!(guid));
        Ok(context)
    }

    /// `Lti::ToolProxy.proxies_in_order_by_codes(...).first&.guid` for the assignment's lookup.
    async fn associated_integration_id(&self, assignment_id: i64, course_id: i64) -> Result<Option<String>, JobError> {
        let pool = self.env.pool;
        let lookup: Option<(Option<String>, Option<String>, Option<String>)> = sqlx::query_as(
            "SELECT tool_vendor_code, tool_product_code, tool_resource_type_code
             FROM assignment_configuration_tool_lookups WHERE assignment_id = $1 LIMIT 1",
        )
        .bind(assignment_id)
        .fetch_optional(pool)
        .await?;
        let Some((vendor, product, resource)) = lookup else { return Ok(None) };
        let account_id: i64 = sqlx::query_scalar("SELECT account_id FROM courses WHERE id = $1")
            .bind(course_id)
            .fetch_one(pool)
            .await?;
        let chain = canvas_db::gradebook_rows::account_chain_ids(pool, account_id).await?;
        let first: Option<(String, bool)> = sqlx::query_as(
            "SELECT tp.guid, b.enabled FROM lti_tool_proxies tp
             JOIN (SELECT DISTINCT ON (x.ordering, b.tool_proxy_id) b.tool_proxy_id, b.enabled, x.ordering
                   FROM lti_tool_proxy_bindings b
                   JOIN (SELECT 'Course' AS context_type, $1::bigint AS context_id, 0::bigint AS ordering
                         UNION ALL SELECT 'Account', id, ord + 1 FROM unnest($2::bigint[]) WITH ORDINALITY AS c(id, ord)) x
                     ON b.context_type = x.context_type AND b.context_id = x.context_id
                   ORDER BY b.tool_proxy_id, x.ordering) b ON tp.id = b.tool_proxy_id
             JOIN lti_product_families pf ON pf.id = tp.product_family_id
             JOIN lti_resource_handlers rh ON rh.tool_proxy_id = tp.id
             WHERE tp.workflow_state = 'active' AND pf.vendor_code = $3 AND pf.product_code = $4
               AND rh.resource_type_code = $5
             ORDER BY b.ordering, tp.id DESC LIMIT 1",
        )
        .bind(course_id)
        .bind(&chain)
        .bind(vendor)
        .bind(product)
        .bind(resource)
        .fetch_optional(pool)
        .await?;
        // `split { !binding_enabled }.first`
        Ok(first.filter(|(_, enabled)| *enabled).map(|(guid, _)| guid))
    }

    /// `get_assignment_data`
    async fn assignment(&self, id: i64) -> Result<Value, JobError> {
        #[derive(sqlx::FromRow)]
        struct Row {
            anonymous_grading: Option<bool>,
            assignment_group_id: Option<i64>,
            duplicate_of_id: Option<i64>,
            context_id: i64,
            context_type: String,
            migration_id: Option<String>,
            description: Option<String>,
            due_at: Option<NaiveDateTime>,
            lti_context_id: Option<String>,
            lock_at: Option<NaiveDateTime>,
            points_possible: Option<f64>,
            submission_types: Option<String>,
            title: Option<String>,
            unlock_at: Option<NaiveDateTime>,
            updated_at: Option<NaiveDateTime>,
            workflow_state: String,
            anonymous_participants: Option<Value>,
            context_uuid: Option<String>,
            child: bool,
            tool_tag_id: Option<i64>,
            dup_tool_tag_id: Option<i64>,
        }
        let a: Row = sqlx::query_as(
            "SELECT a.anonymous_grading, a.assignment_group_id, a.duplicate_of_id, a.context_id, a.context_type,
                    a.migration_id, a.description, a.due_at, a.lti_context_id, a.lock_at, a.points_possible,
                    a.submission_types, a.title, a.unlock_at, a.updated_at, a.workflow_state,
                    a.settings #> '{new_quizzes,anonymous_participants}' AS anonymous_participants,
                    c.uuid AS context_uuid,
                    EXISTS (SELECT 1 FROM master_courses_child_subscriptions s
                            WHERE s.child_course_id = a.context_id AND s.workflow_state <> 'deleted') AS child,
                    (SELECT t.id FROM content_tags t WHERE t.context_type = 'Assignment' AND t.context_id = a.id
                     ORDER BY t.id LIMIT 1) AS tool_tag_id,
                    (SELECT t.id FROM content_tags t WHERE t.context_type = 'Assignment'
                       AND t.context_id = a.duplicate_of_id ORDER BY t.id LIMIT 1) AS dup_tool_tag_id
             FROM assignments a JOIN courses c ON c.id = a.context_id WHERE a.id = $1",
        )
        .bind(id)
        .fetch_one(self.env.pool)
        .await?;
        let key = super::super::app().encryption_keys.current();
        let link_id = |tag: Option<i64>| {
            tag.map(|t| canvas_web_core::routes::lti::crypto::hmac_sha1_hex(&format!("content_tag_{t}"), key))
        };
        let anonymous_participants = match &a.anonymous_participants {
            Some(Value::Bool(b)) => *b,
            Some(Value::String(s)) => !matches!(s.as_str(), "" | "0" | "f" | "F" | "false" | "FALSE" | "off" | "OFF"),
            Some(Value::Number(n)) => n.as_f64() != Some(0.0),
            _ => false,
        };
        let created_on_blueprint_sync = a.child && a.migration_id.is_some_and(|m| m.starts_with("mastercourse_"));
        let mut event = json!({
            "anonymous_grading": a.anonymous_grading,
            "assignment_group_id": a.assignment_group_id.map(|g| self.global(g)),
            "assignment_id": self.global(id),
            "assignment_id_duplicated_from": a.duplicate_of_id.map(|d| self.global(d).to_string()),
            "context_id": self.global(a.context_id),
            "context_type": a.context_type,
            "context_uuid": a.context_uuid,
            "created_on_blueprint_sync": created_on_blueprint_sync,
            "description": self.truncate(a.description.clone()),
            "due_at": time(a.due_at),
            "lti_assignment_description": self.truncate(a.description),
            "lti_assignment_id": a.lti_context_id,
            "lti_resource_link_id": link_id(a.tool_tag_id),
            "lti_resource_link_id_duplicated_from": link_id(a.dup_tool_tag_id),
            "lock_at": time(a.lock_at),
            "points_possible": a.points_possible,
            "submission_types": a.submission_types,
            "title": self.truncate(a.title),
            "unlock_at": time(a.unlock_at),
            "updated_at": time(a.updated_at),
            "workflow_state": a.workflow_state,
            "anonymous_participants": anonymous_participants,
        });
        if let Some(domain) = &self.domain {
            event["domain"] = json!(domain);
            if a.duplicate_of_id.is_some() {
                event["domain_duplicated_from"] = json!(domain);
            }
        }
        if let Some(guid) = self.associated_integration_id(id, a.context_id).await? {
            event["associated_integration_id"] = json!(guid);
        }
        Ok(event)
    }

    /// `get_submission_data`, and the course for its context.
    async fn submission(&self, id: i64) -> Result<(Value, i64), JobError> {
        let pool = self.env.pool;
        let s = grades::load_submission_by_id(pool, id)
            .await?
            .ok_or_else(|| JobError::not_found("Submission"))?;
        let asg = grades::load_grading_assignment(pool, s.assignment_id)
            .await?
            .ok_or_else(|| JobError::not_found("Assignment"))?;
        let lti_assignment_id: Option<String> = sqlx::query_scalar("SELECT lti_context_id FROM assignments WHERE id = $1")
            .bind(s.assignment_id)
            .fetch_one(pool)
            .await?;
        let now = self.env.now();
        let wide = |t: Option<canvas_db::civil_date::WideTime>| time(t.and_then(|t| t.naive()));
        let mut event = json!({
            "submission_id": self.global(id),
            "assignment_id": self.global(s.assignment_id),
            "user_id": self.global(s.user_id),
            "submitted_at": wide(s.submitted_at),
            "lti_user_id": s.lti_user_id,
            "graded_at": wide(s.graded_at),
            "updated_at": time(s.updated_at),
            "score": s.score,
            "grade": s.grade,
            "submission_type": s.submission_type,
            "body": self.truncate(s.body.clone()),
            "url": s.url,
            "attempt": s.attempt,
            "late": s.late(now, None),
            "missing": s.missing(&asg, now, None),
            "lti_assignment_id": lti_assignment_id,
            "group_id": s.group_id,
            "posted_at": wide(s.posted_at),
            "workflow_state": s.workflow_state,
        });
        if let Some(guid) = self.associated_integration_id(s.assignment_id, asg.context_id).await? {
            event["associated_integration_id"] = json!(guid);
        }
        Ok((event, s.course_id))
    }

    /// `get_user_data` with `SisPseudonym.for(user, nil, type: :implicit, require_sis: false)`.
    async fn user(&self, id: i64) -> Result<Value, JobError> {
        type Row = (Option<String>, Option<String>, Option<String>, String, Option<NaiveDateTime>, Option<NaiveDateTime>);
        let (uuid, name, short_name, workflow_state, created_at, updated_at): Row = sqlx::query_as(
            "SELECT uuid, name, COALESCE(short_name, name), workflow_state, created_at, updated_at FROM users WHERE id = $1",
        )
        .bind(id)
        .fetch_one(self.env.pool)
        .await?;
        let pseudonym: Option<(String, Option<String>)> = sqlx::query_as(
            r#"SELECT unique_id, sis_user_id FROM pseudonyms
               WHERE user_id = $1 AND workflow_state <> 'deleted'
               ORDER BY workflow_state, sis_user_id IS NULL, unique_id COLLATE "public"."und-u-kn-true", position
               LIMIT 1"#,
        )
        .bind(id)
        .fetch_optional(self.env.pool)
        .await?;
        let (login, sis) = pseudonym.map_or((None, None), |(l, s)| (Some(l), s));
        Ok(json!({
            "user_id": self.global(id),
            "uuid": uuid,
            "name": name,
            "short_name": short_name,
            "workflow_state": workflow_state,
            "created_at": time(created_at),
            "updated_at": time(updated_at),
            "user_login": login,
            "user_sis_id": sis,
        }))
    }

    /// `get_attachment_data`
    async fn attachment(&self, id: i64) -> Result<Value, JobError> {
        type Row = (
            Option<i64>, Option<String>, Option<String>, Option<String>, Option<i64>, Option<String>,
            Option<i64>, Option<NaiveDateTime>, Option<NaiveDateTime>, Option<bool>, Option<NaiveDateTime>,
        );
        let (user_id, display_name, filename, context_type, context_id, content_type, folder_id, unlock_at, lock_at, locked, updated_at): Row =
            sqlx::query_as(
                "SELECT user_id, display_name, filename, context_type, context_id, content_type, folder_id,
                        unlock_at, lock_at, locked, updated_at FROM attachments WHERE id = $1",
            )
            .bind(id)
            .fetch_one(self.env.pool)
            .await?;
        Ok(json!({
            "attachment_id": self.global(id),
            "user_id": user_id.map(|u| self.global(u)),
            "display_name": self.truncate(display_name),
            "filename": self.truncate(filename),
            "context_type": context_type,
            "context_id": context_id.map(|c| self.global(c)),
            "content_type": content_type,
            "folder_id": folder_id.map(|f| self.global(f)),
            "unlock_at": time(unlock_at),
            "lock_at": time(lock_at),
            "locked": locked,
            "updated_at": time(updated_at),
        }))
    }
}

/// ActiveSupport `String#truncate(limit, separator: " ")` with the "..." omission.
fn truncate(s: &str, limit: usize) -> String {
    if s.chars().count() <= limit {
        return s.to_owned();
    }
    let stop = limit.saturating_sub(3);
    // `rindex(" ", stop)` may match the character at `stop` itself
    let search: String = s.chars().take(stop + 1).collect();
    let cut = search.rfind(' ').unwrap_or_else(|| s.char_indices().nth(stop).map_or(s.len(), |(i, _)| i));
    format!("{}...", &s[..cut])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn truncate_matches_active_support() {
        assert_eq!(truncate("short", 10), "short");
        assert_eq!(truncate("hello world again", 12), "hello...");
        assert_eq!(truncate("abcdefghijklmnop", 8), "abcde...");
        assert_eq!(truncate("abcde fgh", 8), "abcde...");
        assert_eq!(truncate("héllo wörld", 9), "héllo...");
    }

    #[test]
    fn ids_accept_integers_and_records() {
        let rec = R::ActiveRecord { class: "Submission".into(), id: 7 };
        assert_eq!(ids(Some(&R::Array(vec![R::Int(1), rec]))), vec![1, 7]);
        assert_eq!(ids(Some(&R::Int(3))), vec![3]);
    }
}
