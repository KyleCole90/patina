//! The Outcomes Service client (`CanvasOutcomesHelper`, `OutcomesRequestBatcher`):
//! JWT-authorized `CanvasHttp.get`s to the domain in the root account's
//! `settings[:provision]["outcomes"]`, split until each JWT is under 7 KiB,
//! paged by the `Per-Page` and `Total` headers.

use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use canvas_core::yaml::Value as Y;
use hmac::{Hmac, Mac};
use serde_json::{Map, Value, json};

use crate::api::Fallback;

const MAX_JWT_SIZE: usize = 7_168;
const DEFAULT_PER_PAGE: i64 = 200;
const MAX_RETRIES: u32 = 3;

/// `account.settings.dig(:provision, "outcomes")` where it has the three keys
/// `extract_domain_jwt` checks for (`key?`, so a nil value still counts).
pub(crate) struct Provision {
    domain: Option<String>,
    consumer_key: Value,
    jwt_secret: Option<String>,
}

fn get<'a>(v: &'a Y, key: &str, symbol: bool) -> Option<&'a Y> {
    let (pairs, indifferent) = match v {
        Y::Hash(p) => (p, false),
        Y::HashWithIndifferentAccess(p) => (p, true),
        _ => return None,
    };
    pairs.iter().find_map(|(k, val)| {
        let hit = match k {
            Y::Str(s) => s == key && (indifferent || !symbol),
            Y::Symbol(s) => s == key && symbol,
            _ => false,
        };
        hit.then_some(val)
    })
}

fn scalar_json(v: &Y) -> Value {
    match v {
        Y::Str(s) => json!(s),
        Y::Int(i) => json!(i),
        Y::Bool(b) => json!(b),
        Y::Float(f) => json!(f),
        _ => Value::Null,
    }
}

fn scalar_s(v: &Y) -> Option<String> {
    match v {
        Y::Nil => None,
        Y::Str(s) => Some(s.clone()),
        Y::Int(i) => Some(i.to_string()),
        Y::Symbol(s) => Some(s.clone()),
        other => Some(format!("{other:?}")),
    }
}

impl Provision {
    pub(crate) async fn for_account(pool: &canvas_db::PgPool, account_id: i64) -> Result<Option<Provision>, Fallback> {
        let raw = canvas_db::migrations_rows::account_by_id(pool, account_id).await?.and_then(|a| a.settings);
        let Some(raw) = raw else { return Ok(None) };
        let settings = crate::api::raised::yaml(&raw)?;
        let Some(outcomes) = get(&settings, "provision", true).and_then(|p| get(p, "outcomes", false)) else {
            return Ok(None);
        };
        // `ApplicationController.test_cluster?` is false outside beta and test clusters
        let (Some(ck), Some(secret), Some(domain)) =
            (get(outcomes, "consumer_key", true), get(outcomes, "jwt_secret", true), get(outcomes, "domain", true))
        else {
            return Ok(None);
        };
        Ok(Some(Provision { domain: scalar_s(domain), consumer_key: scalar_json(ck), jwt_secret: scalar_s(secret) }))
    }

    /// `JWT.encode({host:, consumer_key:, scope:, exp: 1.day.from_now.to_i, **props}, jwt_secret, "HS512")`.
    fn jwt(&self, scope: &str, props: &[(String, Value)], now: chrono::NaiveDateTime) -> Result<String, Fallback> {
        let Some(secret) = &self.jwt_secret else {
            return Err(Fallback::raised("TypeError", "no implicit conversion of nil into String".into()));
        };
        let mut payload = Map::new();
        payload.insert("host".into(), self.domain.clone().map_or(Value::Null, Value::String));
        payload.insert("consumer_key".into(), self.consumer_key.clone());
        payload.insert("scope".into(), json!(scope));
        payload.insert("exp".into(), json!(now.and_utc().timestamp() + 86_400));
        for (k, v) in props {
            payload.insert(k.clone(), v.clone());
        }
        let head = URL_SAFE_NO_PAD.encode(br#"{"alg":"HS512"}"#);
        let body = URL_SAFE_NO_PAD.encode(Value::Object(payload).to_string());
        let mut mac = Hmac::<sha2::Sha512>::new_from_slice(secret.as_bytes()).expect("hmac key");
        mac.update(format!("{head}.{body}").as_bytes());
        let sig = URL_SAFE_NO_PAD.encode(mac.finalize().into_bytes());
        Ok(format!("{head}.{body}.{sig}"))
    }
}

/// OutcomesService::Service.start_outcome_alignment_service_clone.
/// Only an exception makes the caller mark the assignment failed.
/// Unexpected HTTP statuses are reported and return nil in Rails.
pub(crate) async fn batch_clone(
    call: &crate::api::Call,
    root_id: i64,
    source_id: i64,
    target_id: i64,
    new_context_id: i64,
    original_context_id: i64,
) -> Result<bool, Fallback> {
    let Some(p) = Provision::for_account(call.ctx.app.db.default_pool(), root_id).await? else {
        return Ok(true);
    };
    let Some(domain) = p.domain.as_deref().filter(|s| !s.trim().is_empty()) else { return Ok(true) };
    if p.jwt_secret.as_deref().is_none_or(|s| s.trim().is_empty())
        || p.consumer_key.as_str().is_none_or(|s| s.trim().is_empty()) {
        return Ok(true);
    }
    let payload = [
        ("original_assignment_id".into(), json!(source_id)),
        ("copied_assignment_id".into(), json!(target_id)),
        ("new_context_id".into(), json!(new_context_id)),
        ("original_context_id".into(), json!(original_context_id)),
    ];
    let jwt = p.jwt("outcome_alignment_sets.batch_clone", &payload, call.ctx.clock.now_naive())?;
    let url = format!("{}://{domain}/api/alignment_sets/batch_clone", protocol());
    let headers = [("Authorization", jwt.as_str()), ("Content-Type", "application/json")];
    let body = Value::Object(payload.iter().cloned().collect()).to_string();
    let result = crate::canvas_http::request_checked("POST", &url, &headers, body.as_bytes(), call.ctx.app.test_mode).await;
    Ok(match result {
        Err(_) => false,
        Ok(r) if matches!(r.status, 200 | 202) => {
            r.body.iter().all(u8::is_ascii_whitespace) || serde_json::from_slice::<Value>(&r.body).is_ok()
        }
        Ok(r) => {
            use crate::api::error_report;
            let fields = payload.into_iter().map(|(name, value)| (Y::Symbol(name), Y::Int(value.as_i64().unwrap()))).collect();
            let data = error_report::capture_message_in_context(&call.ctx, vec![
                (Y::Str("status_code".into()), Y::Str(r.status.to_string())),
                (Y::Str("body".into()), Y::Str(String::from_utf8_lossy(&r.body).into_owned())),
                (Y::Str("payload".into()), Y::Hash(fields)),
            ]);
            canvas_db::lti_reg_rows::report_missing_copy(
                call.ctx.app.db.default_pool(), "Unexpected response from Outcomes Service batch clone alignment sets",
                &error_report::unknown_email(), &data, call.ctx.clock.now_naive(),
            ).await.map_err(Fallback::after_write)?;
            true
        }
    })
}

/// A request param: `"1,2,3"` lists and scalars, in `params` order.
pub(crate) type Params = Vec<(String, Value)>;

fn value_s(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        Value::Null => String::new(),
        other => other.to_string(),
    }
}

/// `Hash#to_query`: keys sorted, `CGI.escape`d.
fn to_query(params: &Params) -> String {
    let esc = |s: &str| form_urlencoded::byte_serialize(s.as_bytes()).collect::<String>();
    let mut pairs: Vec<String> = params.iter().map(|(k, v)| format!("{}={}", esc(k), esc(&value_s(v)))).collect();
    pairs.sort();
    pairs.join("&")
}

/// `OutcomesRequestBatcher#split_requests`: (jwt, params) per request.
fn split(p: &Provision, scope: &str, params: Params, now: chrono::NaiveDateTime) -> Result<Vec<(String, Params)>, Fallback> {
    let jwt = p.jwt(scope, &params, now)?;
    if p.domain.is_none() {
        return Ok(Vec::new());
    }
    if jwt.len() < MAX_JWT_SIZE {
        return Ok(vec![(jwt, params)]);
    }
    // `params.sort_by { |_k, v| -v.length }` (stable here; Ruby's isn't)
    let mut order: Vec<usize> = (0..params.len()).collect();
    order.sort_by_key(|&i| std::cmp::Reverse(value_s(&params[i].1).chars().count()));
    for i in order {
        let parts: Vec<String> = value_s(&params[i].1).split(',').map(str::to_string).collect();
        // `each_slice((size / 2.0).round)`
        let half = ((parts.len() as f64) / 2.0).round() as usize;
        if half == 0 || parts.len() <= half {
            continue;
        }
        let (left, right) = parts.split_at(half);
        let with = |vals: &[String]| {
            let mut n = params.clone();
            n[i].1 = Value::String(vals.join(","));
            n
        };
        let mut out = split(p, scope, with(left), now)?;
        out.extend(split(p, scope, with(right), now)?);
        return Ok(out);
    }
    Ok(vec![(jwt, params)])
}

pub(crate) struct Client<'a> {
    pub provision: &'a Provision,
    pub context_id: i64,
    pub now: chrono::NaiveDateTime,
    pub test_mode: bool,
}

fn protocol() -> String {
    std::env::var("OUTCOMES_SERVICE_PROTOCOL").unwrap_or_else(|_| "http".into())
}

/// `"#{params}"` (`Hash#inspect` of symbol keys) for `OSFetchError` messages.
fn inspect(params: &Params) -> String {
    let parts: Vec<String> = params
        .iter()
        .map(|(k, v)| match v {
            Value::String(s) => format!("{k}: {}", serde_json::to_string(s).unwrap_or_default()),
            Value::Null => format!("{k}: nil"),
            other => format!("{k}: {other}"),
        })
        .collect();
    format!("{{{}}}", parts.join(", "))
}

fn os_error(message: String) -> Fallback {
    Fallback::raised("CanvasOutcomesHelper::OSFetchError", message)
}

impl Client<'_> {
    /// `CanvasHttp.get` with `MAX_RETRIES` tries, then `OSFetchError`.
    async fn fetch(&self, endpoint: &str, jwt: &str, params: &Params) -> Result<crate::canvas_http::HttpFullResponse, Fallback> {
        let domain = self.provision.domain.clone().unwrap_or_default();
        let url = format!("{}://{domain}/{endpoint}?{}", protocol(), to_query(params));
        let mut tries = 0;
        loop {
            match crate::canvas_http::request_checked("GET", &url, &[("Authorization", jwt)], b"", self.test_mode).await {
                Ok(r) => return Ok(r),
                Err(_) => {
                    tries += 1;
                    if tries >= MAX_RETRIES {
                        return Err(os_error(format!(
                            "Failed to fetch results for context {} {}",
                            self.context_id,
                            inspect(params)
                        )));
                    }
                }
            }
        }
    }

    /// `threaded_request`: every batch's pages, concatenated. `whole` parses
    /// each page as the result list (the alignments callback); otherwise its
    /// `results`, with string attempt metadata parsed.
    pub(crate) async fn threaded_request(&self, scope: &str, endpoint: &str, params: Params, whole: bool) -> Result<Vec<Value>, Fallback> {
        let mut out = Vec::new();
        // `reqs.pop` takes the batches from the end
        for (jwt, params) in split(self.provision, scope, params, self.now)?.into_iter().rev() {
            out.extend(self.get_request(endpoint, &jwt, &params, whole).await?);
        }
        Ok(out)
    }

    async fn get_request(&self, endpoint: &str, jwt: &str, params: &Params, whole: bool) -> Result<Vec<Value>, Fallback> {
        let mut page = 1;
        let mut all = Vec::new();
        loop {
            let (results, total_pages) = self.get_request_page(endpoint, jwt, params, page, DEFAULT_PER_PAGE, whole).await?;
            all.extend(results);
            if (page as f64) >= total_pages {
                break;
            }
            page += 1;
        }
        Ok(all)
    }

    /// `get_request_page`: the page's results and `total_pages`.
    pub(crate) async fn get_request_page(
        &self,
        endpoint: &str,
        jwt: &str,
        params: &Params,
        page: i64,
        per_page: i64,
        whole: bool,
    ) -> Result<(Vec<Value>, f64), Fallback> {
        let mut params = params.clone();
        params.push(("per_page".into(), json!(per_page)));
        params.push(("page".into(), json!(page)));
        let res = self.fetch(endpoint, jwt, &params).await?;
        let body = String::from_utf8_lossy(&res.body).into_owned();
        if !(200..300).contains(&res.status) {
            return Err(os_error(format!("Error retrieving results from Outcomes Service: {body}")));
        }
        let to_i = |h: &str| crate::api::paginate::ruby_to_i(res.header(h).unwrap_or(""));
        let per_page = to_i("Per-Page");
        let total = res.header("Total").map_or(0.0, |t| ruby_to_f(t));
        let total_pages = (total / per_page as f64).ceil();
        if !total_pages.is_finite() {
            let shown = if total_pages.is_nan() { "NaN" } else if total_pages > 0.0 { "Infinity" } else { "-Infinity" };
            return Err(Fallback::raised("FloatDomainError", shown.into()));
        }
        let parse_err = || os_error(format!("Error parsing JSON results from Outcomes Service: {body}"));
        let parsed: Value = serde_json::from_str(&body).map_err(|_| parse_err())?;
        let results = if whole {
            parsed
        } else {
            let Value::Object(mut o) = parsed else { return Err(parse_err()) };
            let mut r = o.remove("results").unwrap_or(Value::Null);
            if let Value::Array(items) = &mut r {
                for item in items {
                    let Some(Value::Array(attempts)) = item.get_mut("attempts") else { continue };
                    for a in attempts {
                        if let Some(meta) = a.get_mut("metadata")
                            && let Value::String(s) = meta
                        {
                            *meta = serde_json::from_str(s).map_err(|_| parse_err())?;
                        }
                    }
                }
            }
            r
        };
        // `all_results.concat(results)`
        let list = match results {
            Value::Array(a) => a,
            Value::Null => return Err(Fallback::raised("TypeError", "no implicit conversion of nil into Array".into())),
            _ => return Err(Fallback::raised("TypeError", "no implicit conversion into Array".into())),
        };
        Ok((list, total_pages))
    }
}

/// Ruby `String#to_f`.
fn ruby_to_f(s: &str) -> f64 {
    let t = s.trim_start();
    let end = t
        .char_indices()
        .take_while(|&(i, c)| c.is_ascii_digit() || c == '.' || ((c == '-' || c == '+') && i == 0) || c == 'e' || c == 'E')
        .map(|(i, c)| i + c.len_utf8())
        .last()
        .unwrap_or(0);
    let mut cut = &t[..end];
    while !cut.is_empty() && cut.parse::<f64>().is_err() {
        cut = &cut[..cut.len() - 1];
    }
    cut.parse().unwrap_or(0.0)
}

/// `get_outcome_alignments(context, outcome_ids, additional)`; `None` where
/// the ids are blank (the caller checks the feature flag).
pub(crate) async fn outcome_alignments(
    client: &Client<'_>,
    context_uuid: &str,
    outcome_ids: &str,
    additional: Params,
) -> Result<Option<Vec<Value>>, Fallback> {
    if outcome_ids.is_empty() {
        return Ok(None);
    }
    let mut params: Params = vec![
        ("context_uuid".into(), json!(context_uuid)),
        ("external_outcome_id_list".into(), json!(outcome_ids)),
    ];
    params.extend(additional);
    Ok(Some(client.threaded_request("lmgb_results.show", "api/outcomes/list", params, true).await?))
}

/// `get_lmgb_results(context, assignment_ids, type, outcome_ids, user_uuids)`
/// with the default `quizzes.quiz` artifact type.
pub(crate) async fn lmgb_results(
    client: &Client<'_>,
    assignment_ids: &str,
    outcome_ids: &str,
    user_uuids: &str,
) -> Result<Option<Vec<Value>>, Fallback> {
    if assignment_ids.is_empty() || outcome_ids.is_empty() {
        return Ok(None);
    }
    let mut params: Params = vec![
        ("associated_asset_id_list".into(), json!(assignment_ids)),
        ("associated_asset_type".into(), json!("canvas.assignment.quizzes")),
        ("external_outcome_id_list".into(), json!(outcome_ids)),
    ];
    if !user_uuids.is_empty() {
        params.push(("user_uuid_list".into(), json!(user_uuids)));
    }
    params.push(("artifact_type".into(), json!("quizzes.quiz")));
    Ok(Some(client.threaded_request("lmgb_results.show", "api/authoritative_results", params, false).await?))
}

/// `OutcomesServiceAlignmentsHelper::PER_PAGE`.
const ALIGNMENTS_PER_PAGE: i64 = 25;

impl Client<'_> {
    /// `get_paginated_results`: one page of `api/alignments` as
    /// (`external_id`, alignments) pairs, and `Total-Pages`.
    async fn alignments_page(&self, jwt: &str, params: &Params, page: i64) -> Result<(Vec<(Value, Value)>, i64), Fallback> {
        let mut params = params.clone();
        params.push(("page".into(), json!(page)));
        params.push(("per_page".into(), json!(ALIGNMENTS_PER_PAGE)));
        let res = self.fetch("api/alignments", jwt, &params).await?;
        let body = String::from_utf8_lossy(&res.body).into_owned();
        if !(200..300).contains(&res.status) {
            return Err(os_error(format!("Error retrieving outcome alignments from the Outcomes Service: {body}")));
        }
        let total = crate::api::paginate::ruby_to_i(res.header("Total-Pages").unwrap_or(""));
        let parse_err = || os_error(format!("Error parsing JSON from the Outcomes Service: {body}"));
        // `(resp_body[:outcomes] || []).to_h { |o| [o[:external_id], o[:alignments] || []] }`
        let parsed: Value = serde_json::from_str(&body).map_err(|_| parse_err())?;
        let Value::Object(resp) = parsed else { return Err(parse_err()) };
        let outcomes = match resp.get("outcomes") {
            None | Some(Value::Null) | Some(Value::Bool(false)) => Vec::new(),
            Some(Value::Array(a)) => a.clone(),
            Some(_) => return Err(parse_err()),
        };
        let mut pairs = Vec::new();
        for o in outcomes {
            let Value::Object(o) = o else { return Err(parse_err()) };
            let alignments = match o.get("alignments") {
                None | Some(Value::Null) | Some(Value::Bool(false)) => json!([]),
                Some(a) => a.clone(),
            };
            pairs.push((o.get("external_id").cloned().unwrap_or(Value::Null), alignments));
        }
        Ok((pairs, if total > 0 { total } else { 1 }))
    }
}

/// `get_os_aligned_outcomes(context)` without its 60-second `Rails.cache`:
/// every page merged, later pages winning; `None` without a provision.
async fn os_aligned_outcomes(client: &Client<'_>, context_uuid: &str) -> Result<Option<Vec<(Value, Value)>>, Fallback> {
    let params: Params = vec![("context_uuid".into(), json!(context_uuid)), ("context_id".into(), json!(client.context_id))];
    let jwt = client.provision.jwt("outcome_alignments.show", &params, client.now)?;
    if client.provision.domain.is_none() {
        return Ok(None);
    }
    let (mut merged, total_pages) = client.alignments_page(&jwt, &params, 1).await?;
    for page in 2..=total_pages {
        for (k, v) in client.alignments_page(&jwt, &params, page).await?.0 {
            match merged.iter_mut().find(|(mk, _)| *mk == k) {
                Some(slot) => slot.1 = v,
                None => merged.push((k, v)),
            }
        }
    }
    Ok(Some(merged))
}

/// `get_active_os_alignments(course)`: outcome id to its alignments to
/// active New Quizzes, for the course's not-deleted outcome links, in link
/// order. Empty without a provision.
pub(crate) async fn active_os_alignments(
    pool: &canvas_db::PgPool,
    course_id: i64,
    root_account_id: i64,
    now: chrono::NaiveDateTime,
    test_mode: bool,
) -> Result<Vec<(String, Vec<Value>)>, Fallback> {
    let Some(provision) = Provision::for_account(pool, root_account_id).await? else {
        return Ok(Vec::new());
    };
    let uuid = canvas_db::outcomes_rubrics_rows::course_uuid(pool, course_id).await?.unwrap_or_default();
    let client = Client { provision: &provision, context_id: course_id, now, test_mode };
    let Some(os) = os_aligned_outcomes(&client, &uuid).await? else {
        return Ok(Vec::new());
    };
    if os.is_empty() {
        return Ok(Vec::new());
    }
    let quizzes: Vec<String> = canvas_db::outcomes_rubrics_rows::active_external_tool_assignment_ids(pool, course_id)
        .await?
        .iter()
        .map(i64::to_string)
        .collect();
    let mut out: Vec<(String, Vec<Value>)> = Vec::new();
    for oid in canvas_db::outcomes_rubrics_rows::course_outcome_link_ids(pool, course_id, true).await? {
        let key = oid.to_string();
        if out.iter().any(|(k, _)| *k == key) {
            continue;
        }
        let Some((_, alignments)) = os.iter().find(|(k, _)| k.as_str() == Some(key.as_str())) else {
            continue;
        };
        let Value::Array(list) = alignments else {
            // `Hash#filter` yields pairs, and `pair[:associated_asset_type]` raises
            return Err(Fallback::raised("TypeError", "no implicit conversion of Symbol into Integer".into()));
        };
        let mut kept = Vec::new();
        for a in list {
            let Value::Object(m) = a else {
                return Err(Fallback::raised("TypeError", "no implicit conversion of Symbol into Integer".into()));
            };
            let quiz = m.get("associated_asset_type") == Some(&json!("canvas.assignment.quizzes"))
                && m.get("associated_asset_id").and_then(Value::as_str).is_some_and(|id| quizzes.iter().any(|q| q == id));
            if quiz {
                kept.push(a.clone());
            }
        }
        if !kept.is_empty() {
            out.push((key, kept));
        }
    }
    Ok(out)
}

/// `find_external_quiz_alignments(outcome, course)`'s assignment ids: the
/// `quizzes.quiz`/`quizzes.item` alignments to `canvas.assignment.quizzes`,
/// deduped in order (the caller loads the active assignments).
pub(crate) fn external_quiz_ids(active: &[(String, Vec<Value>)], outcome_id: i64) -> Vec<i64> {
    let Some((_, list)) = active.iter().find(|(k, _)| *k == outcome_id.to_string()) else {
        return Vec::new();
    };
    let mut ids = Vec::new();
    for a in list {
        let supported = matches!(a.get("artifact_type").and_then(Value::as_str), Some("quizzes.quiz" | "quizzes.item"));
        if supported && a.get("associated_asset_type") == Some(&json!("canvas.assignment.quizzes")) {
            let id = a.get("associated_asset_id").and_then(Value::as_str).map_or(0, crate::api::paginate::ruby_to_i);
            if !ids.contains(&id) {
                ids.push(id);
            }
        }
    }
    ids
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn query_sorts_and_escapes() {
        let p: Params = vec![("b".into(), json!("1,2")), ("a".into(), json!(false)), ("c".into(), json!("x y"))];
        assert_eq!(to_query(&p), "a=false&b=1%2C2&c=x+y");
    }

    #[test]
    fn to_f() {
        assert_eq!(ruby_to_f("12abc"), 12.0);
        assert_eq!(ruby_to_f(""), 0.0);
        assert_eq!(ruby_to_f("2.5"), 2.5);
    }
}
