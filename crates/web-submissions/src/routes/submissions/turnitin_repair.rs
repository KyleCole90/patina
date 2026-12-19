//! Turnitin::Client requests used by SupportHelpers::Tii.
use super::plagiarism::{cgi_escape_tii, request_md5};
use crate::api::{Call, Fallback};
use canvas_core::yaml::{self, Value as Y};
use canvas_db::turnitin_rows as db;

type Params = Vec<(&'static str, String)>;

struct Client {
    host: String,
    account: String,
    secret: String,
    row: db::TurnitinAssignment,
}

impl Client {
    async fn load(call: &Call, id: i64) -> Result<Option<Self>, Fallback> {
        let pool = call.ctx.app.db.default_pool();
        let row = db::repair_assignment(pool, id)
            .await?
            .ok_or(Fallback::NOT_FOUND)?;
        let Some(config) = db::enabled_account(pool, row.account_id).await? else {
            return Ok(None);
        };
        let Some((account, ciphertext, salt, _)) =
            canvas_db::submissions_rows::turnitin_account_creds(pool, row.account_id).await?
        else {
            return Ok(None);
        };
        let Some(secret) = canvas_core::security::decrypt_password(
            &ciphertext,
            &salt,
            "instructure_turnitin_secret_shared",
            &call.ctx.app.encryption_keys,
        ) else {
            return Ok(None);
        };
        let host = config
            .turnitin_host
            .unwrap_or_else(|| "api.turnitin.com".into());
        Ok(Some(Self {
            host,
            account,
            secret,
            row,
        }))
    }

    async fn send(
        &self,
        call: &Call,
        fid: &str,
        fcmd: &str,
        params: Params,
    ) -> Result<String, Fallback> {
        self.send_as(call, fid, fcmd, params, None, None).await
    }

    async fn send_as(
        &self,
        call: &Call,
        fid: &str,
        fcmd: &str,
        mut params: Params,
        student: Option<i64>,
        upload: Option<(String, Vec<u8>)>,
    ) -> Result<String, Fallback> {
        let now = call.ctx.clock.now_naive();
        let pool = call.ctx.app.db.default_pool();
        let row = &self.row;
        let course = format!(
            "course_{}",
            row.course_tii_id.unwrap_or(
                crate::routes::speedgrader::common::global_id(pool, row.course_id).await?
            )
        );
        params.extend([
            ("utp", "2".into()),
            ("gmtime", now.format("%Y%m%d%H%M").to_string()[..11].into()),
            ("fid", fid.into()),
            ("fcmd", fcmd.into()),
            ("encrypt", "0".into()),
            ("aid", self.account.clone()),
            ("src", "15".into()),
            ("dis", "1".into()),
            ("uid", course.clone()),
            ("uem", format!("{course}@null.instructure.example.com")),
            ("ufn", row.name.clone()),
            ("uln", "Course".into()),
            ("cid", course.clone()),
            ("ctl", row.name.clone()),
        ]);
        if let Some(user) = student {
            let (_, name) = canvas_db::submissions_rows::find_active_user_name(pool, user)
                .await?
                .ok_or(Fallback::NOT_FOUND)?;
            let email = canvas_db::courses_rows::user_primary_email(pool, user)
                .await?
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| format!("user_{user}@null.instructure.example.com"));
            let mut parts = name.trim().splitn(2, char::is_whitespace);
            let first = parts.next().unwrap_or_default();
            let last = parts
                .next()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .unwrap_or("Student");
            params.retain(|(k, _)| !matches!(*k, "utp" | "uid" | "uem" | "ufn" | "uln"));
            params.extend([
                ("utp", "1".into()),
                ("tem", format!("{course}@null.instructure.example.com")),
                ("uid", format!("{}_user_{user}", self.account)),
                ("uem", email),
                ("ufn", first.into()),
                ("uln", last.into()),
            ]);
        }
        if !matches!(fid, "2" | "3") {
            let assignment = row
                .assignment_tii_id
                .unwrap_or(crate::routes::speedgrader::common::global_id(pool, row.id).await?);
            params.push(("assign", format!("{} - {}", row.title, row.id)));
            params.push(("assignid", format!("assignment_{assignment}")));
        }
        params.push(("md5", request_md5(&params, &self.secret)));
        let url = format!("https://{}/api.asp", self.host);
        let response = if matches!(fid, "4" | "5") {
            let boundary = crate::routes::auth::crypto::random_hex(32);
            let ct = format!("multipart/form-data; boundary={boundary}");
            let mut body = String::new();
            for (key, value) in params {
                let value = cgi_escape_tii(&value).replace('+', "%20");
                body.push_str(&format!("--{boundary}\r\nContent-Disposition: form-data; name=\"{key}\"\r\n\r\n{value}\r\n"));
            }
            let mut body = body.into_bytes();
            if let Some((name, bytes)) = upload {
                let name = cgi_escape_tii(&name);
                body.extend_from_slice(format!("--{boundary}\r\nContent-Disposition: form-data; name=\"pdata\"; filename=\"{name}\"\r\nContent-Type: application/octet-stream\r\n\r\n").as_bytes());
                body.extend(bytes);
                body.extend_from_slice(b"\r\n");
            }
            body.extend_from_slice(format!("--{boundary}--\r\n").as_bytes());
            crate::canvas_http::post_with_headers(&url, &[("Content-Type", &ct)], &body).await
        } else {
            let query: String = params.iter().map(|(k, v)| format!("&{k}={}", cgi_escape_tii(v))).collect();
            crate::canvas_http::get_with_headers(&format!("{url}?{query}"), &[]).await
        }.map_err(|e| Fallback::raised("SocketError", format!("{e:?}")))?;
        Ok(String::from_utf8_lossy(&response.body).into_owned())
    }
}

const ID_LEAD: &[&str] = &[
    "turnitin_id",
    "context_type",
    "title",
    "points_possible",
    "workflow_state",
    "id",
];
const SAVE_LEAD: &[&str] = &[
    "workflow_state",
    "final_grader_id",
    "grader_count",
    "grader_names_visible_to_final_grader",
    "grader_comments_visible_to_graders",
    "graders_anonymous_to_graders",
    "group_category_id",
    "turnitin_enabled",
    "vericite_enabled",
    "anonymous_grading",
    "moderated_grading",
    "lti_context_id",
    "title",
    "peer_review_count",
    "peer_reviews",
    "context_type",
    "points_possible",
    "id",
];

impl Client {
    async fn save(
        &mut self,
        call: &Call,
        settings: Option<&Y>,
        id: Option<i64>,
        lead: &[&str],
    ) -> Result<(), Fallback> {
        use canvas_db::assignment_versions as av;
        let pool = call.ctx.app.db.default_pool();
        let encoded = settings.map(yaml::encode);
        let encoded = encoded.filter(|text| Some(text) != self.row.turnitin_settings.as_ref());
        if encoded.is_none() && id.is_none() {
            return Ok(());
        }
        let now = call.ctx.clock.now_naive();
        db::save_repair(pool, self.row.id, id, encoded.as_deref(), now).await?;
        self.row.assignment_tii_id = self.row.assignment_tii_id.or(id);
        if encoded.is_some() {
            self.row.turnitin_settings = encoded;
        }
        let attrs = av::load_attrs(pool, self.row.id)
            .await
            .map_err(Fallback::after_write)?;
        av::insert_version_now(pool, self.row.id, &attrs.version_yaml(lead), now)
            .await
            .map_err(Fallback::after_write)?;
        Ok(())
    }

    async fn ensure_ids(&mut self, call: &Call, lead: &[&str]) -> Result<(), Fallback> {
        use crate::routes::speedgrader::common::global_id;
        let pool = call.ctx.app.db.default_pool();
        if self.row.course_tii_id.is_none() {
            let id = global_id(pool, self.row.course_id).await?;
            db::ensure_course_tii_id(pool, self.row.course_id, id, call.ctx.clock.now_naive())
                .await?;
            self.row.course_tii_id = Some(id);
        }
        if self.row.assignment_tii_id.is_none() {
            self.save(call, None, Some(global_id(pool, self.row.id).await?), lead)
                .await?;
        }
        Ok(())
    }
}

fn assignment_params(settings: &Y, date: chrono::NaiveDate) -> Params {
    let text = |key| settings.get(key).and_then(Y::as_str).unwrap_or_default();
    let visibility = match text("originality_report_visibility") {
        v @ ("never" | "after_due_date" | "after_grading") => v,
        _ => "immediate",
    };
    let mut p = vec![("originality_report_visibility", visibility.into())];
    for key in [
        "s_paper_check",
        "internet_check",
        "journal_check",
        "exclude_biblio",
        "exclude_quoted",
        "submit_papers_to",
    ] {
        let yes = matches!(settings.get(key), Some(Y::Bool(true) | Y::Int(1)))
            || matches!(text(key), "true" | "1" | "yes" | "on");
        p.push((key, if yes { "1" } else { "0" }.into()));
    }
    let value = crate::api::paginate::ruby_to_i(text("exclude_value"));
    let (kind, value) = match text("exclude_type") {
        "1" => ("1", value.max(1).to_string()),
        "2" => (
            "2",
            if (0..=100).contains(&value) { value } else { 0 }.to_string(),
        ),
        _ => ("0", String::new()),
    };
    p.push(("exclude_type", kind.into()));
    p.push(("exclude_value", value));
    p.push((
        "s_view_report",
        if visibility == "never" { "0" } else { "1" }.into(),
    ));
    for key in ["dtstart", "dtdue", "dtpost"] {
        p.push((key, format!("{date} 00:00:00")));
    }
    p.push(("late_accept_flag", "1".into()));
    p
}

#[derive(Clone, Copy, PartialEq)]
pub(super) enum Fix {
    Course,
    Create,
    Update,
    Md5,
}

// write-safety-answered: support_helpers maps every error through after_write.
pub(super) async fn repair(call: &Call, id: i64, mut fix: Fix) -> Result<(), Fallback> {
    let Some(mut client) = Client::load(call, id).await? else {
        return Ok(());
    };
    let row = &client.row;
    let pool = call.ctx.app.db.default_pool();
    let zone =
        crate::time_parse::course_zone(pool, row.time_zone.as_deref(), row.root_account_id).await?;
    let today = zone.today(call.ctx.clock.now_naive());
    let raw = row.turnitin_settings.as_deref().unwrap_or("--- {}");
    let mut settings = crate::api::raised::yaml(raw)?;
    if fix == Fix::Course {
        let global = crate::routes::speedgrader::common::global_id(pool, row.course_id).await?;
        db::ensure_course_tii_id(pool, row.course_id, global, call.ctx.clock.now_naive()).await?;
        client.send(call, "2", "2", vec![]).await?;
        fix = Fix::Create;
    }
    let lead = if fix == Fix::Md5 { ID_LEAD } else { SAVE_LEAD };
    loop {
        if fix != Fix::Md5 {
            if fix == Fix::Create {
                remove(&mut settings, &["created", "current"]);
            } else {
                put(&mut settings, "created", Y::Bool(true));
            }
            client.save(call, Some(&settings), None, lead).await?;
        }
        client.ensure_ids(call, lead).await?;
        let update = matches!(settings.get("created"), Some(Y::Bool(true)));
        let body = client
            .send(
                call,
                "4",
                if update { "3" } else { "2" },
                assignment_params(&settings, today),
            )
            .await?;
        let doc = roxmltree::Document::parse(&body).ok();
        let text = |key: &str| {
            doc.as_ref()?
                .root_element()
                .children()
                .find(|node| node.has_tag_name(key))?
                .text()
        };
        let code = text("rcode")
            .and_then(|c| c.parse::<i64>().ok())
            .unwrap_or(-1);
        match (code, fix) {
            (1..=99, _) => {
                put(&mut settings, "created", Y::Bool(true));
                put(&mut settings, "current", Y::Bool(true));
                remove(&mut settings, &["error"]);
                return client.save(call, Some(&settings), None, lead).await;
            }
            (206, Fix::Update) => fix = Fix::Create,
            (419, Fix::Create) => fix = Fix::Update,
            _ => {
                return Err(Fallback::raised(
                    "RuntimeError",
                    format!("assignment {id} is still broken: {}", error_hash_inspect(code, text("rmessage"))),
                ));
            }
        }
    }
}

/// `Turnitin::Response#error_hash.inspect` (Ruby 3.4 `Hash#inspect`).
fn error_hash_inspect(code: i64, message: Option<&str>) -> String {
    if (1..=99).contains(&code) {
        return "{}".into();
    }
    let public = match code {
        216 => "The student limit for this account has been reached. Please contact your account administrator.",
        217 => "The turnitin product for this account has expired. Please contact your sales agent to renew the turnitin product.",
        414 => "The originality report for this submission is not available yet.",
        415 => "The originality score for this submission is not available yet.",
        1007 => "The uploaded file is too big.",
        1009 => "Invalid file type. (Valid file types are MS Word, Acrobat PDF, Postscript, Text, HTML, WordPerfect (WPD) and Rich Text Format.)",
        1013 => "The student submission must be more than twenty words of text in order for it to be rated by turnitin.",
        1023 => "The PDF file could not be read. Please make sure that the file is not password protected.",
        _ => "There was an error submitting to the similarity detection service. Please try resubmitting the file before contacting support.",
    };
    let quote = |s: &str| format!("{s:?}");
    format!(
        "{{error_code: {code}, error_message: {}, public_error_message: {}}}",
        message.map_or("nil".into(), quote),
        quote(public)
    )
}

fn remove(data: &mut Y, names: &[&str]) {
    if let Y::Hash(pairs) | Y::HashWithIndifferentAccess(pairs) = data {
        pairs
            .retain(|(k, _)| !matches!(k, Y::Symbol(s) | Y::Str(s) if names.contains(&s.as_str())));
    }
}

use super::show_vericite::set_field as put;

// write-safety-answered: support_helpers maps every error through after_write.
pub(super) async fn check_status(call: &Call, row: &db::Repair) -> Result<(), Fallback> {
    use canvas_jobs::ruby::{
        PerformableMethod, RubyJob, RubyOptions, RubyValue, Sender, enqueue, shard_id_from_default,
    };
    let pool = call.ctx.app.db.default_pool();
    let Some(mut client) = Client::load(call, row.assignment_id).await? else {
        return Err(Fallback::raised(
            "ArgumentError",
            "wrong number of arguments (given 0, expected 2..3)".into(),
        ));
    };
    let mut data = crate::api::raised::yaml(&row.turnitin_data)?;
    let now = call.ctx.clock.now_naive();
    let mut retry = false;
    if let Y::Hash(entries) | Y::HashWithIndifferentAccess(entries) = &mut data {
        for (_, asset) in entries {
            let Some(oid) = asset.get("object_id").and_then(Y::as_str) else {
                continue;
            };
            retry |= !client.report(call, oid.to_owned(), asset).await?;
        }
    }
    if retry {
        let job = RubyJob::PerformableMethod(
            PerformableMethod::on_record("Submission", row.id, "check_turnitin_status")
                .arg(RubyValue::Int(2))
                .sender(Sender::SelfObject),
        );
        let opts = RubyOptions {
            run_at: Some(now + chrono::TimeDelta::minutes(2)),
            shard_id: shard_id_from_default(canvas_db::default_shard_id(pool).await?),
            ..RubyOptions::default()
        };
        let mut conn = pool.acquire().await?;
        enqueue(&mut conn, &job, &opts, now)
            .await
            .map_err(Fallback::after_write)?;
    }
    let sub = db::submission(pool, row.id)
        .await?
        .ok_or(Fallback::NOT_FOUND)?;
    db::save(
        pool,
        row.id,
        Some(&yaml::encode(&data)),
        sub.user_id,
        row.assignment_id,
        sub.submission_type.is_some() || sub.excused.unwrap_or(false),
        now,
    )
    .await?;
    super::updates::enqueue_submission_save_jobs(pool, row.course_id, &[row.id], now).await?;
    canvas_db::submissions_grading::refresh_plagiarism_version(
        pool,
        row.id,
        &["workflow_state", "grade", "id"],
    )
    .await?;
    Ok(())
}

/// TurnitinApi::OutcomesResponseTransformer performs two signed LTI launches,
/// one for the outcomes document and another for the original file.
async fn launch(
    call: &Call,
    tool: &canvas_db::lti_rows::ExternalToolRow,
    params: &std::collections::BTreeMap<String, String>,
    url: &str,
) -> Result<crate::canvas_http::HttpFullResponse, Fallback> {
    use crate::routes::lti::crypto;
    let mut params = params.clone();
    params.insert("resource_link_id".into(), crypto::random_hex(32));
    let signed = crypto::sign_lti1_post_params(
        params,
        url,
        &tool.consumer_key,
        &tool.shared_secret,
        true,
        call.ctx.clock.now().timestamp(),
        &crypto::random_hex(16),
    )
    .ok_or_else(|| {
        Fallback::raised(
            "URI::InvalidURIError",
            format!("bad URI(is not URI?): {url:?}"),
        )
    })?;
    let body = form_urlencoded::Serializer::new(String::new())
        .extend_pairs(signed)
        .finish();
    crate::canvas_http::post_with_headers(
        url,
        &[("Content-Type", "application/x-www-form-urlencoded")],
        body.as_bytes(),
    )
    .await
    .map_err(|e| Fallback::raised("Faraday::ConnectionFailed", format!("{e:?}")))
}

pub(super) async fn update_attachment(
    call: &Call,
    assignment_id: i64,
    user_id: i64,
    attachment_id: i64,
    data: &Y,
) -> Result<(), Fallback> {
    use crate::routes::lti::crypto::hmac_sha1_hex;
    use crate::routes::speedgrader::common::global_id;
    use canvas_db::lti_rows as lti;
    let pool = call.ctx.app.db.default_pool();
    let row = db::repair_assignment(pool, assignment_id)
        .await?
        .ok_or(Fallback::NOT_FOUND)?;
    let tag = db::assignment_external_tool_tag(pool, assignment_id)
        .await?
        .ok_or_else(|| Fallback::nil_method("content"))?;
    let tool = match tag.content_id {
        Some(id) => lti::find_external_tool(pool, id).await?,
        None => None,
    };
    let tool = match tool {
        Some(tool) => tool,
        None => {
            let id = super::turnitin_resubmit::find_lti_tool(
                pool,
                row.course_id,
                row.account_id,
                assignment_id,
            )
            .await?
            .ok_or_else(|| Fallback::nil_method("consumer_key"))?;
            lti::find_external_tool(pool, id)
                .await?
                .ok_or_else(|| Fallback::nil_method("consumer_key"))?
        }
    };
    let now = call.ctx.clock.now_naive();
    let key = call.ctx.app.encryption_keys.current();
    let email = canvas_db::courses_rows::user_primary_email(pool, user_id)
        .await?
        .unwrap_or_default();
    let user = match lti::user_lti_ids(pool, user_id).await?.1 {
        Some(id) => id,
        None => {
            let id = hmac_sha1_hex(&format!("user_{}", global_id(pool, user_id).await?), key);
            lti::set_user_lti_context_id(pool, user_id, &id, now).await?;
            id
        }
    };
    let course = match row.lti_context_id {
        Some(id) => id,
        None => {
            let id = hmac_sha1_hex(
                &format!("course_{}", global_id(pool, row.course_id).await?),
                key,
            );
            lti::set_course_lti_context_id(pool, row.course_id, &id, now).await?;
            id
        }
    };
    let params = std::collections::BTreeMap::from([
        ("roles".into(), "Learner".into()),
        ("lti_message_type".into(), "basic-lti-launch-request".into()),
        ("lti_version".into(), "LTI-1p0".into()),
        ("oauth_callback".into(), "about:blank".into()),
        ("user_id".into(), user),
        ("context_id".into(), course),
        ("context_title".into(), row.name),
        ("lis_person_contact_email_primary".into(), email),
    ]);
    let url = data
        .get("outcome_response")
        .and_then(|v| v.get("outcomes_tool_placement_url"))
        .and_then(Y::as_str)
        .ok_or_else(|| Fallback::nil_method("[]"))?;
    let response = launch(call, &tool, &params, url).await?;
    if !(200..300).contains(&response.status) {
        let body = String::from_utf8_lossy(&response.body);
        let length = body.chars().count();
        let short = if length > 100 {
            format!("{}...", body.chars().take(97).collect::<String>())
        } else {
            body.into_owned()
        };
        return Err(Fallback::raised(
            "TurnitinApi::OutcomesResponseTransformer::InvalidResponse",
            format!(
                "TII returned {} code, content length={length}, message unknown, body {short:?}",
                response.status
            ),
        ));
    }
    let doc: serde_json::Value = serde_json::from_slice(&response.body)
        .map_err(|e| Fallback::raised("Faraday::ParsingError", e.to_string()))?;
    let url = doc["outcome_originalfile"]["launch_url"]
        .as_str()
        .ok_or_else(|| Fallback::nil_method("[]"))?;
    let file = launch(call, &tool, &params, url).await?;
    let disposition = file.header("content-disposition").ok_or_else(|| {
        Fallback::raised(
            "Turnitin::Errors::OriginalSubmissionUnavailableError",
            format!(
                "Turnitin::Errors::OriginalSubmissionUnavailableError, got {}",
                file.status
            ),
        )
    })?;
    let (_, name) = disposition
        .split_once("filename=")
        .ok_or_else(|| Fallback::nil_method("[]"))?;
    let display = name.trim_matches('"').replace('/', "-");
    let name = crate::file_store::replacement_filename(
        &crate::file_store::sanitize_filename(&display),
        now,
    );
    let store = crate::file_store::LocalStore::from_env(call.ctx.app.test_mode)?;
    let stored = store
        .write(attachment_id, &name, &file.body)
        .map_err(Fallback::after_write)?;
    if db::replace_original_file(
        pool,
        attachment_id,
        user_id,
        &name,
        &display,
        file.header("content-type")
            .unwrap_or("application/octet-stream"),
        stored.size,
        &stored.md5,
        now,
    )
    .await?
    {
        let shard = canvas_db::default_shard_id(pool).await?;
        let mut conn = pool.acquire().await?;
        crate::file_store::enqueue_infer_encoding(&mut conn, attachment_id, shard, now).await?;
    }
    Ok(())
}

pub mod plagiarism_jobs;

impl Client {
    async fn report(&mut self, call: &Call, oid: String, asset: &mut Y) -> Result<bool, Fallback> {
        self.ensure_ids(call, ID_LEAD).await?;
        let raw = self
            .send(call, "6", "2", vec![("oid", oid.to_owned())])
            .await?;
        let doc = roxmltree::Document::parse(&raw).ok();
        let score = |name: &str| {
            doc.as_ref()?
                .descendants()
                .find(|n| n.has_tag_name(name))?
                .text()?
                .parse::<f64>()
                .ok()
        };
        let Some(similarity) = score("originalityscore") else {
            return Ok(false);
        };
        put(asset, "similarity_score", Y::Float(similarity));
        for (key, name) in [
            ("web_overlap", "web_overlap"),
            ("publication_overlap", "publication_overlap"),
            ("student_overlap", "student_paper_overlap"),
        ] {
            put(asset, key, Y::Float(score(name).unwrap_or_default()));
        }
        let state = if similarity == 0.0 {
            "none"
        } else if similarity < 25.0 {
            "acceptable"
        } else if similarity < 50.0 {
            "warning"
        } else if similarity < 75.0 {
            "problem"
        } else {
            "failure"
        };
        put(asset, "state", Y::Str(state.into()));
        put(asset, "status", Y::Str("scored".into()));
        Ok(true)
    }
}
