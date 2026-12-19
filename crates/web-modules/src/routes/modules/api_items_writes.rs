//! `ContextModuleItemsApiController#create` and `#update`:
//! - `POST /api/v1/courses/:course_id/modules/:module_id/items`
//! - `PUT  /api/v1/courses/:course_id/modules/:module_id/items/:id`

pub use canvas_web_core::routes::modules::api_items_writes::*;
use std::collections::{HashMap, HashSet};

use canvas_db::modules_rows::{
    self as mdb, CompletionRequirement, ContentTagRow, CourseRow, NewModuleTag, uniq_i64,
};
use canvas_db::pages_store::{self as pdb, UpdateWikiPage, WikiPageRow};
use canvas_policy::enrollment_facts::GroupScope;
use canvas_policy::ids::{CourseId, UserId};
use canvas_serializers::context_module::{ModuleItemArgs, ModuleNeed, ModuleRows, ModuleView};
use chrono::NaiveDateTime;
use serde_json::{Map, Value, json};

use super::update_item::{apply_asset_rename, plan_asset_rename, publish_version_fields};
use super::course_paces::SavedTag;
use super::{
    ModPerm, Outcome, bad_request_msg, check_english, find_course,
    parse_id, require_user, unauthorized,
};
use crate::api::params::Param;
use crate::api::raised::{before_write, int4, param_to_i};
use crate::api::{ApiError, Call, Fallback};

const VALID_REQ_TYPES: &[&str] = &[
    "must_view",
    "must_submit",
    "must_contribute",
    "min_score",
    "min_percentage",
    "must_mark_done",
];

fn underscore(s: &str) -> String {
    let mut out = String::new();
    let chars: Vec<char> = s.replace("::", "/").chars().collect();
    for (i, c) in chars.iter().enumerate() {
        if c.is_ascii_uppercase() {
            let prev = i.checked_sub(1).map(|j| chars[j]);
            if prev.is_some_and(|p| p.is_ascii_lowercase() || p.is_ascii_digit()) {
                out.push('_');
            }
            out.push(c.to_ascii_lowercase());
        } else {
            out.push(if *c == '-' { '_' } else { *c });
        }
    }
    out
}

fn ruby_to_i(s: &str) -> i64 {
    let t = s.trim_start();
    let (sign, rest) = match t.strip_prefix('-') {
        Some(r) => (-1, r),
        None => (1, t.strip_prefix('+').unwrap_or(t)),
    };
    let digits: String = rest.chars().take_while(|c| c.is_ascii_digit()).collect();
    digits.parse::<i64>().map(|n| n * sign).unwrap_or(0)
}

fn ruby_to_f(v: &Param) -> Result<f64, Fallback> {
    super::web_writes::ruby_to_f(v)
}

fn value_to_bool(v: &Param) -> bool {
    match v {
        Param::Bool(b) => *b,
        Param::Null => false,
        Param::Str(s) | Param::Num(s) => matches!(
            s.trim().to_ascii_lowercase().as_str(),
            "yes" | "y" | "true" | "t" | "on" | "1"
        ),
        _ => false,
    }
}

fn param_blank(v: &Param) -> bool {
    match v {
        Param::Null | Param::Bool(false) => true,
        Param::Str(s) => s.trim().is_empty(),
        Param::List(l) => l.is_empty(),
        Param::Hash(h) => h.is_empty(),
        _ => false,
    }
}

#[derive(Clone, Debug)]
enum CompReqOp {
    None,
    Clear,
    /// A hash whose `type` Rails rejects (`Invalid completion requirement type`).
    Invalid,
    Set {
        kind: String,
        min_score: Option<f64>,
        min_percentage: Option<f64>,
    },
}

/// `render json: @tag.errors, status: :bad_request` after `set_completion_requirement`.
fn invalid_requirement_response(call: &Call) -> axum::response::Response {
    let msg = "Invalid completion requirement type";
    call.enc.render(
        axum::http::StatusCode::BAD_REQUEST,
        json!({ "errors": { "completion_requirement": [
            { "attribute": "completion_requirement", "type": msg, "message": msg }
        ] } }),
    )
}

fn parse_comp_req(v: Option<&Param>) -> Result<CompReqOp, Fallback> {
    let Some(v) = v else {
        return Ok(CompReqOp::None);
    };
    if param_blank(v) {
        return Ok(CompReqOp::Clear);
    }
    let Param::Hash(h) = v else {
        return match v {
            Param::Str(_) | Param::List(_) => Err(Fallback::raised(
                "TypeError",
                "no implicit conversion of Symbol into Integer".into(),
            )),
            Param::Num(_) if matches!(crate::api::raised::receiver(v), "an instance of Integer") => Err(Fallback::raised(
                "TypeError",
                "no implicit conversion of Symbol into Integer".into(),
            )),
            other => Err(Fallback::raised(
                "NoMethodError",
                format!("undefined method '[]' for {}", crate::api::raised::receiver(other)),
            )),
        };
    };
    let kind = h.get("type").and_then(Param::text).unwrap_or("");
    if !VALID_REQ_TYPES.contains(&kind) {
        return Ok(CompReqOp::Invalid);
    }
    let min_score = if kind == "min_score" {
        match h.get("min_score") {
            Some(ms) if !matches!(ms, Param::Null) => Some(ruby_to_f(ms)?),
            _ => None,
        }
    } else {
        None
    };
    let min_percentage = if kind == "min_percentage" {
        match h.get("min_percentage") {
            Some(mp) if !matches!(mp, Param::Null) => Some(ruby_to_f(mp)?),
            _ => None,
        }
    } else {
        None
    };
    Ok(CompReqOp::Set {
        kind: kind.to_string(),
        min_score,
        min_percentage,
    })
}

enum CreatePlan {
    Err {
        index: usize,
        message: &'static str,
    },
    /// The tag fails `validates_as_url :url` and isn't saved.
    InvalidUrl {
        index: usize,
        position: Option<i32>,
    },
    Insert {
        content_type: &'static str,
        asset_table: Option<&'static str>,
        content_id: Option<i64>,
        create_resource_link: bool,
        title: String,
        url: Option<String>,
        new_tab: Option<bool>,
        indent: Option<i32>,
        workflow_state: &'static str,
        explicit_position: Option<i32>,
        comp_req: CompReqOp,
        link_settings: Option<String>,
        index: usize,
    },
}

pub(super) async fn create_action(
    call: Call,
    raw_course: String,
    raw_module: String,
    lang: Option<String>,
) -> Outcome {
    if let Some(res) = require_user(&call)? {
        return Ok(res);
    }
    let course = match find_course(&call, &raw_course).await? {
        Ok(c) => c,
        Err(res) => return Ok(res),
    };
    check_english(&call, lang.as_deref(), Some(&course)).await?;
    let module_id = parse_id(&raw_module)?;

    let pool = call.ctx.app.db.default_pool();
    let me = call.ctx.login.as_ref().map(|l| l.user.id);
    let mods = mdb::context_modules_by_ids(pool, &[module_id]).await?;
    let Some(cm) = mods
        .into_iter()
        .find(|m| m.context_id == course.id && m.context_type == "Course" && !m.deleted())
    else {
        return Ok(call.error(ApiError::NotFound));
    };

    let scope = GroupScope {
        users: me.into_iter().map(UserId).collect(),
        courses: vec![CourseId(course.id)],
        ..Default::default()
    };
    let mut perm = ModPerm::load(&call, scope, None, &[cm.id], &[]).await?;
    let allowed = perm
        .ask(|p| p.grants(p.context_module(cm.id), me.map(UserId), "update"))
        .await?;
    if !allowed {
        return Ok(unauthorized(&call));
    }

    if !call.params.has("module_item") && !call.params.has("module_items") {
        return Ok(bad_request_msg(&call, "missing module item parameter"));
    }

    let is_bulk = call.params.has("module_items");
    let raw_items = if is_bulk {
        match call.params.value("module_items") {
            Some(Param::List(list)) => {
                let mut out = Vec::with_capacity(list.len());
                for item in list {
                    let Param::Hash(h) = item else {
                        return Err(Fallback::raised(
                            "NoMethodError",
                            format!("undefined method 'slice' for {}", crate::api::raised::receiver(item)),
                        ));
                    };
                    out.push(h);
                }
                out
            }
            Some(other) => {
                return Err(Fallback::raised(
                    "NoMethodError",
                    format!("undefined method 'map' for {}", crate::api::raised::receiver(other)),
                ));
            }
            None => vec![],
        }
    } else {
        match call.params.value("module_item") {
            Some(Param::Hash(h)) => vec![h],
            None | Some(Param::Null | Param::Bool(false)) => {
                return Ok(bad_request_msg(&call, "missing module item parameter"));
            }
            Some(other) => {
                return Err(Fallback::raised(
                    "NoMethodError",
                    format!("undefined method 'slice' for {}", crate::api::raised::receiver(other)),
                ));
            }
        }
    };

    let has_overrides = mdb::module_has_active_overrides(pool, cm.id).await?;
    let mut slm_ids = Vec::new();
    let mut plans = Vec::with_capacity(raw_items.len());
    let mut clear_topics: Vec<i64> = Vec::new();

    for (index, item) in raw_items.iter().enumerate() {
        let raw_type = item.get("type").and_then(Param::text).unwrap_or("");
        let is_page_api_type = matches!(raw_type, "Page" | "WikiPage");
        let kind = match underscore(raw_type).as_str() {
            "page" => "wiki_page".to_string(),
            "file" => "attachment".to_string(),
            "discussion" => "discussion_topic".to_string(),
            "sub_header" => "context_module_sub_header".to_string(),
            other => other.to_string(),
        };
        let is_message = kind == "lti/message_handler";
        let is_tool = is_message || matches!(kind.as_str(), "context_external_tool" | "external_tool");

        let resolved_asset = if is_page_api_type {
            match item.get("page_url").and_then(Param::text).filter(|s| !s.is_empty()) {
                None => {
                    plans.push(CreatePlan::Err {
                        index,
                        message: "missing page_url parameter",
                    });
                    continue;
                }
                Some(url) => {
                    match mdb::find_wiki_page_for_add_by_url(pool, course.id, url).await? {
                        Some(a) => Some(a),
                        None => {
                            plans.push(CreatePlan::Err {
                                index,
                                message: "invalid page_url parameter",
                            });
                            continue;
                        }
                    }
                }
            }
        } else if matches!(kind.as_str(), "wiki_page" | "attachment" | "assignment" | "quiz" | "discussion_topic") {
            match item.get("content_id").and_then(Param::text) {
                None | Some("") => None,
                Some(raw) => {
                    // `ContextModule#add_item`: `attachments.not_deleted.find_by(id:)`,
                    // the others `where(id:).first`
                    let id = if kind == "attachment" {
                        crate::api::find::find_id(raw)?
                    } else {
                        crate::api::find::where_id(raw)
                    };
                    match id {
                        Some(id) => mdb::add_item_asset(pool, course.id, &kind, id).await?,
                        None => None,
                    }
                }
            }
        } else {
            None
        };

        let tableless = is_tool || matches!(kind.as_str(), "external_url" | "context_module_sub_header");
        if !tableless && resolved_asset.is_none() {
            plans.push(CreatePlan::Err {
                index,
                message: "Could not find content",
            });
            continue;
        }
        let (kind, resolved_asset) = super::add_item::submittable(pool, kind, resolved_asset).await?;
        if let Some(a) = &resolved_asset {
            // `update_module_item_submissions`: the tag joins a module with overrides
            if has_overrides {
                let content_type = match kind.as_str() {
                    "assignment" => Some("Assignment"),
                    "quiz" => Some("Quizzes::Quiz"),
                    "discussion_topic" => Some("DiscussionTopic"),
                    _ => None,
                };
                if let Some(ct) = content_type {
                    slm_ids.extend(mdb::item_assignment_id(pool, ct, a.id).await?);
                }
            }
        }

        let (content_type, table) = match kind.as_str() {
            "wiki_page" => ("WikiPage", Some("wiki_pages")),
            "attachment" => ("Attachment", Some("attachments")),
            "assignment" => ("Assignment", Some("assignments")),
            "quiz" => ("Quizzes::Quiz", Some("quizzes")),
            "discussion_topic" => ("DiscussionTopic", Some("discussion_topics")),
            "external_url" => ("ExternalUrl", None),
            "context_module_sub_header" => ("ContextModuleSubHeader", None),
            "lti/message_handler" => ("Lti::MessageHandler", None),
            _ if is_tool => ("ContextExternalTool", None),
            _ => return Ok(bad_request_msg(&call, "Could not find content")),
        };

        let mut invalid_url = false;
        let (url, new_tab) = if kind == "external_url" || is_tool {
            let u = match item.get("external_url") {
                None | Some(Param::Null) => None,
                Some(Param::Str(s) | Param::Num(s)) => {
                    let v = crate::ruby_uri::validate_url_with_encoding(pool, s).await?;
                    invalid_url = v.is_none();
                    v
                }
                Some(Param::Bool(_) | Param::List(_) | Param::Hash(_)) => {
                    invalid_url = true;
                    None
                }
            };
            let nt = match item.get("new_tab") {
                None | Some(Param::List(_) | Param::Hash(_)) => None,
                Some(v) => v.ar_bool(),
            };
            (u, nt)
        } else {
            (None, None)
        };

        let workflow_state = match (&resolved_asset, kind.as_str()) {
            (None, _) => "unpublished",
            // `ContentTag.asset_workflow_state`: a deleted page, quiz or topic
            (Some(a), _) if a.workflow_state == "deleted" => "deleted",
            (Some(a), "assignment") => {
                if a.workflow_state == "published" {
                    "active"
                } else {
                    "unpublished"
                }
            }
            (Some(a), "quiz") => {
                if a.workflow_state == "available" {
                    "active"
                } else {
                    "unpublished"
                }
            }
            // `DiscussionTopic#published?`
            (Some(a), "discussion_topic") => {
                if a.workflow_state == "unpublished" {
                    "unpublished"
                } else {
                    "active"
                }
            }
            (Some(a), _) => {
                if a.workflow_state == "active" {
                    "active"
                } else {
                    "unpublished"
                }
            }
        };

        // `Lti::ToolFinder.from_url(url, context, preferred_tool_id: content_id.to_i)`.
        let tool = if is_tool && !is_message {
            let pref = item.get("content_id").and_then(Param::text).map(ruby_to_i).filter(|n| *n != 0);
            super::add_item::tool_from_url(&perm, &course, url.as_deref(), pref).await?
        } else {
            None
        };
        // `module_item[iframe]` -> `link_settings`, stored by the tool branch of `add_item`.
        let link_settings = match (is_tool, item.get("iframe")) {
            (true, Some(Param::Hash(h))) => Some(
                json!({
                    "selection_width": h.get("width").and_then(Param::text),
                    "selection_height": h.get("height").and_then(Param::text),
                })
                .to_string(),
            ),
            (true, Some(Param::Null | Param::Bool(false))) => None,
            (true, Some(other)) => {
                return match other {
                    Param::Str(_) | Param::List(_) => Err(Fallback::raised(
                        "TypeError",
                        "no implicit conversion of Symbol into Integer".into(),
                    )),
                    Param::Num(_) if matches!(crate::api::raised::receiver(other), "an instance of Integer") => Err(Fallback::raised(
                        "TypeError",
                        "no implicit conversion of Symbol into Integer".into(),
                    )),
                    _ => Err(Fallback::raised(
                        "NoMethodError",
                        format!("undefined method '[]' for {}", crate::api::raised::receiver(other)),
                    )),
                };
            }
            _ => None,
        };
        let title = match item.get("title") {
            Some(Param::Str(s)) => s.clone(),
            Some(Param::Num(s)) => s.clone(),
            Some(Param::Bool(true)) => "t".into(),
            Some(Param::Null | Param::Bool(false) | Param::List(_) | Param::Hash(_)) | None if is_tool => {
                tool.as_ref().map_or_else(|| "No title".to_string(), |t| t.name.clone())
            }
            Some(Param::Null | Param::Bool(false) | Param::List(_) | Param::Hash(_)) | None => resolved_asset
                .as_ref()
                .and_then(|a| a.title.clone())
                .unwrap_or_else(|| "No title".to_string()),
        };

        let indent = match item.get("indent") {
            None | Some(Param::Null) => Ok(Some(0)),
            Some(Param::Str(s) | Param::Num(s)) if s.is_empty() => Ok(None),
            Some(Param::Bool(b)) => Ok(Some(if *b { 1 } else { 0 })),
            Some(Param::List(_) | Param::Hash(_)) => Ok(Some(0)),
            Some(v) => param_to_i(v).and_then(int4).map(Some),
        };

        // `determine_position` only takes a positive `to_i`; a larger one than
        // the column holds matches no conflict and raises on the tag's insert.
        let explicit_position = match item.get("position") {
            None | Some(Param::Null | Param::Bool(false)) => None,
            Some(v) => Some(param_to_i(v).and_then(int4)),
        };
        if invalid_url {
            // `add_item` resolves a position conflict before the save fails
            let position = explicit_position.and_then(Result::ok).filter(|&p| p > 0);
            plans.push(CreatePlan::InvalidUrl { index, position });
            continue;
        }
        // A raise rolls back the whole `ContextModule.transaction`, so nothing
        // is written. The insert serializes `position` (a positive one) before
        // `indent`; `set_position`'s `insert_at` raises for a negative one.
        let explicit_position = match explicit_position {
            Some(Err(e)) if !e.message.starts_with('-') => return Err(before_write(e)),
            Some(Err(e)) => {
                indent.map_err(before_write)?;
                return Err(before_write(e));
            }
            None => None,
            Some(Ok(p)) => Some(p),
        };
        let indent = indent.map_err(before_write)?;

        let comp_req = parse_comp_req(item.get("completion_requirement"))?;
        if let (Some(a), "discussion_topic") = (&resolved_asset, kind.as_str()) {
            if super::add_item::topic_stream_clear(&cm, workflow_state) {
                clear_topics.push(a.id);
            }
        }
        let content_id = if is_message {
            super::add_item::message_handler(pool, &course, item.get("content_id").and_then(Param::text)).await?
        } else {
            Some(
                tool.as_ref()
                    .map_or_else(|| resolved_asset.as_ref().map_or(0, |a| a.id), |t| t.id),
            )
        };
        plans.push(CreatePlan::Insert {
            content_type,
            asset_table: table,
            content_id,
            create_resource_link: tool.is_some_and(|t| t.lti_version == "1.3"),
            title,
            url,
            new_tab,
            indent,
            workflow_state,
            explicit_position,
            comp_req,
            link_settings,
            index,
        });
    }

    let now = call.ctx.clock.now_naive();
    let mut created_tag_ids: Vec<i64> = Vec::new();
    let mut errors: Vec<Value> = Vec::new();
    let mut need_reval = false;
    let mut invalid_req = false;
    let mut invalid_url = false;
    let mut pace_saves = Vec::new();

    let recompute = super::slm::Recompute::plan(&call, course.id, slm_ids).await?;
    let mut tx = canvas_db::shards::begin_translated(pool, course.id).await.map_err(Fallback::after_write)?;
    for plan in plans {
        match plan {
            CreatePlan::Err { index, message } => {
                errors.push(json!({ "index": index, "message": message }));
            }
            CreatePlan::InvalidUrl { index, position } => {
                if let Some(pos) = position {
                    mdb::resolve_tag_position_conflicts(&mut tx, cm.id, pos).await?;
                }
                invalid_url = true;
                errors.push(json!({ "index": index, "message": "Url is not a valid URL" }));
            }
            CreatePlan::Insert {
                content_type,
                asset_table: tbl,
                content_id,
                create_resource_link,
                title,
                url,
                new_tab,
                indent,
                workflow_state,
                explicit_position,
                comp_req,
                link_settings,
                index,
            } => {
                let init_pos = match explicit_position.filter(|&p| p > 0) {
                    Some(pos) => {
                        mdb::resolve_tag_position_conflicts(&mut tx, cm.id, pos).await?;
                        pos
                    }
                    None => mdb::max_tag_position_conn(&mut tx, cm.id).await? + 1,
                };
                let resource_link_id = if let Some(tid) = content_id.filter(|_| create_resource_link) {
                    Some(
                        super::add_item::module_resource_link(&mut tx, &course, tid, url.as_deref(), None, None, now)
                            .await
                            .map_err(Fallback::after_write)?,
                    )
                } else {
                    None
                };
                let tag_id = mdb::insert_module_tag_conn(
                    &mut tx,
                    &NewModuleTag {
                        course_id: course.id,
                        root_account_id: course.root_account_id,
                        module_id: cm.id,
                        content_id,
                        content_type: content_id.map(|_| content_type),
                        resource_link_id,
                        title: &title,
                        url: url.as_deref(),
                        new_tab,
                        position: init_pos,
                        indent,
                        workflow_state,
                    },
                    now,
                )
                .await?;
                if let Some(ls) = &link_settings {
                    mdb::set_tag_link_settings_conn(&mut tx, tag_id, ls).await?;
                }
                pace_saves.push(SavedTag { id: tag_id, deleted: workflow_state == "deleted", position_changed: true });
                if let (Some(t), Some(content_id)) = (tbl, content_id) {
                    mdb::mark_could_be_locked_conn(&mut tx, t, &[content_id]).await?;
                }
                if let Some(pos) = explicit_position {
                    if pos != init_pos {
                        mdb::tag_insert_at(&mut tx, cm.id, tag_id, Some(init_pos), pos, now)
                            .await?;
                        // `insert_at`'s `update_attribute` saves the tag again
                        pace_saves.push(SavedTag { id: tag_id, deleted: workflow_state == "deleted", position_changed: true });
                    }
                    mdb::touch_context_modules_conn(&mut tx, &[cm.id], now).await?;
                    mdb::touch_course_conn(&mut tx, course.id, now).await?;
                }
                if matches!(comp_req, CompReqOp::Invalid) {
                    // The tag is saved; `set_completion_requirement` then fails, and the bulk
                    // response lists `@tag.errors.full_messages`.
                    invalid_req = true;
                    errors.push(json!({
                        "index": index,
                        "message": "Completion requirement Invalid completion requirement type",
                    }));
                    continue;
                }
                if !matches!(comp_req, CompReqOp::None) {
                    apply_comp_req_conn(&mut tx, cm.id, tag_id, &comp_req, now).await?;
                    need_reval = true;
                }
                created_tag_ids.push(tag_id);
            }
        }
    }
    if !created_tag_ids.is_empty() || invalid_req {
        mdb::touch_context_modules_conn(&mut tx, &[cm.id], now).await?;
    }
    tx.commit().await?;
    super::course_paces::after_tag_saves(pool, &course, &pace_saves, now).await?;
    for topic_id in clear_topics {
        crate::routes::discussions::clear_topic_stream_items(&call, pool, topic_id, now)
            .await
            .map_err(Fallback::after_write)?;
    }
    if let Some(r) = recompute {
        r.run(&call, course.id, course.root_account_id).await?;
    }
    if invalid_req && !is_bulk {
        // `render json: @tag.errors, status: :bad_request`
        return Ok(invalid_requirement_response(&call));
    }
    if invalid_url && !is_bulk {
        return Ok(call.enc.render(axum::http::StatusCode::BAD_REQUEST, super::add_item::invalid_url_errors()));
    }

    if need_reval {
        reevaluate_stale_progressions(pool, &mut perm, &course, cm.id, now)
            .await
            .map_err(crate::api::Fallback::after_write)?;
    }

    let created_items = if created_tag_ids.is_empty() {
        vec![]
    } else {
        render_module_items_json(&call, &course, cm.id, &created_tag_ids, me, now).await.map_err(Fallback::after_write)?
    };

    if is_bulk {
        let mut resp = Map::new();
        resp.insert("created".into(), Value::Array(created_items));
        if !errors.is_empty() {
            resp.insert("errors".into(), Value::Array(errors));
        }
        Ok(call.json(Value::Object(resp)))
    } else if let Some(first) = created_items.into_iter().next() {
        Ok(call.json(first))
    } else {
        let msg = errors
            .first()
            .and_then(|e| e.get("message"))
            .and_then(Value::as_str)
            .unwrap_or("Could not find content");
        Ok(bad_request_msg(&call, msg))
    }
}

enum PublishPlan {
    None,
    TagOnly { target_state: &'static str },
    Asset { target_state: &'static str, plan: super::publication::Plan },
    WikiPage {
        target_state: &'static str,
        page: WikiPageRow,
    },
}

pub(super) async fn update_action(
    call: Call,
    raw_course: String,
    _raw_module: String,
    raw_id: String,
    lang: Option<String>,
) -> Outcome {
    if let Some(res) = require_user(&call)? {
        return Ok(res);
    }
    let course = match find_course(&call, &raw_course).await? {
        Ok(c) => c,
        Err(res) => return Ok(res),
    };
    check_english(&call, lang.as_deref(), Some(&course)).await?;
    let tag_id = parse_id(&raw_id)?;

    let pool = call.ctx.app.db.default_pool();
    let me = call.ctx.login.as_ref().map(|l| l.user.id);
    let tags = mdb::content_tags_by_ids(pool, &[tag_id]).await?;
    let Some(tag) = tags.into_iter().find(|t| {
        t.context_id == course.id
            && t.context_type == "Course"
            && t.tag_type.as_deref() == Some("context_module")
            && !t.deleted()
    }) else {
        return Ok(call.error(ApiError::NotFound));
    };
    let Some(old_cm_id) = tag.context_module_id else {
        return Ok(call.error(ApiError::NotFound));
    };

    let scope = GroupScope {
        users: me.into_iter().map(UserId).collect(),
        courses: vec![CourseId(course.id)],
        ..Default::default()
    };
    let mut perm = ModPerm::load(&call, scope, None, &[old_cm_id], &[tag.id]).await?;
    let allowed = perm
        .ask(|p| p.grants(p.context_module(old_cm_id), me.map(UserId), "update"))
        .await?;
    if !allowed {
        return Ok(unauthorized(&call));
    }
    let me_id = me.expect("require_user returned without a login");

    let Some(raw_mi) = call.params.value("module_item") else {
        return Ok(bad_request_msg(&call, "missing module item parameter"));
    };
    let Param::Hash(mi) = raw_mi else {
        return match raw_mi {
            Param::Null | Param::Bool(false) => Ok(bad_request_msg(&call, "missing module item parameter")),
            other => Err(Fallback::raised(
                "NoMethodError",
                format!("undefined method 'slice' for {}", crate::api::raised::receiver(other)),
            )),
        };
    };

    let ct = tag.content_type_str();
    let title_owned: Option<String> = match mi.get("title") {
        None | Some(Param::Null) | Some(Param::Bool(false)) => None,
        Some(Param::Str(s) | Param::Num(s)) => Some(s.clone()),
        Some(Param::Bool(true)) => Some("t".into()),
        Some(Param::List(_) | Param::Hash(_)) => None,
    };
    let title_param: Option<&str> = title_owned.as_deref();
    let new_title = match title_param {
        Some(s) => Some(s.to_string()),
        None => tag.title.clone(),
    };

    let mut reassociated_tool: Option<i64> = None;
    let mut invalid_url = false;
    let new_url = if matches!(ct, "ExternalUrl" | "ContextExternalTool") {
        match mi.get("external_url") {
            None | Some(Param::Null) | Some(Param::Bool(false)) => tag.url.clone(),
            Some(value) => {
                let raw = value.ruby_to_s();
                let normalized = match crate::ruby_uri::validate_url_with_encoding(pool, &raw).await? {
                    Some(u) if matches!(value, Param::Str(_) | Param::Num(_)) => u,
                    _ => {
                        invalid_url = true;
                        raw
                    }
                };
                if ct == "ContextExternalTool" {
                    fn host_of(s: &str) -> Option<&str> {
                        let rest = s
                            .strip_prefix("http://")
                            .or_else(|| s.strip_prefix("https://"))?;
                        let end = rest.find(['/', '?', '#', ':']).unwrap_or(rest.len());
                        Some(&rest[..end])
                    }
                    let old_host = tag.url.as_deref().and_then(host_of);
                    let new_host = host_of(&normalized);
                    let same_host = match (old_host, new_host) {
                        (Some(a), Some(b)) => a.eq_ignore_ascii_case(b),
                        _ => false,
                    };
                    if !same_host {
                        // `associate_external_tool` with `reassociate_external_tool`: a tool
                        // found for the new URL replaces the content; none keeps it.
                        if let Some(t) =
                            super::add_item::tool_from_url(&perm, &course, Some(&normalized), None).await?
                        {
                            reassociated_tool = Some(t.id);
                        }
                    }
                }
                Some(normalized)
            }
        }
    } else {
        tag.url.clone()
    };

    let mut indent_err = None;
    let new_indent = match mi.get("indent") {
        None | Some(Param::Null) | Some(Param::Bool(false)) => tag.indent,
        Some(Param::Str(s) | Param::Num(s)) if s.is_empty() => None,
        Some(v @ (Param::Str(_) | Param::Num(_))) => match param_to_i(v).and_then(int4) {
            Ok(n) => Some(n),
            // the first save raises; only a move of an unlisted tag writes first
            Err(e) => {
                indent_err = Some(e);
                tag.indent
            }
        },
        Some(Param::Bool(true)) => Some(1),
        Some(Param::List(_) | Param::Hash(_)) => Some(0),
    };

    let new_tab = match mi.get("new_tab") {
        None | Some(Param::Null) | Some(Param::Bool(false)) => tag.new_tab,
        Some(v) => Some(value_to_bool(v)),
    };

    // Target module move check
    let mut recompute = None;
    let target_cm_id = match mi.get("module_id") {
        None | Some(Param::Null) | Some(Param::Bool(false)) => old_cm_id,
        Some(v) => {
            let parsed = i64::try_from(param_to_i(v).map_err(before_write)?).unwrap_or(0);
            if parsed == old_cm_id {
                old_cm_id
            } else {
                let found = mdb::context_modules_by_ids(pool, &[parsed]).await?;
                if !found
                    .iter()
                    .any(|m| m.context_id == course.id && m.context_type == "Course")
                {
                    return Ok(bad_request_msg(&call, "invalid module_id"));
                }
                // `update_module_item_submissions`: either module has overrides
                if let Some(cid) = tag.content_id.filter(|_| matches!(ct, "Assignment" | "Quizzes::Quiz" | "DiscussionTopic")) {
                    if mdb::modules_have_active_overrides(pool, &[old_cm_id, parsed]).await? {
                        recompute = super::slm::plan_item(&call, course.id, ct, cid).await?;
                    }
                }
                parsed
            }
        }
    };
    let moving_module = target_cm_id != old_cm_id;

    if invalid_url && !moving_module && !mi.contains_key("published") {
        return Ok(call.enc.render(
            axum::http::StatusCode::BAD_REQUEST,
            super::add_item::invalid_url_errors(),
        ));
    }

    // Published plan check (before any DB writes)
    let pub_plan = if let Some(pub_val) = mi.get("published") {
        let want_pub = value_to_bool(pub_val);
        plan_publish(&call, &course, &tag, want_pub).await?
    } else {
        Ok(PublishPlan::None)
    };
    let pub_plan = match pub_plan {
        Ok(plan) => plan,
        Err((status, msg)) => {
            return Ok(call.enc.render(status, json!({ "message": msg })));
        }
    };

    let explicit_position = match mi.get("position") {
        None | Some(Param::Null) | Some(Param::Bool(false)) => None,
        Some(v) => Some(param_to_i(v).and_then(int4)),
    };
    let (explicit_position, position_err) = match explicit_position {
        Some(Ok(p)) => (Some(p), None),
        Some(Err(e)) => (None, Some(e)),
        None => (None, None),
    };

    let mut comp_req = parse_comp_req(mi.get("completion_requirement"))?;
    let recalc_discussion_id = if matches!(&comp_req, CompReqOp::Set { kind, .. } if kind == "must_contribute" && ct == "DiscussionTopic") {
        tag.content_id
    } else {
        None
    };

    let mut rename_plan = plan_asset_rename(
        pool,
        &mut perm,
        &course,
        &tag,
        title_param,
        new_title.as_deref(),
    )
    .await?;

    // The API renders @tag, not a tag reloaded after the page callbacks.
    let page_response = match &rename_plan {
        super::update_item::AssetRenamePlan::WikiPage { .. } => Some((new_title.clone(), None)),
        super::update_item::AssetRenamePlan::RejectedWiki { url } => Some((new_title.clone(), Some(url.clone()))),
        _ => None,
    };
    let assignment_shard = match &pub_plan {
        PublishPlan::WikiPage { page, .. } => super::update_item::wiki_assignment_shard(&mut perm, &course, page).await?,
        _ => None,
    };

    let now = call.ctx.clock.now_naive();
    let mut cur_position = tag.position;
    let mut need_reval_mods: Vec<i64> = Vec::new();
    let new_wf_state = match &pub_plan {
        PublishPlan::None => tag.workflow_state.clone(),
        PublishPlan::TagOnly { target_state }
        | PublishPlan::Asset { target_state, .. }
        | PublishPlan::WikiPage { target_state, .. } => (*target_state).to_string(),
    };

    let tag_mid = canvas_db::master_courses::content_migration_id(pool, "ContentTag", tag.id).await?;
    let mut tag_mc_changed: Vec<&'static str> = Vec::new();
    if new_wf_state != tag.workflow_state {
        tag_mc_changed.push("workflow_state");
    }
    if reassociated_tool.is_some() && reassociated_tool != tag.content_id {
        tag_mc_changed.push("content_id");
    }
    if new_url != tag.url {
        tag_mc_changed.push("url");
    }
    if new_tab != tag.new_tab {
        tag_mc_changed.push("new_tab");
    }
    if let Some(msg) = crate::master_courses::check_child_write_restrictions(
        pool,
        tag_mid.as_deref(),
        canvas_db::master_courses::RestrictedModel::ContentTag,
        &tag_mc_changed,
    )
    .await?
    {
        return Ok(call.enc.render(
            axum::http::StatusCode::BAD_REQUEST,
            crate::master_courses::locked_error_active_model_json(&msg),
        ));
    }
    if new_title != tag.title
        && crate::master_courses::content_tag_title_locked(
            pool,
            tag.content_type.as_deref(),
            tag.content_id,
        )
        .await?
    {
        let msg = "cannot change title - associated content locked by Master Course";
        return Ok(call.enc.render(
            axum::http::StatusCode::BAD_REQUEST,
            json!({ "errors": { "title": [{ "attribute": "title", "message": msg, "type": msg }] } }),
        ));
    }

    // `@tag.save`, then `insert_at`'s save when the position moves
    let mut pace_saves = vec![SavedTag { id: tag.id, deleted: false, position_changed: false }];
    if explicit_position.is_some_and(|p| tag.position != Some(p)) {
        pace_saves.push(SavedTag { id: tag.id, deleted: false, position_changed: true });
    }

    // `remove_from_list`'s `update_attribute` saves the dirty indent too,
    // so the overflow raises in its transaction before anything is written
    if indent_err.is_some() && (!moving_module || cur_position.is_some()) {
        return Err(before_write(indent_err.take().expect("checked")));
    }
    let mut tx = canvas_db::shards::begin_translated(pool, course.id).await.map_err(Fallback::after_write)?;
    if moving_module {
        mdb::tag_remove_from_list(&mut tx, old_cm_id, tag.id, cur_position, now).await?;
        cur_position = None;

        // Move completion requirement from old_module if present
        let old_mods = mdb::context_modules_by_ids_conn(&mut tx, &[old_cm_id]).await?;
        let old_cm = old_mods
            .into_iter()
            .next()
            .ok_or(Fallback::AFTER_WRITE)?;
        let mut old_reqs = mdb::parse_completion_requirements(old_cm.completion_requirements.as_deref()).map_err(crate::api::raised::stored_yaml)?;
        if let Some(pos) = old_reqs.iter().position(|r| r.id == tag.id) {
            let moved = old_reqs.remove(pos);
            let dumped = mdb::dump_completion_requirements(&old_reqs);
            mdb::update_module_completion_requirements(&mut tx, old_cm_id, Some(&dumped), now)
                .await?;
            need_reval_mods.push(old_cm_id);
            comp_req = CompReqOp::Set {
                kind: moved.kind,
                min_score: moved.min_score,
                min_percentage: moved.min_percentage,
            };
        } else {
            mdb::touch_context_modules_conn(&mut tx, &[old_cm_id, target_cm_id], now).await?;
        }
    }
    if let Some(e) = indent_err {
        // a tag outside the list: the old module's save! commits first
        tx.commit().await.map_err(Fallback::after_write)?;
        for mid in uniq_i64(need_reval_mods) {
            reevaluate_stale_progressions(pool, &mut perm, &course, mid, now)
                .await
                .map_err(Fallback::after_write)?;
        }
        return Err(Fallback::after_write(e));
    }

    if invalid_url {
        // remove_from_list and workflow transitions save pending attributes without
        // validation. The ordinary save then fails before insert_at or renaming.
        let transition = new_wf_state != tag.workflow_state;
        if transition || (moving_module && tag.position.is_some()) {
            let saved_module = if transition { target_cm_id } else { old_cm_id };
            mdb::update_content_tag_full(
                &mut tx,
                tag.id,
                new_title.as_deref(),
                new_url.as_deref(),
                new_indent,
                new_tab,
                saved_module,
                &new_wf_state,
                now,
            )
            .await?;
            if let Some(tid) = reassociated_tool {
                mdb::set_tag_content_id_conn(&mut tx, tag.id, tid).await?;
            }
        }
        if mi.contains_key("published") {
            mdb::touch_context_modules_conn(&mut tx, &[target_cm_id], now).await?;
            mdb::touch_course_conn(&mut tx, course.id, now).await?;
        }
        tx.commit().await.map_err(Fallback::after_write)?;
        for mid in uniq_i64(need_reval_mods) {
            reevaluate_stale_progressions(pool, &mut perm, &course, mid, now)
                .await
                .map_err(Fallback::after_write)?;
        }
        return Ok(call.enc.render(
            axum::http::StatusCode::BAD_REQUEST,
            super::add_item::invalid_url_errors(),
        ));
    }

    let tag_changed = new_title != tag.title
        || new_url != tag.url
        || new_indent != tag.indent
        || new_tab != tag.new_tab
        || target_cm_id != old_cm_id
        || new_wf_state != tag.workflow_state;
    if tag_changed {
        mdb::update_content_tag_full(
            &mut tx,
            tag.id,
            new_title.as_deref(),
            new_url.as_deref(),
            new_indent,
            new_tab,
            target_cm_id,
            &new_wf_state,
            now,
        )
        .await?;
        if let Some(tid) = reassociated_tool {
            mdb::set_tag_content_id_conn(&mut tx, tag.id, tid).await?;
        }
    }
    if let (Some(tbl), Some(cid)) = (asset_table(ct), tag.content_id) {
        mdb::mark_could_be_locked_conn(&mut tx, tbl, &[cid]).await?;
    }
    mdb::touch_context_modules_conn(&mut tx, &[target_cm_id], now).await?;

    let mut effects = super::publication::Effects::default();
    // Sync published/unpublished state to asset & sibling tags
    match pub_plan {
        PublishPlan::None | PublishPlan::TagOnly { .. } => {}
        PublishPlan::Asset { target_state, plan } => {
            effects.apply(&mut tx, &course, tag.id, target_state, plan, now).await?;
            need_reval_mods.push(target_cm_id);
        }
        PublishPlan::WikiPage {
            target_state,
            page,
        } => {
            if page.workflow_state != target_state {
                apply_wiki_publish(&mut tx, course.id, Some(me_id), &page, tag.id, target_state, assignment_shard, false, now)
                    .await?;
                // Rails renames the very same page instance after publishing it.
                if let super::update_item::AssetRenamePlan::WikiPage {
                    page, published_first, ..
                } = &mut rename_plan
                {
                    *published_first = true;
                    page.workflow_state = target_state.into();
                    page.publish_at = None;
                }
            }
            need_reval_mods.push(target_cm_id);
        }
    }

    if let Some(pos) = explicit_position {
        mdb::tag_insert_at(&mut tx, target_cm_id, tag.id, cur_position, pos, now).await?;
        mdb::touch_context_modules_conn(&mut tx, &[target_cm_id], now).await?;
        mdb::touch_course_conn(&mut tx, course.id, now).await?;
    }

    // a raising `set_position` skips `set_completion_requirement`
    let invalid_req = position_err.is_none() && matches!(comp_req, CompReqOp::Invalid);
    if position_err.is_none() && !matches!(comp_req, CompReqOp::None | CompReqOp::Invalid) {
        apply_comp_req_conn(&mut tx, target_cm_id, tag.id, &comp_req, now).await?;
        need_reval_mods.push(target_cm_id);
    }

    tx.commit().await?;
    effects.finish(&call, &course, now).await?;
    super::course_paces::after_tag_saves(pool, &course, &pace_saves, now).await?;
    if let Some(r) = recompute {
        r.run(&call, course.id, course.root_account_id).await?;
    }

    crate::master_courses::mark_downstream_if_child(
        pool,
        "ContentTag",
        tag.id,
        tag_mid.as_deref(),
        canvas_db::master_courses::RestrictedModel::ContentTag,
        &tag_mc_changed,
        false,
        now,
    )
    .await?;

    if let Some(e) = position_err {
        for mid in uniq_i64(need_reval_mods) {
            reevaluate_stale_progressions(pool, &mut perm, &course, mid, now)
                .await
                .map_err(Fallback::after_write)?;
        }
        return Err(Fallback::after_write(e));
    }
    if invalid_req {
        // `@tag.save && set_position && set_completion_requirement` fails on the last step:
        // the tag's changes stay, `update_asset_name!` is skipped, and the errors render.
        for mid in uniq_i64(need_reval_mods) {
            reevaluate_stale_progressions(pool, &mut perm, &course, mid, now)
                .await
                .map_err(crate::api::Fallback::after_write)?;
        }
        return Ok(invalid_requirement_response(&call));
    }

    // Apply asset rename after commit (matches Rails `@tag.update_asset_name!(@current_user)`).
    if title_param.is_some() {
        apply_asset_rename(&call, &course, me_id, rename_plan, now)
            .await
            .map_err(Fallback::after_write)?;
    }
    if let Some(tid) = recalc_discussion_id {
        super::web_writes::recalculate_discussion_progressions(&call, &course, &[tid], now).await?;
    }

    for mid in uniq_i64(need_reval_mods) {
        reevaluate_stale_progressions(pool, &mut perm, &course, mid, now)
            .await
            .map_err(crate::api::Fallback::after_write)?;
    }

    let mut items =
        render_module_items_json(&call, &course, target_cm_id, &[tag.id], me, now).await.map_err(Fallback::after_write)?;
    let mut obj = items
        .pop()
        .ok_or(crate::api::Fallback::AFTER_WRITE)?;
    // ContentTag.update_for bulk-updates the database while the controller
    // serializes the tag it saved before calling update_asset_name!.
    if title_param.is_some() && obj.get("published").is_some() {
        obj["published"] = json!(new_wf_state == "active");
    }
    if let Some((title, url)) = page_response {
        if let Some(title) = title {
            obj["title"] = json!(title);
        }
        if let Some(url) = url {
            obj["page_url"] = json!(url);
            obj["url"] = json!(format!("{}/api/v1/courses/{}/pages/{url}", call.origin, course.id));
        }
    }
    Ok(call.json(obj))
}

/// `WikiPage#publish!`/`unpublish!` (`content.user = user` when given) plus
/// `ContentTag.update_for(page, exclude_tag:)` syncing the page's other tags.
pub(super) async fn apply_wiki_publish(
    tx: &mut canvas_db::PgConnection,
    course_id: i64,
    user_id: Option<i64>,
    page: &WikiPageRow,
    exclude_tag_id: i64,
    target_state: &str,
    assignment_shard: Option<i64>,
    bulk: bool,
    now: NaiveDateTime,
) -> Result<(), Fallback> {
    write_page_publication(
        tx,
        course_id,
        user_id,
        page,
        exclude_tag_id,
        target_state,
        assignment_shard,
        Some(bulk),
        now,
    )
    .await
}

/// A scheduled publish preserves publish_at so course copies can shift it.
pub async fn publish_scheduled(call: &Call, page: &WikiPageRow, root: i64) -> Result<(), Fallback> {
    let pool = call.ctx.app.db.default_pool();
    let course = page.context_type == "Course";
    let mut scope = GroupScope::default();
    if course {
        scope.courses.push(CourseId(page.context_id));
    }
    let mut perm = ModPerm::load(call, scope, None, &[], &[]).await?;
    if !perm
        .account_feature_enabled(root, "scheduled_page_publication")
        .await?
    {
        return Ok(());
    }
    let assignment_shard = if course && page.assignment_id.is_some() {
        let Some(c) = mdb::find_course(pool, page.context_id).await? else {
            return Ok(());
        };
        super::update_item::wiki_assignment_shard(&mut perm, &c, page).await?
    } else {
        None
    };
    let mut tx = canvas_db::shards::begin_translated(pool, page.context_id).await.map_err(Fallback::after_write)?;
    write_page_publication(
        &mut tx,
        page.context_id,
        None,
        page,
        0,
        "active",
        assignment_shard,
        None,
        call.ctx.clock.now_naive(),
    )
    .await?;
    tx.commit().await.map_err(Fallback::after_write)?;
    Ok(())
}

async fn write_page_publication(
    tx: &mut canvas_db::PgConnection,
    course_id: i64,
    user_id: Option<i64>,
    page: &WikiPageRow,
    exclude_tag_id: i64,
    target_state: &str,
    assignment_shard: Option<i64>,
    explicit: Option<bool>,
    now: NaiveDateTime,
) -> Result<(), Fallback> {
    let saved = pdb::update_wiki_page(
        &mut *tx,
        &UpdateWikiPage {
            id: page.id,
            title: page.title.as_deref().unwrap_or(""),
            url: page.url.as_deref().unwrap_or(""),
            body: page.body.as_deref(),
            workflow_state: target_state,
            user_id: user_id.or(page.user_id),
            editing_roles: page.editing_roles.as_deref(),
            revised_at: Some(now),
            todo_date: page.todo_date,
            // An explicit workflow state change cancels scheduled publication.
            publish_at: if explicit.is_some() {
                None
            } else {
                page.publish_at
            },
            now,
        },
    )
    .await?;
    let leading = match explicit {
        Some(bulk) => publish_version_fields(&saved, bulk),
        None => vec!["context_type", "title", "body", "revised_at"],
    };
    let yaml = crate::routes::pages::json::page_version_yaml(
        tx,
        &saved,
        false,
        &leading,
        &crate::routes::calendar::tz::CalTz::utc(),
    )
    .await
    .map_err(Fallback::after_write)?;
    pdb::insert_version(&mut *tx, saved.id, &yaml, now).await?;
    super::update_item::sync_wiki_assignment(tx, &saved, assignment_shard, true, now).await?;
    pdb::touch_wiki_and_context(&mut *tx, saved.wiki_id, &saved.context_type, course_id, now)
        .await?;
    let touched = mdb::sync_content_tags_workflow_state_conn(
        &mut *tx,
        "WikiPage",
        page.id,
        exclude_tag_id,
        target_state,
        now,
    )
    .await?;
    mdb::touch_context_modules_conn(&mut *tx, &touched, now).await?;
    Ok(())
}

async fn plan_publish(
    call: &Call,
    course: &CourseRow,
    tag: &ContentTagRow,
    want_pub: bool,
) -> Result<Result<PublishPlan, (axum::http::StatusCode, &'static str)>, Fallback> {
    use super::publication::{self, Decision};
    let pool = call.ctx.app.db.default_pool();
    let target_state = if want_pub { "active" } else { "unpublished" };
    match tag.content_type_str() {
        "WikiPage" => {
            let Some(wid) = course.wiki_id else {
                return Ok(Ok(PublishPlan::TagOnly { target_state }));
            };
            let Some(pid) = tag.content_id else {
                return Ok(Ok(PublishPlan::TagOnly { target_state }));
            };
            let Some(page) = pdb::find_page_by_id(pool, wid, pid, true).await? else {
                return Ok(Ok(PublishPlan::TagOnly { target_state }));
            };
            if !want_pub {
                let front = mdb::wiki_front_page_url(pool, wid).await?;
                if front.is_some() && front == page.url {
                    return Ok(Err((
                        axum::http::StatusCode::FORBIDDEN,
                        "item can't be unpublished",
                    )));
                }
            }
            Ok(Ok(PublishPlan::WikiPage { target_state, page }))
        }
        _ => match publication::plan(call, course, tag, want_pub, false).await? {
            Decision::TagOnly => Ok(Ok(PublishPlan::TagOnly { target_state })),
            Decision::Change(plan) => Ok(Ok(PublishPlan::Asset { target_state, plan })),
            Decision::Blocked(_) if want_pub => Ok(Err((
                axum::http::StatusCode::UNPROCESSABLE_ENTITY,
                "item can't be published",
            ))),
            Decision::Blocked(_) => Ok(Err((axum::http::StatusCode::FORBIDDEN, "item can't be unpublished"))),
        },
    }
}

async fn apply_comp_req_conn(
    tx: &mut canvas_db::PgConnection,
    cm_id: i64,
    tag_id: i64,
    op: &CompReqOp,
    now: NaiveDateTime,
) -> Result<(), Fallback> {
    let mods = mdb::context_modules_by_ids_conn(tx, &[cm_id]).await?;
    let cm = mods
        .into_iter()
        .next()
        .ok_or(Fallback::AFTER_WRITE)?;
    let mut reqs = mdb::parse_completion_requirements(cm.completion_requirements.as_deref()).map_err(crate::api::raised::stored_yaml)?;
    reqs.retain(|r| r.id != tag_id);
    if let CompReqOp::Set {
        kind,
        min_score,
        min_percentage,
    } = op
    {
        reqs.push(CompletionRequirement {
            id: tag_id,
            kind: kind.clone(),
            min_score: *min_score,
            min_percentage: *min_percentage,
        });
    }

    // Validate against non-deleted tags in module (`ContextModule#validate_completion_requirements`).
    // The save runs on the module's shard, where `tags.index_by(&:id)` keys
    // are local, so a requirement naming a tag in global form never matches.
    let cm_shard = canvas_core::id::GlobalId(cm_id).shard();
    let tags: HashMap<i64, ContentTagRow> = mdb::module_non_deleted_tags_conn(tx, cm_id)
        .await?
        .into_iter()
        .map(|t| match canvas_core::id::GlobalId(t.id) {
            g if cm_shard != 0 && g.shard() == cm_shard => (g.local(), t),
            _ => (t.id, t),
        })
        .collect();
    let disc_ids: Vec<i64> = tags
        .values()
        .filter(|t| t.content_type_str() == "DiscussionTopic")
        .filter_map(|t| t.content_id)
        .collect();
    let graded_discs: HashSet<i64> = if disc_ids.is_empty() {
        HashSet::new()
    } else {
        mdb::graded_discussion_ids_conn(tx, &disc_ids).await?
    };
    reqs.retain(|r| match tags.get(&r.id) {
        Some(t) => match r.kind.as_str() {
            "must_view" | "must_mark_done" | "must_contribute" => true,
            "must_submit" | "min_score" | "min_percentage" => match t.content_type_str() {
                "Assignment" | "Quizzes::Quiz" => true,
                "DiscussionTopic" => t.content_id.is_some_and(|id| graded_discs.contains(&id)),
                _ => false,
            },
            _ => false,
        },
        None => false,
    });
    let dumped = mdb::dump_completion_requirements(&reqs);
    mdb::update_module_completion_requirements(tx, cm_id, Some(&dumped), now).await?;
    Ok(())
}

pub(super) async fn reevaluate_stale_progressions(
    pool: &canvas_db::PgPool,
    perm: &mut ModPerm<'_>,
    course: &CourseRow,
    cm_id: i64,
    now: NaiveDateTime,
) -> Result<(), Fallback> {
    if mdb::invalidate_module_progressions(pool, cm_id).await? > 0 {
        let Some(saved) = mdb::context_modules_by_ids(pool, &[cm_id])
            .await?
            .into_iter()
            .next()
        else {
            return Ok(());
        };
        for prog in mdb::stale_module_progressions(pool, cm_id).await? {
            let uid = prog.user_id.ok_or(Fallback::AFTER_WRITE)?;
            if mdb::concluded_enrollment_user(pool, course.id, uid).await? {
                if prog.current != Some(true) {
                    mdb::mark_progression_current(pool, prog.id).await?;
                }
                continue;
            }
            super::progression::evaluate_existing(pool, perm, course, &saved, prog, now).await.map_err(Fallback::after_write)?;
        }
    }
    Ok(())
}

pub(super) async fn render_module_items_json(
    call: &Call,
    course: &CourseRow,
    cm_id: i64,
    tag_ids: &[i64],
    viewer: Option<i64>,
    now: NaiveDateTime,
) -> Result<Vec<Value>, Fallback> {
    let pool = call.ctx.app.db.default_pool();
    let domain_root = call.ctx.domain_root_account.id;
    let need = ModuleNeed {
        course_id: course.id,
        modules: vec![cm_id],
        tags: tag_ids.to_vec(),
        viewer,
        include_content_details: false,
        include_estimated_durations: false,
        load_module_tags: false,
        include_unpublished_tags: true,
        filter_da: false,
        da_user_ids: vec![],
    };
    let mut mrows = ModuleRows::load(pool, &need, domain_root, now).await?;
    mrows.thumbnail_host = super::default_host(&call.ctx);
    mrows.thumbnail_protocol = crate::routes::context_pages::protocol(call.ctx.app.test_mode);
    let scope = GroupScope {
        users: viewer.into_iter().map(UserId).collect(),
        courses: vec![CourseId(course.id)],
        ..Default::default()
    };
    let mut ser_perm = ModPerm::load(call, scope, None, &[cm_id], tag_ids).await?;
    let origin = call.origin.clone();
    let list: Result<Vec<Value>, Fallback> = ser_perm
        .ask(|p| {
            let mv = ModuleView {
                p,
                rows: &mrows,
                assignment_view: None,
                viewer,
                domain_root,
                origin: &origin,
                now,
            };
            let mut out = Vec::with_capacity(tag_ids.len());
            for &tid in tag_ids {
                let obj = mv
                    .module_item_json(&ModuleItemArgs {
                        tag_id: tid,
                        module_id: Some(cm_id),
                        progression: None,
                        includes: &[],
                        can_view_published: None,
                        can_have_estimated_time: false,
                        frame_external_urls: false,
                        only: None,
                        for_admin: false,
                    })
                    .map_err(Fallback::from)?;
                out.push(Value::Object(obj));
            }
            Ok(out)
        })
        .await?;
    list
}
