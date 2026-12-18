//! `ContextController#undelete_index` and `#undelete_item` for courses and groups:
//! - `GET  /courses/:course_id/undelete`
//! - `GET  /groups/:group_id/undelete`
//! - `POST /courses/:course_id/undelete/:asset_string`
//! - `POST /groups/:group_id/undelete/:asset_string`

pub use canvas_web_core::routes::context_pages::undelete::*;
use axum::extract::{Path, Request, State};
use axum::http::HeaderMap;
use axum::response::Response;
use canvas_db::undelete_rows::{self as udb, DeletedItemRow};
use canvas_policy::enrollment_facts::GroupScope;
use canvas_policy::ids::{CourseId, UserId};
use chrono::NaiveDateTime;
use serde_json::{Value, json};

use crate::AppState;
use crate::api::{self, ApiError, Call, Fallback};
use crate::page::error_pages::ErrorAt;
use crate::page::{self, CourseShell, GroupShell, Page, Req, Shell};
use crate::redirect::html_escape;
use crate::routes::auth::login_redirect::no_cache;
use crate::routes::courses::{Perm, accept_language, english, unauthorized};

fn is_xhr(req: &Request) -> bool {
    req.headers()
        .get("x-requested-with")
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| v.eq_ignore_ascii_case("xmlhttprequest"))
}

fn wants_json(req: &Request) -> bool {
    req.uri().path().ends_with(".json")
        || crate::api::format::negotiated_accept(req.headers()).is_some_and(|a| a.contains("application/json"))
        || is_xhr(req)
}

pub async fn course_undelete_index(
    State(app): State<AppState>,
    Path(course_id): Path<String>,
    req: Request,
) -> Response {
    let headers = req.headers().clone();
    page::serve(app, req, move |req| {
        course_undelete_page(req, course_id, headers)
    })
    .await
}

pub async fn group_undelete_index(
    State(app): State<AppState>,
    Path(group_id): Path<String>,
    req: Request,
) -> Response {
    let headers = req.headers().clone();
    page::serve(app, req, move |req| {
        group_undelete_page(req, group_id, headers)
    })
    .await
}

/// `HtmlTextHelper.strip_and_truncate(text, max_length: 200)`: `strip_tags`
/// (tags out, `&#NN;` decoded, other entities dropped), then
/// `CanvasTextHelper.truncate_text`.
fn strip_and_truncate(l: &str, text: &str) -> String {
    use std::sync::LazyLock;
    static TAG: LazyLock<regex::Regex> = LazyLock::new(|| regex::Regex::new(r"</?[^<>\n]*>?").expect("tag regex"));
    static NUM: LazyLock<regex::Regex> = LazyLock::new(|| regex::Regex::new(r"&#[0-9]+;").expect("numeric entity regex"));
    static NAMED: LazyLock<regex::Regex> = LazyLock::new(|| regex::Regex::new(r"&[A-Za-z0-9_]+;").expect("entity regex"));
    let text = TAG.replace_all(text, "");
    // `m[2..].to_i.chr(text.encoding)`, "" on a `RangeError`
    let text = NUM.replace_all(&text, |c: &regex::Captures| {
        let n = &c[0][2..c[0].len() - 1];
        n.parse::<u32>().ok().and_then(char::from_u32).map(String::from).unwrap_or_default()
    });
    let text = NAMED.replace_all(&text, "");
    const MAX: usize = 200;
    if text.chars().count() <= MAX {
        return text.into_owned();
    }
    let ellipsis = crate::i18n::t(l, "lib.text_helper.ellipsis", "...", &[]);
    let keep = MAX.saturating_sub(ellipsis.chars().count());
    if keep == 0 {
        return ellipsis;
    }
    text.chars().take(keep).collect::<String>() + &ellipsis
}

fn render_undelete_html(
    l: &str,
    _base_url: &str,
    ctx_prefix: &str,
    items: &[DeletedItemRow],
    zone: &crate::routes::calendar::tz::CalTz,
    now: NaiveDateTime,
) -> Result<String, Fallback> {
    // `datetime_string` in `Time.zone`, its year against `Time.zone.today`
    let now = zone.utc_to_local(now);
    let left = crate::i18n::direction(l, "left");
    let right = crate::i18n::direction(l, "right");
    let heading = html_escape(&crate::i18n::t(
        l,
        "context.undelete_index.headings.restore__items",
        "Restore Deleted Items",
        &[],
    ));
    let help = html_escape(&crate::i18n::t(
        l,
        "context.undelete_index.help.restore_items",
        "Keep in mind that some items may have lost some of their associated data when they were deleted.  Make sure you confirm the results of any restores you perform.",
        &[],
    ));
    let mut out = format!(
        r#"
<style>
#deleted_items_list {{
  max-width: 600px;
}}
#deleted_items_list li {{
  padding: 5px;
}}
#deleted_items_list li:hover {{
  background-color: #eee;
  -moz-border-radius: 5px;
}}
#deleted_items_list li .links {{
  float: {right};
}}
#deleted_items_list li .name {{
  font-weight: bold;
  font-side: 1.1em;
}}
#deleted_items_list li .type {{
  margin-{left}: 20px;
  font-style: italic;
}}
#deleted_items_list li .details {{
  font-size: 0.8em;
  margin: 5px 20px;
}}
#deleted_items_list li .dates {{
  font-size: 0.8em;
  margin: 5px 30px;
  font-style: italic;
}}
#deleted_items_list li .dates td {{
  padding-{right}: 5px;
}}

</style>

<h2>{heading}</h2>
{help}
<ul id="deleted_items_list" class="unstyled_list">
"#
    );
    let restore_lbl = html_escape(&crate::i18n::t(l, "context.deleted_item.links.restore", "restore", &[]));
    let created_lbl = html_escape(&crate::i18n::t(l, "context.deleted_item.created", "created", &[]));
    let updated_lbl = html_escape(&crate::i18n::t(l, "context.deleted_item.last_updated", "last updated", &[]));
    for item in items {
        let asset_str = format!("{}_{}", item.asset_prefix, item.id);
        let href = format!("{ctx_prefix}/undelete/{asset_str}");
        let name = match item.display_name.as_deref() {
            Some(n) => html_escape(n),
            None => format!("{}:{}", item.class_name, item.id),
        };
        let details = item.details.as_deref().map(|d| html_escape(&strip_and_truncate(l, d))).unwrap_or_default();
        let created_s = html_escape(&crate::i18n::datetime_string_event(l, zone.utc_to_local(item.created_at), now));
        let updated_s = html_escape(&crate::i18n::datetime_string_event(l, zone.utc_to_local(item.updated_at), now));
        out.push_str(&format!(
            "<li class=\"item\">\n  <div class=\"links\">\n    <a class=\"restore_link btn\" href=\"{href}\">{restore_lbl}</a>\n  </div>\n  <div class=\"name\">\n      {name}\n  </div>\n  <div class=\"type\">\n    {}\n  </div>\n  <div class=\"details\">\n      {details}\n  </div>\n  <table class=\"dates\">\n    <tr>\n      <td>{created_lbl}</td>\n      <td>{created_s}</td>\n    </tr><tr>\n      <td>{updated_lbl}</td>\n      <td>{updated_s}</td>\n    </tr>\n  </table>\n</li>\n",
            item.class_name
        ));
    }
    out.push_str("\n</ul>\n");
    Ok(out)
}

async fn course_undelete_page(
    mut req: Req,
    raw_course: String,
    headers: HeaderMap,
) -> Result<Response, Fallback> {
    req.ctx.localized = true;
    // require_user (a logged-out viewer falls back here), then require_context
    let shell = Shell::load(&req).await?;
    let cid = match crate::routes::courses::page_course_id(&req, &raw_course, &headers, None).await? {
        Ok(id) => id,
        Err(res) => return Ok(res),
    };
    let extra = &[
        "manage_course_content_add",
        "manage_course_content_edit",
        "manage_course_content_delete",
        "manage_groups_delete",
        "manage_tags_delete",
    ];
    let ctx = CourseShell::load(&req, &shell, cid, extra).await?;
    let allowed = ctx.can("manage_course_content_add")
        || ctx.can("manage_course_content_edit")
        || ctx.can("manage_course_content_delete");
    if !allowed {
        let opts = crate::routes::discussions::pages::CourseUnauthOpts {
            js_env_from_view: true,
            ..Default::default()
        };
        return crate::routes::discussions::pages::render_course_unauthorized(
            &req, &shell, ctx, &headers, opts,
        )
        .await;
    }
    let pool = req.ctx.app.db.default_pool();
    let items = udb::course_deleted_items(
        pool,
        cid,
        ctx.can("manage_groups_delete"),
        ctx.can("manage_tags_delete"),
    )
    .await?;
    let content = render_undelete_html(
        shell.locale.as_str(),
        &shell.base_url,
        &format!("/courses/{cid}"),
        &items,
        &shell.zone()?,
        req.ctx.clock.now_naive(),
    )?;
    let page = Page {
        js_env_from_view: true,
        ..ctx.page(Page {
            title: None,
            js_bundles: vec!["context_undelete_item"],
            content,
            ..Page::default()
        })
    };
    page::render(&req, &shell, page).await
}

async fn group_undelete_page(
    mut req: Req,
    raw_group: String,
    headers: HeaderMap,
) -> Result<Response, Fallback> {
    req.ctx.localized = true;
    // require_user (a logged-out viewer falls back here), then require_context
    let shell = Shell::load(&req).await?;
    let Some(gid) = crate::api::find::group_id(&req.ctx, &raw_group).await? else {
        return crate::page::error_pages::not_found_page(&req, &headers, None).await;
    };
    let extra = &[
        "manage_course_content_add",
        "manage_course_content_edit",
        "manage_course_content_delete",
    ];
    let ctx = GroupShell::load(&req, &shell, gid, extra).await?;
    let allowed = ctx.can("manage_course_content_add")
        || ctx.can("manage_course_content_edit")
        || ctx.can("manage_course_content_delete");
    if !allowed {
        let public = ctx
            .group
            .is_public
            .unwrap_or(false)
            .then(|| ctx.group.name.clone().unwrap_or_default());
        let wrap = Box::new(move |p| Page {
            js_env_from_view: true,
            ..ctx.page(p)
        });
        return crate::routes::groups_collab::pages::render_unauthorized_page(
            &req,
            &shell,
            &headers,
            wrap,
            public.as_deref(),
            None,
            true,
        )
        .await;
    }
    let pool = req.ctx.app.db.default_pool();
    let items = udb::group_deleted_items(pool, gid).await?;
    let content = render_undelete_html(
        shell.locale.as_str(),
        &shell.base_url,
        &format!("/groups/{gid}"),
        &items,
        &shell.zone()?,
        req.ctx.clock.now_naive(),
    )?;
    let page = Page {
        js_env_from_view: true,
        ..ctx.page(Page {
            title: None,
            js_bundles: vec!["context_undelete_item"],
            content,
            ..Page::default()
        })
    };
    page::render(&req, &shell, page).await
}

pub async fn course_undelete_item(
    State(app): State<AppState>,
    Path((course_id, asset_string)): Path<(String, String)>,
    req: Request,
) -> Response {
    let json_fmt = wants_json(&req);
    let xhr = is_xhr(&req);
    let lang = accept_language(&req);
    api::serve_json(app, req, move |call| {
        undelete_item_action(call, true, course_id, asset_string, json_fmt, xhr, lang)
    })
    .await
}

pub async fn group_undelete_item(
    State(app): State<AppState>,
    Path((group_id, asset_string)): Path<(String, String)>,
    req: Request,
) -> Response {
    let json_fmt = wants_json(&req);
    let xhr = is_xhr(&req);
    let lang = accept_language(&req);
    api::serve_json(app, req, move |call| {
        undelete_item_action(call, false, group_id, asset_string, json_fmt, xhr, lang)
    })
    .await
}

fn finish_web(res: Response, xhr: bool) -> Response {
    if xhr { res } else { no_cache(res) }
}

use canvas_db::undelete_rows::RecordKind;
async fn undelete_item_action(
    call: Call,
    is_course: bool,
    raw_ctx: String,
    asset_string: String,
    json_fmt: bool,
    xhr: bool,
    lang: Option<String>,
) -> Result<Response, Fallback> {
    if call.ctx.login.is_none() && !json_fmt && !xhr {
        return Err(Fallback::LOGIN_REQUIRED);
    }
    english(&call, lang.as_deref()).await?;
    let Some(login) = &call.ctx.login else {
        return Ok(call.error(ApiError::Unauthenticated));
    };
    let me = login.user.id;
    // get_context: `api_find` of the course or group
    let found = if is_course {
        crate::api::find::course_id(&call, &raw_ctx).await?
    } else {
        crate::api::find::group_id(&call.ctx, &raw_ctx).await?
    };
    // a missing context or item is the RecordNotFound HTML page, even for JSON: Rails
    let Some(ctx_id) = found else {
        return Err(Fallback::NOT_FOUND);
    };
    let at = ErrorAt::new(if is_course { "Course" } else { "Group" }, ctx_id, None);
    let pool = call.ctx.app.db.default_pool();

    // Verify context exists and check `:manage_course_content_add`
    let (can_add, can_del_gc, can_del_tags) = if is_course {
        let Some(_course) = canvas_db::groups_collab_store::find_course(pool, ctx_id).await? else {
            return Err(Fallback::NOT_FOUND);
        };
        let scope = GroupScope {
            users: vec![UserId(me)],
            courses: vec![CourseId(ctx_id)],
            ..Default::default()
        };
        let mut perm = Perm::load(&call, &scope).await?;
        perm.ask(|p| {
            let c = &p.facts.courses[&CourseId(ctx_id)];
            let u = Some(UserId(me));
            (
                p.grants(c, u, "manage_course_content_add"),
                p.grants(c, u, "manage_groups_delete"),
                p.grants(c, u, "manage_tags_delete"),
            )
        })
        .await?
    } else {
        let Some(_group) = canvas_db::groups_collab_store::find_group(pool, ctx_id).await? else {
            return Err(Fallback::NOT_FOUND);
        };
        let scope = GroupScope {
            users: vec![UserId(me)],
            groups: vec![ctx_id],
            ..Default::default()
        };
        let mut perm = Perm::load(&call, &scope).await?;
        let can_add = perm
            .ask(|p| {
                p.facts
                    .group_facts
                    .groups
                    .get(&ctx_id)
                    .is_some_and(|g| p.grants(g, Some(UserId(me)), "manage_course_content_add"))
            })
            .await?;
        (can_add, false, false)
    };

    if !can_add {
        if !json_fmt && !xhr {
            return Err(Fallback::unauthorized_at(at));
        }
        return Ok(finish_web(unauthorized(&call), xhr));
    }

    // `type.pluralize` of "" is no association: `raise "invalid type"`
    let Some((kind, raw_item_id)) = asset_string.rsplit_once('_') else {
        return Err(Fallback::raised("RuntimeError", "invalid type".into()));
    };
    let kind = match kind {
        "discussion_topic" | "all_discussion_topic" => "discussion_topic",
        "combined_group_and_differentiation_tag_categories" => "group_category",
        "rubric_associations_with_deleted" => "rubric_association",
        "assignment" | "assignment_group" | "attachment" | "collaboration" | "context_module" |
        "enrollment" | "group" | "group_category" | "quiz" | "rubric" | "rubric_association" | "wiki_page" => kind,
        _ => return Err(Fallback::raised("RuntimeError", "invalid type".into())),
    };
    if !is_course && !matches!(kind, "wiki_page" | "discussion_topic" | "collaboration" | "attachment") {
        return Err(Fallback::raised("RuntimeError", "invalid type".into()));
    }
    // `scope.association(type).reader.find(id)`
    let Some(item_id) = crate::api::find::find_id(raw_item_id)? else {
        return Err(Fallback::not_found_at(at));
    };
    let now = call.ctx.clock.now_naive();

    let zone = crate::time_parse::request_zone(&call.ctx).await?;
    let fmt_ts = |t| crate::time_parse::oj_time(&zone, t);
    let fmt_ts_opt = |t: Option<NaiveDateTime>| t.map_or(Value::Null, |dt| json!(fmt_ts(dt)));
    match (is_course, kind) {
        (true, "group_category") => {
            let Some(gc) = udb::find_group_category_any_state(pool, "Course", ctx_id, item_id).await? else {
                // the RecordNotFound HTML page, even for JSON: Rails
                return Err(Fallback::not_found_at(at));
            };
            let allowed = if gc.non_collaborative {
                can_del_tags
            } else {
                can_del_gc
            };
            if !allowed {
                if !json_fmt && !xhr {
                    return Err(Fallback::unauthorized_at(at));
                }
                return Ok(finish_web(unauthorized(&call), xhr));
            }
            if gc.deleted_at.is_none() {
                return Err(Fallback::raised("NoMethodError", "undefined method '-' for nil".into()));
            }
            let restored = udb::restore_group_category(pool, gc.id, now).await?;
            let body = json!({
                "group_category": {
                    "id": restored.id,
                    "context_id": restored.context_id,
                    "context_type": restored.context_type,
                    "name": restored.name,
                    "role": restored.role,
                    "deleted_at": fmt_ts_opt(restored.deleted_at),
                    "self_signup": restored.self_signup,
                    "group_limit": restored.group_limit,
                    "auto_leader": restored.auto_leader,
                    "created_at": fmt_ts(restored.created_at),
                    "updated_at": fmt_ts(restored.updated_at),
                    "sis_source_id": restored.sis_source_id,
                    "root_account_id": restored.root_account_id,
                    "sis_batch_id": restored.sis_batch_id,
                    "non_collaborative": restored.non_collaborative,
                    "self_signup_end_at": fmt_ts_opt(restored.self_signup_end_at),
                }
            });
            Ok(finish_web(call.json(body), xhr))
        }
        (true, "assignment_group") => {
            // write-safety-reset: the group_category arm's restore never reaches here
            let Some(ag) = udb::find_assignment_group_any_state(pool, ctx_id, item_id).await? else {
                // the RecordNotFound HTML page, even for JSON: Rails
                return Err(Fallback::not_found_at(at));
            };
            let mut children = Vec::new();
            for id in udb::assignments_to_restore(pool, ag.id).await? {
                if let Some(child) = Restore::plan(&call, "Course", ctx_id, id, RecordKind::Assignment, true, None, &zone).await? {
                    children.push(child);
                }
            }
            let integration = match ag.integration_data.as_deref() {
                Some(raw) if !raw.trim().is_empty() => {
                    let v = api::raised::yaml(raw)?;
                    if v == canvas_core::yaml::Value::Nil { json!({}) } else { api::raised::yaml_json_utc(&v)? }
                }
                _ => json!({}),
            };
            let restored = udb::restore_assignment_group(pool, ag.id, now).await?;
            canvas_db::assignments_store::touch_course(pool, ctx_id, now).await?;
            for child in children {
                child.apply(&call, &zone).await.map_err(Fallback::after_write)?;
            }
            let body = json!({
                "assignment_group": {
                    "id": restored.id,
                    "name": restored.name,
                    "context_id": restored.context_id,
                    "context_type": restored.context_type,
                    "position": restored.position,
                    "assignment_weighting_scheme": restored.assignment_weighting_scheme,
                    "created_at": fmt_ts(restored.created_at),
                    "updated_at": fmt_ts(restored.updated_at),
                    "workflow_state": restored.workflow_state,
                    "group_weight": restored.group_weight,
                    "cloned_item_id": restored.cloned_item_id,
                    "context_code": restored.context_code,
                    "sis_source_id": restored.sis_source_id,
                    "rules": restored.rules,
                    "migration_id": restored.migration_id,
                    "default_assignment_name": restored.default_assignment_name,
                    "integration_data": integration,
                    "root_account_id": restored.root_account_id,
                }
            });
            Ok(finish_web(call.json(body), xhr))
        }
        _ => {
            // write-safety-reset: both category arms return their response above
            let target = match kind {
                "group" => RecordKind::Group,
                "assignment" => RecordKind::Assignment,
                "wiki_page" => RecordKind::WikiPage,
                "discussion_topic" => RecordKind::DiscussionTopic,
                "context_module" => RecordKind::Module,
                "collaboration" => RecordKind::Collaboration,
                "rubric" => RecordKind::Rubric,
                "rubric_association" => RecordKind::RubricAssociation,
                "enrollment" => RecordKind::Enrollment,
                "quiz" => RecordKind::Quiz,
                "attachment" => RecordKind::Attachment,
                _ => return Err(Fallback::raised("RuntimeError", "invalid type".into())),
            };
            let context = if is_course { "Course" } else { "Group" };
            let Some(item) = Restore::plan(&call, context, ctx_id, item_id, target, false, None, &zone).await? else {
                return Err(Fallback::not_found_at(at));
            };
            if target == RecordKind::DiscussionTopic && let Some(root) = item.json["root_topic_id"].as_i64()
                && udb::deleted_course_topic(pool, root).await?
            {
                return Ok(finish_web(call.error(ApiError::Json(axum::http::StatusCode::FORBIDDEN,
                    json!(["Deleted at Cannot undelete a child topic when the root course topic is also deleted. Please undelete the root course topic instead."]))), xhr));
            }
            if target == RecordKind::Group {
                let allowed = if item.json["non_collaborative"] == true { can_del_tags } else { can_del_gc };
                if !allowed {
                    if !json_fmt && !xhr { return Err(Fallback::unauthorized_at(at)); }
                    return Ok(finish_web(unauthorized(&call), xhr));
                }
            }
            item.apply(&call, &zone).await.map_err(Fallback::after_write)?;
            Ok(finish_web(call.json(json!({ (kind): item.json })), xhr))
        }
    }
}
