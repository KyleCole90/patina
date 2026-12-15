//! The part of `routes::dashboard::planner` other areas use; the rest is in
//! rust/crates/web-users/src/routes/dashboard/planner.rs.

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use chrono::NaiveDateTime;
use serde_json::Value;
use crate::api::Fallback;

#[derive(Clone, Debug)]
pub struct PlannerBookmark {
    pub label: String,
    pub page: String,
    pub leaf: Option<(Option<String>, i64)>,
}

pub fn fmt_bookmark_dt(dt: NaiveDateTime) -> String {
    format!(
        "{}.{:06}",
        dt.format("%Y-%m-%d %H:%M:%S"),
        dt.and_utc().timestamp_subsec_micros()
    )
}

/// `page_to_bookmark` for `BookmarkedCollection.merge`: `Err` is its
/// `InvalidPage`, and a bookmark `CompositeCollection#validate` refuses is
/// the first page.
pub fn decode_planner_bookmark(
    page_param: &str,
) -> Result<Result<Option<PlannerBookmark>, crate::api::ApiError>, Fallback> {
    if page_param == "first" || page_param == "1" {
        return Ok(Ok(None));
    }
    if let Some(tok) = page_param.strip_prefix("bookmark:") {
        // `JSONToken.decode` uses Ruby's lenient `Base64.decode64`; invalid base64/JSON yields no bookmark
        let Some(val) = crate::api::paginate::json_token_decode(tok) else {
            return Ok(Ok(None));
        };
        // `validate`: `[label, leaf]` with a leaf
        let Some(arr) = val.as_array().filter(|a| a.len() == 2 && !a[1].is_null()) else {
            return Ok(Ok(None));
        };
        // CompositeCollection retains the page for links even if a
        // subcollection rejects its leaf and starts from the beginning.
        let label = arr[0].as_str().unwrap_or_default().to_string();
        let leaf = arr[1].as_array().filter(|a| a.len() == 2).and_then(|item| {
            let dt = match &item[0] {
                Value::Null => None,
                Value::String(s) => Some(s.clone()),
                _ => return None,
            };
            Some((dt, item[1].as_i64()?))
        });
        let page = format!("bookmark:{}", URL_SAFE_NO_PAD.encode(val.to_string()));
        return Ok(Ok(Some(PlannerBookmark { label, page, leaf })));
    }
    if crate::api::paginate::bookmark_page_invalid(page_param) {
        return Ok(Err(crate::api::paginate::invalid_page()));
    }
    Ok(Ok(None))
}

pub fn build_planner_link(
    base_url: &str,
    params: &crate::api::Params,
    current_page: &str,
    next_page: Option<&str>,
    per_page: usize,
) -> String {
    let query = params.to_query(&["page", "per_page", "access_token", "api_key"]);
    let prefix = if query.is_empty() {
        format!("{base_url}?")
    } else {
        format!("{base_url}?{query}&")
    };
    let mut parts = Vec::with_capacity(4);
    parts.push(format!(
        "<{prefix}page={current_page}&per_page={per_page}>; rel=\"current\""
    ));
    if let Some(next) = next_page {
        parts.push(format!(
            "<{prefix}page={next}&per_page={per_page}>; rel=\"next\""
        ));
    }
    parts.push(format!(
        "<{prefix}page=first&per_page={per_page}>; rel=\"first\""
    ));
    if next_page.is_none() {
        parts.push(format!(
            "<{prefix}page={current_page}&per_page={per_page}>; rel=\"last\""
        ));
    }
    parts.join(",")
}

pub fn cmp_leaf(
    a_dt: Option<&str>,
    a_id: i64,
    b_dt: Option<&str>,
    b_id: i64,
    descending: bool,
) -> std::cmp::Ordering {
    let ord = a_dt.cmp(&b_dt).then_with(|| a_id.cmp(&b_id));
    if descending { ord.reverse() } else { ord }
}

/// AssignmentsHelper#student_peer_review_url and Submission::ShowPresenter.
pub fn peer_review_path(
    course: i64,
    assignment: i64,
    user: i64,
    assignment_page: bool,
    anonymous_id: Option<&str>,
) -> String {
    let base = format!("/courses/{course}/assignments/{assignment}");
    match (assignment_page, anonymous_id) {
        (true, Some(id)) => format!("{base}?anonymous_asset_id={id}"),
        (true, None) => format!("{base}?reviewee_id={user}"),
        (false, Some(id)) => format!("{base}/anonymous_submissions/{id}"),
        (false, None) => format!("{base}/submissions/{user}"),
    }
}
