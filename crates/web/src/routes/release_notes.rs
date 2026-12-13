//! `ReleaseNotesController` (7 remaining routes; `latest` & `unread_count` are in `routes/chrome.rs`):
//! - `GET /accounts/{account_id}/release_notes` (`manage`)
//! - `GET /api/v1/release_notes` (`index`)
//! - `POST /api/v1/release_notes` (`create`)
//! - `PUT /api/v1/release_notes/{id}` (`update`)
//! - `DELETE /api/v1/release_notes/{id}` (`destroy`)
//! - `PUT /api/v1/release_notes/{id}/published` (`publish`)
//! - `DELETE /api/v1/release_notes/{id}/published` (`unpublish`)

use axum::Router;
use axum::extract::{Path, Request, State};
use axum::response::Response;
use axum::routing::{get, put};
use chrono::{Datelike, NaiveDateTime, Timelike};
use canvas_core::yaml::Value as YVal;
use serde_json::{Map, Value, json};

use crate::AppState;
use crate::api::{self, Call, Fallback, Params};
use crate::dynamodb::Rb;
use crate::release_note::{self, Note, Table};
use crate::page::error_pages::ErrorAt;
use crate::page::{self, AccountShell, Crumb, Page, Req, Shell};
use crate::routes::ported;
use crate::routes::sis_jobs::{require_site_admin_permission, strip_json};

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/accounts/{account_id}/release_notes", ported(get(manage)))
        .route("/api/v1/release_notes", ported(get(index).post(create)))
        .route("/api/v1/release_notes.json", ported(get(index).post(create)))
        .route("/api/v1/release_notes/{id}", ported(put(update).delete(destroy)))
        .route(
            "/api/v1/release_notes/{id}/published",
            ported(put(publish).delete(unpublish)),
        )
}

async fn manage(
    State(app): State<AppState>,
    Path(account_id): Path<String>,
    req: Request,
) -> Response {
    let headers = req.headers().clone();
    crate::routes::auth::login_redirect::serve_user(app, req, move |req| {
        manage_page(req, account_id, headers)
    })
    .await
}

async fn manage_page(mut req: Req, account_id_raw: String, headers: axum::http::HeaderMap) -> Result<Response, Fallback> {
    let pool = req.ctx.app.db.default_pool();
    // `get_context` (`api_find(Account.active, ...)`) runs before the permission check
    let found = match crate::api::find::account_id(&req.ctx, &account_id_raw).await? {
        Some(id) => canvas_db::accounts_rows::find_account(pool, id).await?.filter(|a| a.workflow_state != "deleted"),
        None => None,
    };
    let account_id = found.ok_or_else(|| Fallback::not_found_at(ErrorAt::default()))?.id;
    req.ctx.localized = true;
    let shell = Shell::load(&req).await?;
    let l = shell.locale.as_str();
    // `require_site_admin_with_permission` runs even when the requested
    // account is not Site Admin. Only authorized users reach the 404.
    let account_shell = AccountShell::load_site_admin(&req, &shell, &["manage_release_notes"]).await?;
    if !account_shell.can("manage_release_notes") {
        return super::registration::plugins::permission_denied_redirect(&req.ctx, &req.base_url(), l);
    }
    if account_id != shell.site_admin {
        let account = AccountShell::load_any_root(&req, &shell, account_id, &[]).await?;
        let page = account.page(Page { skip_translation_preload: true, ..Page::default() });
        return page::error_pages::not_found_in_context(&req, &shell, &headers, page).await;
    }

    let langs = allowed_langs(pool).await?;
    let envs = allowed_envs(&req.ctx).await?;

    let mut env = Map::new();
    env.insert("release_notes_langs".into(), json!(langs));
    env.insert("release_notes_envs".into(), json!(envs));

    let page = account_shell.page(Page {
        title: Some(crate::i18n::t_inferred(l, "Canvas Release Notes", &[])),
        active_tab: Some("release_notes".into()),
        crumbs: vec![Crumb::text(crate::i18n::t_inferred(l, "Release Notes", &[]))],
        env,
        content: String::new(),
        ..Page::default()
    });
    page::render(&req, &shell, page).await
}

/// `require_site_admin_with_permission(:manage_release_notes)`, then the table.
async fn gate_api(call: &Call) -> Result<Result<Table, Response>, Fallback> {
    if let Some(res) = require_site_admin_permission(call, "manage_release_notes").await? {
        return Ok(Err(res));
    }
    Ok(Ok(Table::load(&call.ctx).await?))
}

macro_rules! table {
    ($call:expr) => {
        match gate_api(&$call).await? {
            Ok(t) => t,
            Err(res) => return Ok(res),
        }
    };
}

/// `Setting.get("release_notes_langs", ...)`.
async fn allowed_langs(pool: &canvas_db::PgPool) -> Result<Vec<String>, Fallback> {
    Ok(split(canvas_db::settings::get(pool, "release_notes_langs").await?.unwrap_or_else(|| "en,es,pt,fr-CA,no,nl,sv,zh".into())))
}

/// `Setting.get("release_notes_envs", Rails.env.production? ? "beta,production" : Rails.env)`.
async fn allowed_envs(ctx: &crate::ctx::Ctx) -> Result<Vec<String>, Fallback> {
    let env = crate::dynamic_settings::rails_env(ctx.app.test_mode);
    let default = if env == "production" { "beta,production".to_string() } else { env };
    Ok(split(canvas_db::settings::get(ctx.app.db.default_pool(), "release_notes_envs").await?.unwrap_or(default)))
}

/// `String#split(",")` (trailing empty fields dropped).
fn split(s: String) -> Vec<String> {
    let mut v: Vec<String> = s.split(',').map(str::to_string).collect();
    while v.last().is_some_and(String::is_empty) {
        v.pop();
    }
    v
}

/// `include_langs?`: `!!params[:includes]&.include?("langs")`.
fn include_langs(params: &Params) -> Result<bool, Fallback> {
    use crate::api::params::Param;
    Ok(match params.value("includes") {
        None | Some(Param::Null) => false,
        Some(Param::Str(s)) => s.contains("langs"),
        Some(Param::List(l)) => l.iter().any(|p| *p == Param::Str("langs".into())),
        Some(Param::Hash(h)) => h.contains_key("langs"),
        Some(p @ (Param::Num(_) | Param::Bool(_))) => {
            let who = match p {
                Param::Bool(b) => b.to_string(),
                _ => format!("an instance of {}", p.ruby_class()),
            };
            return Err(Fallback::raised("NoMethodError", format!("undefined method 'include?' for {who}")));
        }
    })
}

async fn index(State(app): State<AppState>, req: Request) -> Response {
    api::serve(app, req, |call| async move {
        let t = table!(call);
        let include = include_langs(&call.params)?;
        let per_page = call
            .params
            .get("per_page")
            .map_or(crate::api::paginate::PER_PAGE, crate::api::paginate::ruby_to_i)
            .clamp(1, crate::api::paginate::MAX_PER_PAGE);
        // `page_to_bookmark`: a `bookmark:` token that decodes to a String
        // (`Bookmarker.validate`); a page number past 1 is `InvalidPage`
        let raw = call.params.get("page");
        if raw.is_some_and(crate::api::paginate::bookmark_page_invalid) {
            return Ok(call.error(crate::api::paginate::invalid_page()));
        }
        let after = raw
            .and_then(|p| p.strip_prefix("bookmark:"))
            .and_then(crate::api::paginate::json_token_decode)
            .and_then(|v| v.as_str().map(str::to_string));
        let (notes, more) = release_note::page(&t, after.as_deref(), per_page, include).await?;
        let next = if more { notes.last().map(release_note::bookmark_for) } else { None };
        let base = format!("{}/api/v1/release_notes", call.origin);
        let token = |b: String| format!("bookmark:{}", crate::api::paginate::json_token_encode(&Value::String(b)));
        let link = crate::api::paginate::bookmark_link_header(&call.params, &base, per_page, after.map(token).as_deref(), next.map(token).as_deref());
        Ok(api::with_link(call.json(Value::Array(notes.iter().map(|n| n.to_json(include)).collect())), &link))
    })
    .await
}

/// `upsert_params`: `params.permit(:published, target_roles: [],
/// langs: allowed_langs.index_with { %w[title description url] },
/// show_ats: allowed_envs)`, as `upsert` reads it.
struct Upsert {
    published: Option<Rb>,
    target_roles: Option<Rb>,
    /// `upsert_params[:show_ats]&.each { |env, time| }`: an env key (or a
    /// hash, for an array of hashes) and its time.
    show_ats: Vec<(Rb, Rb)>,
    langs: Vec<(Rb, Rb)>,
}

fn scalar(p: &crate::api::params::Param) -> bool {
    use crate::api::params::Param;
    !matches!(p, Param::List(_) | Param::Hash(_))
}

/// `params[key].permit(*keys)` for a hash; for an array of hashes, each one's.
fn permit_scalars(p: &crate::api::params::Param, keys: &[String]) -> Option<Rb> {
    use crate::api::params::Param;
    let one = |h: &indexmap::IndexMap<String, Param>| {
        Rb::Map(
            keys.iter()
                .filter_map(|k| h.get(k).filter(|v| scalar(v)).map(|v| (k.clone(), Rb::from_param(v))))
                .collect(),
        )
    };
    match p {
        Param::Hash(h) => Some(one(h)),
        Param::List(l) if l.iter().all(|e| matches!(e, Param::Hash(_))) => {
            Some(Rb::List(l.iter().filter_map(|e| if let Param::Hash(h) = e { Some(one(h)) } else { None }).collect()))
        }
        _ => None,
    }
}

impl Upsert {
    fn parse(params: &Params, langs: &[String], envs: &[String]) -> Upsert {
        use crate::api::params::Param;
        let truthy = |p: &&Param| !matches!(p, Param::Null | Param::Bool(false));
        let published = params.value("published").filter(|p| scalar(p)).map(Rb::from_param);
        let target_roles = params.value("target_roles").filter(truthy).and_then(|p| match p {
            Param::List(l) if l.iter().all(scalar) => Some(Rb::from_param(p)),
            _ => None,
        });
        let pairs = |r: Option<Rb>| match r {
            Some(Rb::Map(m)) => m.into_iter().map(|(k, v)| (Rb::Str(k), v)).collect(),
            Some(Rb::List(l)) => l.into_iter().map(|e| (e, Rb::Nil)).collect(),
            _ => Vec::new(),
        };
        let show_ats = pairs(params.value("show_ats").filter(truthy).and_then(|p| permit_scalars(p, envs)));
        // each lang's value is permitted with %w[title description url]
        let fields = ["title".to_string(), "description".to_string(), "url".to_string()];
        let langs = params.value("langs").filter(truthy).and_then(|p| {
            let lang_value = |h: &indexmap::IndexMap<String, Param>| {
                Rb::Map(
                    langs
                        .iter()
                        .filter_map(|l| h.get(l).filter(truthy).and_then(|v| permit_scalars(v, &fields)).map(|v| (l.clone(), v)))
                        .collect(),
                )
            };
            match p {
                Param::Hash(h) => Some(lang_value(h)),
                Param::List(l) if l.iter().all(|e| matches!(e, Param::Hash(_))) => {
                    Some(Rb::List(l.iter().filter_map(|e| if let Param::Hash(h) = e { Some(lang_value(h)) } else { None }).collect()))
                }
                _ => None,
            }
        });
        Upsert { published, target_roles, show_ats, langs: pairs(langs) }
    }
}

/// `upsert(note)`.
async fn upsert(call: &Call, t: &Table, mut note: Note) -> Result<Response, Fallback> {
    let pool = call.ctx.app.db.default_pool();
    let p = Upsert::parse(&call.params, &allowed_langs(pool).await?, &allowed_envs(&call.ctx).await?);
    if let Some(roles) = p.target_roles {
        note.target_roles = roles;
    }
    let now = call.ctx.clock.now_naive();
    for (env, time) in &p.show_ats {
        let time = release_note::time_parse(time, now)?;
        note.set_show_at(&env.to_s(), time);
    }
    if let Some(published) = p.published {
        note.published = published;
    }
    for (lang, data) in p.langs {
        note.set_lang(lang, data);
    }
    note.save(t).await?;
    Ok(call.json(note.to_json(true)))
}

async fn create(State(app): State<AppState>, req: Request) -> Response {
    api::serve_json(app, req, |call| async move {
        let t = table!(call);
        upsert(&call, &t, Note::new()).await
    })
    .await
}

async fn found(t: &Table, id: &str, include_langs: bool) -> Result<Note, Fallback> {
    release_note::find(t, strip_json(id), include_langs).await?.ok_or(Fallback::NOT_FOUND)
}

async fn update(State(app): State<AppState>, Path(id): Path<String>, req: Request) -> Response {
    api::serve_json(app, req, |call| async move {
        let t = table!(call);
        let note = found(&t, &id, true).await?;
        upsert(&call, &t, note).await
    })
    .await
}

async fn destroy(State(app): State<AppState>, Path(id): Path<String>, req: Request) -> Response {
    api::serve(app, req, |call| async move {
        let t = table!(call);
        found(&t, &id, true).await?.delete(&t).await?;
        Ok(call.json(json!({ "status": "ok" })))
    })
    .await
}

/// `publish` / `unpublish`: no template, so `head :no_content`.
async fn set_published(call: &Call, id: &str, published: bool) -> Result<Response, Fallback> {
    let t = table!(*call);
    let mut note = found(&t, id, false).await?;
    note.published = Rb::Bool(published);
    note.save(&t).await?;
    Ok(crate::routes::discussions::no_content())
}

async fn publish(State(app): State<AppState>, Path(id): Path<String>, req: Request) -> Response {
    api::serve_json(app, req, |call| async move { set_published(&call, &id, true).await }).await
}

async fn unpublish(State(app): State<AppState>, Path(id): Path<String>, req: Request) -> Response {
    api::serve(app, req, |call| async move { set_published(&call, &id, false).await }).await
}

// ---- latest / unread_count (called from chrome.rs) ----

/// `last_seen_release_note`: `preferences[:last_seen_release_note] ||
/// Time.zone.at(0)`, or the class of a stored value `>` can't compare.
enum LastSeen {
    At(NaiveDateTime),
    Other(&'static str),
}

impl LastSeen {
    /// `time > last_seen_release_note`.
    fn before(&self, time: NaiveDateTime) -> Result<bool, Fallback> {
        match self {
            LastSeen::At(t) => Ok(time > *t),
            LastSeen::Other(class) => Err(Fallback::raised("ArgumentError", format!("comparison of Time with {class} failed"))),
        }
    }
}

/// The user's `preferences` (`serialize :preferences, type: Hash`) and
/// whether it is a HashWithIndifferentAccess.
async fn preferences(pool: &canvas_db::PgPool, user_id: i64) -> Result<(Vec<(YVal, YVal)>, bool), Fallback> {
    let raw = canvas_db::accounts_ext_rows::user_preferences_yaml(pool, user_id).await?;
    Ok(match raw {
        Some(s) if !s.trim().is_empty() => match crate::api::raised::yaml(&s)? {
            YVal::Hash(h) => (h, false),
            YVal::HashWithIndifferentAccess(h) => (h, true),
            _ => (Vec::new(), false),
        },
        _ => (Vec::new(), false),
    })
}

fn is_last_seen_key(k: &YVal, indifferent: bool) -> bool {
    match k {
        YVal::Symbol(s) => !indifferent && s == "last_seen_release_note",
        YVal::Str(s) => indifferent && s == "last_seen_release_note",
        _ => false,
    }
}

fn last_seen(prefs: &[(YVal, YVal)], indifferent: bool) -> LastSeen {
    let v = prefs.iter().find(|(k, _)| is_last_seen_key(k, indifferent)).map(|(_, v)| v);
    match v {
        None | Some(YVal::Nil | YVal::Bool(false)) => LastSeen::At(NaiveDateTime::default()),
        Some(YVal::Time(t)) => {
            let local = chrono::NaiveDate::from_ymd_opt(t.year, t.month.into(), t.day.into())
                .and_then(|d| d.and_hms_nano_opt(t.hour.into(), t.min.into(), t.sec.into(), t.nsec))
                .unwrap_or_default();
            LastSeen::At(local - chrono::Duration::seconds(t.utc_offset.into()))
        }
        Some(YVal::Bool(true)) => LastSeen::Other("TrueClass"),
        Some(YVal::Int(_)) => LastSeen::Other("Integer"),
        Some(YVal::Float(_)) => LastSeen::Other("Float"),
        Some(YVal::BigDecimal(_)) => LastSeen::Other("BigDecimal"),
        Some(YVal::Str(_) | YVal::Binary(_)) => LastSeen::Other("String"),
        Some(YVal::Symbol(_)) => LastSeen::Other("Symbol"),
        Some(YVal::Date(_)) => LastSeen::Other("Date"),
        Some(YVal::DateTime(_)) => LastSeen::Other("DateTime"),
        Some(YVal::Array(_)) => LastSeen::Other("Array"),
        Some(YVal::Hash(_)) => LastSeen::Other("Hash"),
        Some(YVal::HashWithIndifferentAccess(_)) => LastSeen::Other("ActiveSupport::HashWithIndifferentAccess"),
        Some(YVal::Object { .. }) => LastSeen::Other("Object"),
    }
}

/// `release_notes_for_user` with `release_note_env` (`Canvas.environment.downcase`).
async fn for_user(call: &Call, user_id: i64) -> Result<(Vec<(Note, Rb)>, String), Fallback> {
    let env = crate::dynamic_settings::rails_env(call.ctx.app.test_mode).to_lowercase();
    if !release_note::enabled(&call.ctx).await {
        return Ok((Vec::new(), env));
    }
    let pool = call.ctx.app.db.default_pool();
    let site_admin = canvas_db::accounts::special(pool, "site_admin").await?.map(|a| a.id);
    let roles = crate::routes::chrome::user_roles(pool, user_id, call.ctx.domain_root_account.id, site_admin).await?;
    // `release_note_lang`: the first of `I18n.fallbacks[I18n.locale]` that's allowed
    let locale = crate::api::locale::infer(&call.ctx, crate::api::locale::Context::None).await?;
    let allowed = allowed_langs(pool).await?;
    let lang = crate::i18n::fallbacks(&locale).into_iter().find(|l| allowed.contains(l));
    let t = Table::load(&call.ctx).await?;
    Ok((release_note::for_user(&t, &env, &roles, lang.as_deref()).await?, env))
}

/// `ReleaseNotesController#latest`.
pub(crate) async fn latest(call: &Call, user_id: i64) -> Result<Response, Fallback> {
    let (notes, env) = for_user(call, user_id).await?;
    if notes.is_empty() {
        return Ok(call.json(json!([])));
    }
    let pool = call.ctx.app.db.default_pool();
    let (mut prefs, indifferent) = preferences(pool, user_id).await?;
    let seen = last_seen(&prefs, indifferent);
    let mut out = Vec::with_capacity(notes.len());
    let mut first = None;
    for (n, text) in &notes {
        let date = n.show_at(&env).ok_or_else(|| crate::page::error_pages::rust_bug("note without its env's show_at".into()))?;
        first.get_or_insert(date);
        out.push(json!({
            "id": n.id.to_json(),
            "title": release_note::dig(text, "title")?.to_json(),
            "description": release_note::dig(text, "description")?.to_json(),
            "url": release_note::dig(text, "url")?.to_json(),
            "date": release_note::iso(date),
            "new": seen.before(date)?,
        }));
    }
    if let Some(date) = first
        && seen.before(date)?
    {
        let key = if indifferent { YVal::Str("last_seen_release_note".into()) } else { YVal::Symbol("last_seen_release_note".into()) };
        let time = YVal::Time(canvas_core::yaml::Time {
            year: date.year(),
            month: date.month() as u8,
            day: date.day() as u8,
            hour: date.hour() as u8,
            min: date.minute() as u8,
            sec: date.second() as u8,
            nsec: date.nanosecond(),
            utc: true,
            utc_offset: 0,
        });
        match prefs.iter_mut().find(|(k, _)| is_last_seen_key(k, indifferent)) {
            Some(slot) => slot.1 = time,
            None => prefs.push((key, time)),
        }
        let dumped = canvas_core::yaml::encode(&if indifferent { YVal::HashWithIndifferentAccess(prefs) } else { YVal::Hash(prefs) });
        // write-safety: the last statement; Rails' rerun finds the note seen
        if !canvas_db::users::set_preferences(pool, user_id, &dumped, call.ctx.clock.now_naive()).await? {
            return Err(Fallback("User#save with callbacks"));
        }
    }
    Ok(call.json(Value::Array(out)))
}

/// `ReleaseNotesController#unread_count`.
pub(crate) async fn unread_count(call: &Call, user_id: i64) -> Result<Response, Fallback> {
    let (notes, env) = for_user(call, user_id).await?;
    if notes.is_empty() {
        return Ok(call.json(json!({ "unread_count": 0 })));
    }
    let (prefs, indifferent) = preferences(call.ctx.app.db.default_pool(), user_id).await?;
    let seen = last_seen(&prefs, indifferent);
    let mut count = 0;
    for (n, _) in &notes {
        let date = n.show_at(&env).ok_or_else(|| crate::page::error_pages::rust_bug("note without its env's show_at".into()))?;
        count += usize::from(seen.before(date)?);
    }
    Ok(call.json(json!({ "unread_count": count })))
}
