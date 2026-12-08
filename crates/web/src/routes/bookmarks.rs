//! `Bookmarks::BookmarksController` (`/api/v1/users/self/bookmarks`): a
//! user's own bookmarks, ordered by acts_as_list's `position`.
//!
//! The model has no validations, so `create` and `update` always save and
//! `render_errors` never runs. Everything that would raise after a save
//! (`position` that has no `to_i`) or that Ruby would write differently
//! (floats in `data`) goes to Rails before any write.

use axum::Router;
use axum::extract::{Path, Request, State};
use axum::http::{HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use canvas_db::misc_rows::{self as rows, Bookmark};
use serde_json::{Value, json};

use super::ported;
use crate::AppState;
use crate::api::{self, ApiError, Call, Fallback, Page, Param};
use crate::api::json::escape_html_entities;
use crate::api::raised::db_err;

pub fn routes() -> Router<AppState> {
    let base = "/api/v1/users/self/bookmarks";
    Router::new()
        .route(base, ported(get(index).post(create)))
        .route(&format!("{base}/"), ported(get(index).post(create)))
        .route(&format!("{base}/{{id}}"), ported(get(show).put(update).delete(destroy)))
}

#[derive(Clone, Copy)]
enum Act {
    Show,
    Update,
    Destroy,
}

async fn index(State(app): State<AppState>, req: Request) -> Response {
    api::serve_json(app, req, |call| async move {
        let me = match me(&call)? {
            Ok(id) => id,
            Err(res) => return Ok(res),
        };
        let pool = call.ctx.app.db.default_pool();
        let all = rows::bookmarks(pool, me).await.map_err(db_err)?;
        let Some(page) = Page::from_params(&call.params, all.len()) else {
            return Ok(call.error(ApiError::Status(StatusCode::NOT_FOUND)));
        };
        let items = page.slice(&all).iter().map(as_json).collect::<Result<Vec<_>, _>>()?;
        let base = format!("{}/api/v1/users/self/bookmarks", call.origin);
        let link = page.link_header(&base, &call.params);
        Ok(api::with_link(call.json(Value::Array(items)), &link))
    })
    .await
}

async fn create(State(app): State<AppState>, req: Request) -> Response {
    api::serve_json(app, req, |call| async move {
        let me = match me(&call)? {
            Ok(id) => id,
            Err(res) => return Ok(res),
        };
        let fields = Fields::read(&call)?;
        // `name` and `url` are NOT NULL: Rails raises NotNullViolation
        let (Some(name), Some(url)) = (&fields.name, &fields.url) else {
            return Err(Fallback("bookmark create without a name or url"));
        };
        let pool = call.ctx.app.db.default_pool();
        let json = fields.json.flatten();
        let row = rows::create_bookmark(pool, me, name, url, json.as_deref(), fields.position)
            .await
            .map_err(db_err)?;
        Ok(call.json(as_json(&row).map_err(Fallback::after_write)?))
    })
    .await
}

async fn show(State(app): State<AppState>, Path(id): Path<String>, req: Request) -> Response {
    member(app, id, Act::Show, req).await
}
async fn update(State(app): State<AppState>, Path(id): Path<String>, req: Request) -> Response {
    member(app, id, Act::Update, req).await
}
async fn destroy(State(app): State<AppState>, Path(id): Path<String>, req: Request) -> Response {
    member(app, id, Act::Destroy, req).await
}

async fn member(app: AppState, raw: String, act: Act, req: Request) -> Response {
    api::serve_json(app, req, move |call| async move {
        let me = match me(&call)? {
            Ok(id) => id,
            Err(res) => return Ok(res),
        };
        let pool = call.ctx.app.db.default_pool();
        // `find_bookmark`: `find_by(id: params[:id], user_id:)`, else `head :not_found`
        let id = api::find::where_id(&raw);
        if id.is_some_and(|id| id >= canvas_core::id::IDS_PER_SHARD) {
            return Err(Fallback("bookmark global id"));
        }
        let Some(row) = (match id {
            Some(id) => rows::bookmark(pool, id, me).await.map_err(db_err)?,
            None => None,
        }) else {
            return Ok(head_not_found());
        };
        match act {
            Act::Show => Ok(call.json(as_json(&row)?)),
            Act::Update => update_row(&call, row).await,
            Act::Destroy => destroy_row(&call, row).await,
        }
    })
    .await
}

async fn update_row(call: &Call, row: Bookmark) -> Result<Response, Fallback> {
    let pool = call.ctx.app.db.default_pool();
    let fields = Fields::read(call)?;
    if fields.json.is_none() {
        data(&row)?;
    }
    let json = fields.json.as_ref().map(|j| j.as_deref());
    let row = rows::update_bookmark(pool, &row, fields.name.as_deref(), fields.url.as_deref(), json, fields.position)
        .await
        .map_err(db_err)?;
    Ok(call.json(as_json(&row).map_err(Fallback::after_write)?))
}

async fn destroy_row(call: &Call, row: Bookmark) -> Result<Response, Fallback> {
    let pool = call.ctx.app.db.default_pool();
    let body = as_json(&row)?;
    rows::destroy_bookmark(pool, &row).await.map_err(db_err)?;
    Ok(call.json(body))
}

/// The global `require_user`, which runs before the controller's
/// `around_action`.
fn me(call: &Call) -> Result<Result<i64, Response>, Fallback> {
    if let Some(res) = crate::routes::sis_jobs::require_user(call)? {
        return Ok(Err(res));
    }
    call.ctx.user_id().map(Ok).ok_or(Fallback("bookmarks without a user id"))
}

/// `head :not_found`.
fn head_not_found() -> Response {
    let mut res = StatusCode::NOT_FOUND.into_response();
    res.headers_mut().insert(header::CONTENT_TYPE, HeaderValue::from_static("text/html"));
    res
}

/// `valid_params` and `params[:position]`.
struct Fields {
    name: Option<String>,
    url: Option<String>,
    /// `Some` when `data=` runs: the `json` column it writes.
    json: Option<Option<String>>,
    position: Option<i32>,
}

impl Fields {
    fn read(call: &Call) -> Result<Fields, Fallback> {
        let position = match call.params.value("position") {
            None | Some(Param::Null | Param::Bool(false)) => None,
            Some(Param::Str(s)) => Some(api::paginate::ruby_to_i(s)),
            Some(Param::Num(n)) => Some(n.parse::<i64>().map_err(|_| Fallback("bookmark position not an integer"))?),
            // `true.to_i`, `[].to_i`: NoMethodError after the save
            Some(_) => return Err(Fallback("bookmark position without to_i")),
        };
        let position = position
            .map(|p| i32::try_from(p).map_err(|_| Fallback("bookmark position past int")))
            .transpose()?;
        Ok(Fields {
            name: scalar(call.params.value("name"))?,
            url: scalar(call.params.value("url"))?,
            json: match call.params.value("data") {
                // `hash_filter` skips a falsy value
                None | Some(Param::Null | Param::Bool(false)) => None,
                Some(p) => Some(Some(data_json(p)?)),
            },
            position,
        })
    }
}

/// A permitted scalar as a string column casts it; a list or hash isn't
/// permitted, so the attribute isn't assigned.
fn scalar(p: Option<&Param>) -> Result<Option<String>, Fallback> {
    Ok(match p {
        None | Some(Param::Null | Param::Bool(false) | Param::List(_) | Param::Hash(_)) => None,
        Some(Param::Str(s)) => Some(s.clone()),
        Some(Param::Bool(true)) => Some("t".to_owned()),
        Some(Param::Num(n)) if n.parse::<i64>().is_ok() => Some(n.clone()),
        Some(Param::Num(_)) => return Err(Fallback("bookmark field is a float")),
    })
}

/// `data.to_json` (ActiveSupport's encoder) of the permitted value.
fn data_json(p: &Param) -> Result<String, Fallback> {
    let v = p.to_json();
    if has_float(&v) {
        return Err(Fallback("bookmark data with a float"));
    }
    Ok(escape_html_entities(&v.to_string()))
}

fn has_float(v: &Value) -> bool {
    match v {
        Value::Number(n) => !(n.is_i64() || n.is_u64()),
        Value::Array(a) => a.iter().any(has_float),
        Value::Object(o) => o.values().any(has_float),
        _ => false,
    }
}

/// `data`: `JSON.parse(json)`.
fn data(row: &Bookmark) -> Result<Value, Fallback> {
    let Some(text) = &row.json else { return Ok(Value::Null) };
    let v: Value = serde_json::from_str(text).map_err(|_| Fallback("bookmark json Ruby can't parse the same"))?;
    if has_float(&v) {
        return Err(Fallback("bookmark data with a float"));
    }
    Ok(v)
}

/// `Bookmark#as_json`: the columns but `json` and `user_id`, then `data`.
fn as_json(row: &Bookmark) -> Result<Value, Fallback> {
    Ok(json!({
        "id": row.id,
        "name": row.name,
        "url": row.url,
        "position": row.position,
        "data": data(row)?,
    }))
}
