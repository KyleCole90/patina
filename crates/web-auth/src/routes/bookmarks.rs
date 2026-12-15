//! `Bookmarks::BookmarksController` (`/api/v1/users/self/bookmarks`): a
//! user's own bookmarks, ordered by acts_as_list's `position`.

use axum::Router;
use axum::extract::{Path, Request, State};
use axum::http::{HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use canvas_db::misc_rows::{self as rows, Bookmark};
use serde_json::{Map, Value, json};

use super::ported;
use crate::AppState;
use crate::api::json::escape_html_entities;
use crate::api::raised::{db_err, int4, param_to_i};
use crate::api::{self, ApiError, Call, Fallback, Page, Param};

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/api/v1/users/self/bookmarks", ported(get(index).post(create)))
        .route("/api/v1/users/self/bookmarks/", ported(get(index).post(create)))
        .route("/api/v1/users/self/bookmarks/{id}", ported(get(show).put(update).delete(destroy)))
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
        let items = page
            .slice(&all)
            .iter()
            .map(|r| as_json(r, &[], false))
            .collect::<Result<Vec<_>, _>>()?;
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
        let fields = Fields::read(&call);
        let pool = call.ctx.app.db.default_pool();
        let name = fields.name.as_ref().and_then(|o| o.as_deref());
        let url = fields.url.as_ref().and_then(|o| o.as_deref());
        let json = fields.json.as_ref().and_then(|o| o.as_deref());
        let mut row = rows::create_bookmark(pool, me, name, url, json).await.map_err(db_err)?;
        if let Some(pos_param) = position_param(&call) {
            let p = param_to_i(pos_param).and_then(int4).map_err(Fallback::after_write)?;
            row = rows::bookmark_insert_at(pool, &row, p).await.map_err(db_err)?;
        }
        Ok(call.json(as_json(&row, &[], true)?))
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
        let id = match api::find::where_id(&raw) {
            Some(id) if id >= canvas_core::id::IDS_PER_SHARD => {
                let default_shard = canvas_db::default_shard_id(pool).await.map_err(db_err)?;
                let shard = id / canvas_core::id::IDS_PER_SHARD;
                let local = id % canvas_core::id::IDS_PER_SHARD;
                (shard == default_shard && local > 0).then_some(local)
            }
            other => other,
        };
        let Some(row) = (match id {
            Some(id) => rows::bookmark(pool, id, me).await.map_err(db_err)?,
            None => None,
        }) else {
            return Ok(head_not_found());
        };
        match act {
            Act::Show => Ok(call.json(as_json(&row, &[], false)?)),
            Act::Update => update_row(&call, row).await,
            Act::Destroy => destroy_row(&call, row).await,
        }
    })
    .await
}

async fn update_row(call: &Call, row: Bookmark) -> Result<Response, Fallback> {
    let pool = call.ctx.app.db.default_pool();
    let fields = Fields::read(call);
    let name = fields.name.as_ref().map(|o| o.as_deref());
    let url = fields.url.as_ref().map(|o| o.as_deref());
    let json = fields.json.as_ref().map(|o| o.as_deref());
    let mut row = rows::update_bookmark(pool, &row, name, url, json).await.map_err(db_err)?;
    if let Some(pos_param) = position_param(call) {
        let p = param_to_i(pos_param).and_then(int4).map_err(Fallback::after_write)?;
        row = rows::bookmark_insert_at(pool, &row, p).await.map_err(db_err)?;
    }
    // ActiveRecord moves attributes written in `permit(:name, :url)` order ahead of `id`.
    let mut written: Vec<&'static str> = Vec::new();
    if fields.name.is_some() {
        written.push("name");
    }
    if fields.url.is_some() {
        written.push("url");
    }
    Ok(call.json(as_json(&row, &written, true)?))
}

async fn destroy_row(call: &Call, row: Bookmark) -> Result<Response, Fallback> {
    let pool = call.ctx.app.db.default_pool();
    rows::destroy_bookmark(pool, &row).await.map_err(db_err)?;
    Ok(call.json(as_json(&row, &[], true)?))
}

/// The global `require_user`, which runs before the controller's `around_action`.
fn me(call: &Call) -> Result<Result<i64, Response>, Fallback> {
    if let Some(res) = crate::routes::sis_jobs::require_user(call)? {
        return Ok(Err(res));
    }
    Ok(Ok(call.ctx.user_id().expect("require_user ensured login")))
}

/// `head :not_found`.
fn head_not_found() -> Response {
    let mut res = StatusCode::NOT_FOUND.into_response();
    res.headers_mut().insert(header::CONTENT_TYPE, HeaderValue::from_static("text/html"));
    res
}

/// `params[:position]` when `params[:position].present?` (falsy nil/false/"" skipped).
fn position_param(call: &Call) -> Option<&Param> {
    match call.params.value("position") {
        None | Some(Param::Null | Param::Bool(false)) => None,
        Some(Param::Str(s)) if s.trim().is_empty() => None,
        Some(p) => Some(p),
    }
}

/// `valid_params`: `params.permit(:name, :url, data: strong_anything)`.
struct Fields {
    /// `None`: omitted/unpermitted; `Some(None)`: explicit null; `Some(Some(s))`: value.
    name: Option<Option<String>>,
    url: Option<Option<String>>,
    /// `Some` when `data=` runs: the `json` column it writes.
    json: Option<Option<String>>,
}

impl Fields {
    fn read(call: &Call) -> Fields {
        Fields {
            name: scalar(call.params.value("name")),
            url: scalar(call.params.value("url")),
            json: match call.params.value("data") {
                // `hash_filter` skips a falsy value
                None | Some(Param::Null | Param::Bool(false)) => None,
                Some(p) => Some(Some(escape_html_entities(&p.to_json().to_string()))),
            },
        }
    }
}

/// A permitted scalar as a string column casts it; a list or hash isn't
/// permitted, so the attribute isn't assigned.
fn scalar(p: Option<&Param>) -> Option<Option<String>> {
    match p {
        None | Some(Param::List(_) | Param::Hash(_)) => None,
        Some(Param::Null) => Some(None),
        Some(Param::Bool(false)) => Some(Some("f".to_owned())),
        Some(Param::Bool(true)) => Some(Some("t".to_owned())),
        Some(Param::Str(s)) => Some(Some(s.clone())),
        Some(Param::Num(n)) => Some(Some(n.clone())),
    }
}

/// `data`: `JSON.parse(json)`.
fn data(row: &Bookmark, after_write: bool) -> Result<Value, Fallback> {
    let Some(text) = &row.json else { return Ok(Value::Null) };
    serde_json::from_str(text).map_err(|e| {
        let err = crate::after_write::RubyError {
            class: "JSON::ParserError",
            message: format!("unexpected token at '{text}': {e}"),
        };
        if after_write {
            Fallback::after_write(err)
        } else {
            crate::api::raised::before_write(err)
        }
    })
}

/// `Bookmark#as_json`: the columns but `json` and `user_id`, then `data`.
/// `first` names attributes moved to the front by ActiveRecord's `assign_attributes`.
fn as_json(row: &Bookmark, first: &[&str], after_write: bool) -> Result<Value, Fallback> {
    let parsed_data = data(row, after_write)?;
    let mut m = Map::new();
    let mut push = |k: &str| {
        if m.contains_key(k) {
            return;
        }
        let v = match k {
            "id" => json!(row.id),
            "name" => json!(row.name),
            "url" => json!(row.url),
            "position" => json!(row.position),
            "data" => parsed_data.clone(),
            _ => return,
        };
        m.insert(k.to_owned(), v);
    };
    for k in first {
        push(k);
    }
    for k in ["id", "name", "url", "position", "data"] {
        push(k);
    }
    Ok(Value::Object(m))
}
