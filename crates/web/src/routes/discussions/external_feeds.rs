//! `ExternalFeedsController`: `index`, `create`, `destroy` for Courses and Groups.

use axum::http::StatusCode;
use canvas_db::discussions_store as ddb;
use canvas_policy::coursework_facts::CourseworkScope;
use canvas_policy::files_facts::FilesScope;
use canvas_policy::ids::UserId;
use canvas_serializers::discussion::external_feed_api_json;
use serde_json::{Value, json};

use super::super::courses::{Outcome, unauthorized};
use super::{
    ContextParam, DiscPerm, ResolvedContext, check_prereqs, context_base_scope, context_can,
    page_offset, parse_local_id, resolve_context,
};
use crate::api::{self, ApiError, Call, Fallback, Page};

const VERBOSITIES: &[&str] = &["full", "link_only", "truncate"];

/// Checks `@context.announcements.temp_record.grants_right?(@current_user, session, :create)`.
async fn can_create_announcement(call: &Call, ctx: &ResolvedContext, me: i64) -> Result<bool, Fallback> {
    let gscope = context_base_scope(ctx, Some(me));
    let mut perm = DiscPerm::load(
        call,
        &gscope,
        &CourseworkScope::default(),
        &FilesScope::default(),
    )
    .await?;
    perm.ask(|p| {
        let u = Some(UserId(me));
        let mod_read = context_can(p, ctx, u, "read_announcements")
            && context_can(p, ctx, u, "moderate_forum");
        let group_create = matches!(ctx, ResolvedContext::Group(_))
            && context_can(p, ctx, u, "create_forum");
        mod_read || group_create
    })
    .await
}

/// Validates and normalizes an external feed URL matching `CanvasHttp.validate_url(value, allowed_schemes: %w[http https])`.
fn normalize_feed_url(raw: &str) -> Result<String, ()> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.len() > 255 {
        return Err(());
    }
    if trimmed.chars().any(char::is_whitespace) {
        return Err(());
    }
    let candidate = if trimmed.contains("://") {
        trimmed.to_string()
    } else {
        format!("http://{trimmed}")
    };
    let Some((scheme, rest)) = candidate.split_once("://") else {
        return Err(());
    };
    let scheme_lc = scheme.to_ascii_lowercase();
    if scheme_lc != "http" && scheme_lc != "https" {
        return Err(());
    }
    let host_port = rest.split(['/', '?', '#']).next().unwrap_or("");
    let host = host_port.split(':').next().unwrap_or("");
    if host.is_empty()
        || !host
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_'))
    {
        return Err(());
    }
    Ok(candidate)
}

pub(crate) async fn index(call: Call, ctx_param: ContextParam, lang: Option<String>) -> Outcome {
    if let Some(res) = check_prereqs(&call, lang.as_deref()).await? {
        return Ok(res);
    }
    let me = call.ctx.login.as_ref().unwrap().user.id;
    let ctx = match resolve_context(&call, &ctx_param).await? {
        Ok(c) => c,
        Err(res) => return Ok(res),
    };
    if !can_create_announcement(&call, &ctx, me).await? {
        return Ok(unauthorized(&call));
    }

    let pool = call.ctx.app.db.default_pool();
    // `Folio::InvalidPage` for a page below 1 is the API's 404
    let Some(pre_page) = Page::from_params(&call.params, usize::MAX / 4) else {
        return Ok(call.error(ApiError::Status(axum::http::StatusCode::NOT_FOUND)));
    };
    let (feeds, total) = ddb::list_external_feeds(
        pool,
        ctx.context_type(),
        ctx.id(),
        pre_page.per_page,
        page_offset(&pre_page),
    )
    .await?;
    let page = Page { total: total as i64, ..pre_page };
    let ids: Vec<i64> = feeds.iter().map(|f| f.id).collect();
    let counts = ddb::external_feed_entries_counts(pool, &ids).await?;
    let out: Vec<Value> = feeds
        .iter()
        .map(|f| Value::Object(external_feed_api_json(f, counts.get(&f.id).copied().unwrap_or(0))))
        .collect();

    let url = format!("{}{}/external_feeds", call.origin, ctx.api_prefix());
    let link = page.link_header(&url, &call.params);
    Ok(api::with_link(call.json(Value::Array(out)), &link))
}

pub(crate) async fn create(call: Call, ctx_param: ContextParam, lang: Option<String>) -> Outcome {
    if let Some(res) = check_prereqs(&call, lang.as_deref()).await? {
        return Ok(res);
    }
    let me = call.ctx.login.as_ref().unwrap().user.id;
    let ctx = match resolve_context(&call, &ctx_param).await? {
        Ok(c) => c,
        Err(res) => return Ok(res),
    };
    if !can_create_announcement(&call, &ctx, me).await? {
        return Ok(unauthorized(&call));
    }

    let raw_url = call.params.get("url");
    let normalized_url = match raw_url {
        None | Some("") => {
            return Ok(call.enc.render(
                StatusCode::BAD_REQUEST,
                json!({
                    "errors": {
                        "url": [
                            { "attribute": "url", "message": "can't be blank", "type": "blank" },
                            { "attribute": "url", "message": "is not a valid URL", "type": "is not a valid URL" }
                        ]
                    }
                }),
            ));
        }
        Some(u) => match normalize_feed_url(u) {
            Ok(nu) => nu,
            Err(()) => {
                return Ok(call.enc.render(
                    StatusCode::BAD_REQUEST,
                    json!({
                        "errors": {
                            "url": [
                                { "attribute": "url", "message": "is not a valid URL", "type": "is not a valid URL" }
                            ]
                        }
                    }),
                ));
            }
        },
    };

    let header_match = call
        .params
        .get("header_match")
        .map(str::trim)
        .filter(|s| !s.is_empty());

    let raw_verb = call.params.get("verbosity").unwrap_or("full");
    let verbosity = if VERBOSITIES.contains(&raw_verb) {
        raw_verb
    } else {
        "full"
    };

    let pool = call.ctx.app.db.default_pool();
    if ddb::external_feed_duplicate_exists(
        pool,
        ctx.context_type(),
        ctx.id(),
        &normalized_url,
        verbosity,
        header_match,
    )
    .await?
    {
        return Ok(call.enc.render(
            StatusCode::BAD_REQUEST,
            json!({
                "errors": {
                    "url": [
                        { "attribute": "url", "message": "has already been taken", "type": "taken" }
                    ]
                }
            }),
        ));
    }

    let now = call.ctx.clock.now_naive();
    let feed = ddb::create_external_feed(
        pool,
        ctx.context_type(),
        ctx.id(),
        me,
        &normalized_url,
        header_match,
        verbosity,
        now,
    )
    .await?;
    Ok(call.json(Value::Object(external_feed_api_json(&feed, 0))))
}

pub(crate) async fn destroy(
    call: Call,
    ctx_param: ContextParam,
    feed_raw: String,
    lang: Option<String>,
) -> Outcome {
    if let Some(res) = check_prereqs(&call, lang.as_deref()).await? {
        return Ok(res);
    }
    let me = call.ctx.login.as_ref().unwrap().user.id;
    let ctx = match resolve_context(&call, &ctx_param).await? {
        Ok(c) => c,
        Err(res) => return Ok(res),
    };
    if !can_create_announcement(&call, &ctx, me).await? {
        return Ok(unauthorized(&call));
    }

    let feed_id = parse_local_id(&feed_raw, "non-numeric external_feed_id")?;
    let pool = call.ctx.app.db.default_pool();
    let Some(feed) = ddb::find_external_feed(pool, ctx.context_type(), ctx.id(), feed_id).await? else {
        return Ok(call.error(ApiError::NotFound));
    };
    let entries_count = ddb::destroy_external_feed(pool, feed.id).await?;
    Ok(call.json(Value::Object(external_feed_api_json(&feed, entries_count))))
}
