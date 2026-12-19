//! `POST /courses/:course_id/modules/:context_module_id/items`
//! (`ContextModulesController#add_item`, which calls `ContextModule#add_item`).

use canvas_db::modules_rows::{self as mdb, NewModuleTag};
use canvas_policy::enrollment_facts::GroupScope;
use canvas_policy::ids::{CourseId, UserId};
use canvas_serializers::assignment::AssignmentView;
use canvas_serializers::context_module::{ModuleNeed, ModuleRows, ModuleView};
use canvas_serializers::View;
use serde_json::{Map, Value, json};

use super::html_fragments::{
    item_assignment, item_can_manage_assign_to, item_cyoe_able, item_duplicate_able, item_graded,
    item_publish_at, item_publishable, item_publishable_id, item_unpublishable, load_fragment_data,
};
use super::web_actions::content_tag_as_json;
use super::{
    ModPerm, Outcome, check_english, encryption_key, find_course,
    jwt_encryption_key, parse_id, require_web_user, wants_json, web_json,
    web_status_json, web_unauthorized_in,
};
use crate::api::params::Param;
use crate::api::{ApiError, Call, Fallback};

/// `String#underscore` for the item type names the add-item dialogs send.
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

/// Ruby `String#to_i`.
fn ruby_to_i(s: &str) -> i64 {
    let t = s.trim_start();
    let (sign, rest) = match t.strip_prefix('-') {
        Some(r) => (-1, r),
        None => (1, t.strip_prefix('+').unwrap_or(t)),
    };
    let digits: String = rest.chars().take_while(|c| c.is_ascii_digit()).collect();
    digits.parse::<i64>().map(|n| n * sign).unwrap_or(0)
}

/// ActiveModel boolean cast (`""` and absent are nil).
fn cast_bool(v: Option<&str>) -> Option<bool> {
    match v {
        None | Some("") => None,
        Some("0" | "f" | "F" | "false" | "FALSE" | "off" | "OFF") => Some(false),
        Some(_) => Some(true),
    }
}

/// `render json: @tag.errors, status: :bad_request` for the url's error.
pub(super) fn invalid_url_errors() -> serde_json::Value {
    let msg = "is not a valid URL";
    json!({ "errors": { "url": [{ "attribute": "url", "type": msg, "message": msg }] } })
}

pub(crate) async fn add_item_action(
    call: Call,
    raw_course: String,
    raw_module: String,
    lang: Option<String>,
    accept: Option<String>,
) -> Outcome {
    require_web_user(&call)?;
    let course = match find_course(&call, &raw_course).await? {
        Ok(c) => c,
        Err(res) => return Ok(res),
    };
    check_english(&call, lang.as_deref(), Some(&course)).await?;
    let module_id = parse_id(&raw_module)?;
    let pool = call.ctx.app.db.default_pool();
    let me = call.ctx.login.as_ref().map(|l| l.user.id);
    let Some(cm) = mdb::context_modules_by_ids(pool, &[module_id])
        .await?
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
        .ask(|p| {
            let c = &p.facts.courses[&CourseId(course.id)];
            me.is_some()
                && (p.grants(c, me.map(UserId), "manage_course_content_add")
                    || p.grants(c, me.map(UserId), "manage_course_content_edit"))
        })
        .await?;
    if !allowed {
        return web_unauthorized_in(&call, wants_json(accept.as_deref()), course.id);
    }
    let me = me.expect("allowed requires me");
    let p = |k: &str| call.params.get(&format!("item[{k}]"));
    let kind = p("type").map(underscore);
    let kind = match kind.as_deref() {
        Some("page") => "wiki_page".to_string(),
        Some("file") => "attachment".to_string(),
        Some("discussion") => "discussion_topic".to_string(),
        Some("sub_header") => "context_module_sub_header".to_string(),
        Some(k) => k.to_string(),
        None => String::new(),
    };

    // Content lookup (`item` in Rails); a missing one renders the 400 below.
    let asset = match kind.as_str() {
        "wiki_page" | "attachment" | "assignment" | "quiz" | "discussion_topic" => match p("id") {
            None | Some("new") | Some("") => None,
            Some(raw) => {
                // `attachments.not_deleted.find_by(id:)`, the others `where(id:).first`
                let id = if kind == "attachment" { crate::api::find::find_id(raw)? } else { crate::api::find::where_id(raw) };
                match id {
                    Some(id) => mdb::add_item_asset(pool, course.id, &kind, id).await?,
                    None => None,
                }
            }
        },
        "external_url" | "context_module_sub_header" => None,
        "context_external_tool" | "external_tool" => None,
        _ => None,
    };
    let is_message = kind == "lti/message_handler";
    let is_tool = is_message || matches!(kind.as_str(), "context_external_tool" | "external_tool");
    // `launch_dimensions` -> `params[:item][:link_settings]`, which only the tool branch of
    // `ContextModule#add_item` stores.
    let link_settings = if is_tool && call.params.has("item[iframe]") {
        match call.params.value("item[iframe]") {
            Some(Param::Hash(_)) => {
                let w = call.params.get("item[iframe][width]");
                let h = call.params.get("item[iframe][height]");
                Some(json!({ "selection_width": w, "selection_height": h }).to_string())
            }
            None | Some(Param::Null | Param::Bool(false)) => None,
            Some(Param::Str(_) | Param::List(_)) => {
                return Err(Fallback::raised(
                    "TypeError",
                    "no implicit conversion of Symbol into Integer".into(),
                ));
            }
            Some(v @ Param::Num(_)) if matches!(crate::api::raised::receiver(v), "an instance of Integer") => {
                return Err(Fallback::raised(
                    "TypeError",
                    "no implicit conversion of Symbol into Integer".into(),
                ));
            }
            Some(other) => {
                return Err(Fallback::raised(
                    "NoMethodError",
                    format!("undefined method '[]' for {}", crate::api::raised::receiver(other)),
                ));
            }
        }
    } else {
        None
    };
    let tableless = is_tool || matches!(kind.as_str(), "external_url" | "context_module_sub_header");
    if !tableless && asset.is_none() {
        return Ok(web_status_json(
            &call,
            axum::http::StatusCode::BAD_REQUEST,
            json!({"error": "Could not find item to tag"}),
        ));
    }
    let (kind, asset) = submittable(pool, kind, asset).await?;
    // `update_module_item_submissions`: the new tag joins a module with overrides
    let recompute = match (&asset, kind.as_str()) {
        (Some(a), "assignment" | "quiz" | "discussion_topic") if mdb::module_has_active_overrides(pool, cm.id).await? => {
            let content_type = match kind.as_str() {
                "assignment" => "Assignment",
                "quiz" => "Quizzes::Quiz",
                _ => "DiscussionTopic",
            };
            super::slm::plan_item(&call, course.id, content_type, a.id).await?
        }
        _ => None,
    };

    let (content_type, table) = match kind.as_str() {
        "wiki_page" => ("WikiPage", "wiki_pages"),
        "attachment" => ("Attachment", "attachments"),
        "assignment" => ("Assignment", "assignments"),
        "quiz" => ("Quizzes::Quiz", "quizzes"),
        "discussion_topic" => ("DiscussionTopic", "discussion_topics"),
        "external_url" => ("ExternalUrl", ""),
        "lti/message_handler" => ("Lti::MessageHandler", ""),
        "context_external_tool" | "external_tool" => ("ContextExternalTool", ""),
        _ => ("ContextModuleSubHeader", ""),
    };
    let workflow_state = match (&asset, kind.as_str()) {
        (None, _) => "unpublished",
        // `ContentTag.asset_workflow_state`: a deleted page, quiz or topic
        (Some(a), _) if a.workflow_state == "deleted" => "deleted",
        (Some(a), "assignment") => if a.workflow_state == "published" { "active" } else { "unpublished" },
        (Some(a), "quiz") => if a.workflow_state == "available" { "active" } else { "unpublished" },
        // `DiscussionTopic#published?`; a delayed announcement isn't
        (Some(a), "discussion_topic") => if a.workflow_state == "unpublished" { "unpublished" } else { "active" },
        (Some(a), _) => if a.workflow_state == "active" { "active" } else { "unpublished" },
    };
    let title = match p("title") {
        Some(t) => t.to_string(),
        None => asset
            .as_ref()
            .and_then(|a| a.title.clone())
            .unwrap_or_else(|| "No title".to_string()),
    };
    let indent = match p("indent") {
        None => Some(Ok(0)),
        Some("") => None,
        // raises on the tag's insert, unless validation fails first
        Some(s) => Some(crate::api::raised::int4(crate::api::paginate::ruby_to_i128(s))),
    };
    let (url, new_tab) = if kind == "external_url" || is_tool {
        let url: Option<String> = match p("url") {
            None => None,
            Some(u) => match crate::ruby_uri::validate_url_with_encoding(pool, u).await? {
                Some(v) => Some(v),
                // `@tag&.valid?` fails: nothing is saved
                None => return Ok(web_status_json(&call, axum::http::StatusCode::BAD_REQUEST, invalid_url_errors())),
            },
        };
        let new_tab = cast_bool(p("new_tab"));
        (url, new_tab)
    } else {
        (None, None)
    };

    // `Lti::ToolFinder.from_url(url, context, preferred_tool_id: id.to_i)`, or a new tool (id 0).
    let tool = if is_tool && !is_message {
        let pref = p("id").map(ruby_to_i).filter(|n| *n != 0);
        tool_from_url(&perm, &course, url.as_deref(), pref).await?
    } else {
        None
    };
    let title = if is_tool && p("title").is_none() {
        tool.as_ref().map_or_else(|| "No title".to_string(), |t| t.name.clone())
    } else {
        title
    };
    let requested = p("position").map(crate::api::paginate::ruby_to_i128).filter(|n| *n > 0);
    let position = match requested {
        Some(n) => {
            let used = mdb::module_tag_positions(pool, cm.id).await?;
            // no stored position is past the column's range, so a larger
            // one is free and raises on the insert, which writes `position` first
            let mut target = crate::api::raised::int4(n).map_err(crate::api::raised::before_write)?;
            while used.contains(&target) {
                target += 1;
            }
            target
        }
        None => mdb::max_tag_position(pool, cm.id).await? + 1,
    };
    let indent = indent.transpose().map_err(crate::api::raised::before_write)?;

    let now = call.ctx.clock.now_naive();
    // Decided before the write, so a fallback can't make Rails add the tag again.
    let clear_topic_stream = match (&asset, kind.as_str()) {
        (Some(a), "discussion_topic") => topic_stream_clear(&cm, workflow_state).then_some(a.id),
        _ => None,
    };
    let content_id = if is_message {
        message_handler(pool, &course, p("id")).await?
    } else {
        Some(
            tool.as_ref()
                .map_or_else(|| asset.as_ref().map_or(0, |a| a.id), |t| t.id),
        )
    };
    let lookup_uuid = p("lti_resource_link_lookup_uuid").filter(|u| !u.trim().is_empty());
    let tool13 = tool.as_ref().filter(|t| t.lti_version == "1.3");
    let existing = match (tool13, lookup_uuid) {
        (Some(_), Some(uuid)) => canvas_db::lti_rows::find_resource_link_by_lookup_uuid(pool, "Course", course.id, uuid)
            .await?.map(|l| l.id),
        _ => None,
    };
    let mut tx = pool.begin().await?;
    let resource_link_id = match (tool13, existing) {
        (Some(tool), None) => {
            let custom = custom_params(call.params.value("item[custom_params]"));
            Some(
                module_resource_link(
                    &mut tx,
                    &course,
                    tool.id,
                    url.as_deref(),
                    lookup_uuid,
                    custom.as_deref(),
                    now,
                )
                .await?,
            )
        }
        _ => existing,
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
            position,
            indent,
            workflow_state,
        },
        now,
    )
    .await?;
    if let Some(ls) = &link_settings {
        mdb::set_tag_link_settings_conn(&mut tx, tag_id, ls).await?;
    }
    tx.commit().await.map_err(Fallback::after_write)?;
    let saved = [super::course_paces::SavedTag { id: tag_id, deleted: workflow_state == "deleted", position_changed: true }];
    super::course_paces::after_tag_saves(pool, &course, &saved, now).await?;
    if kind == "external_url" || (is_tool && !is_message) {
        let raw_prefs = mdb::user_preferences_raw(pool, me).await?;
        let mut prefs = super::update_item::decode_prefs_hash(raw_prefs.as_deref()).map_err(Fallback::after_write)?;
        super::update_item::update_module_link_default_tab(
            pool,
            me,
            &mut prefs,
            new_tab == Some(true),
            now,
        )
        .await
        .map_err(crate::api::Fallback::after_write)?;
    }
    if let Some(topic_id) = clear_topic_stream {
        crate::routes::discussions::clear_topic_stream_items(&call, pool, topic_id, now)
            .await
            .map_err(Fallback::after_write)?;
    }
    if let Some(a) = &asset {
        mdb::mark_could_be_locked(pool, table, &[a.id]).await?;
    }
    mdb::touch_context_modules(pool, &[cm.id], now).await?;
    // The message-handler exception skips the action's final course touch.
    if !is_message {
        mdb::touch_course(pool, course.id, now).await?;
    }
    if let Some(r) = recompute {
        r.run(&call, course.id, course.root_account_id).await?;
    }

    if is_message {
        // The web action fails rendering the saved item. The API has no such check.
        let message = if content_id.is_some() {
            "undefined method 'grants_right?' for an instance of Lti::MessageHandler"
        } else {
            "undefined method 'to_sym' for nil"
        };
        return Err(crate::after_write::page_exception(
            crate::after_write::RubyError {
                class: "NoMethodError",
                message: message.into(),
            },
            crate::page::error_pages::ErrorAt::new("Course", course.id, Some("modules")),
        ));
    }
    // Past this point the row exists: a fallback would make Rails add it again.
    // write-safety: every error arm below answers the 500 itself
    match render_added(&call, &course, &cm, &mut perm, tag_id, me, now).await {
        Ok(res) => Ok(res),
        Err(fb) => {
            tracing::error!(reason = fb.0, tag_id, "add_item render failed after write");
            Ok(call.error(ApiError::Status(axum::http::StatusCode::INTERNAL_SERVER_ERROR)))
        }
    }
}

/// `item = item.submittable_object if item.respond_to?(:submittable_object) && item.submittable_object`:
/// an assignment's quiz, topic or page is what the tag points at.
pub(super) async fn submittable(
    pool: &canvas_db::PgPool,
    kind: String,
    asset: Option<mdb::AddItemAsset>,
) -> Result<(String, Option<mdb::AddItemAsset>), Fallback> {
    if kind == "assignment"
        && let Some(a) = &asset
        && let Some((k, sub)) = mdb::submittable_asset(pool, a.id, a.submission_types.as_deref()).await?
    {
        return Ok((k.to_string(), Some(sub)));
    }
    Ok((kind, asset))
}

/// The new tag's stream callbacks on a topic. `clear_stream_items_if_module_is_unpublished`
/// (after_create) and `clear_discussion_stream_items` (`active` is the column default, so an
/// unpublished tag counts as a change from it) clear the topic's stream items.
/// `send_items_to_stream` needs a saved workflow change to `active`, which a new active tag
/// never has.
pub(super) fn topic_stream_clear(cm: &mdb::ContextModuleRow, tag_state: &str) -> bool {
    cm.workflow_state == "unpublished" || tag_state == "unpublished"
}

async fn render_added(
    call: &Call,
    course: &mdb::CourseRow,
    cm: &mdb::ContextModuleRow,
    perm: &mut ModPerm<'_>,
    tag_id: i64,
    me: i64,
    now: chrono::NaiveDateTime,
) -> Result<axum::response::Response, Fallback> {
    let body = added_tag_json(call, course, cm, perm, tag_id, me, now, true).await?;
    Ok(web_json(call, body))
}

/// `@tag.as_json` with the module item fields `add_item` (and, without
/// `is_cyoe_able`, `duplicate`) merge into `content_tag`.
#[allow(clippy::too_many_arguments)]
pub(super) async fn added_tag_json(
    call: &Call,
    course: &mdb::CourseRow,
    cm: &mdb::ContextModuleRow,
    perm: &mut ModPerm<'_>,
    tag_id: i64,
    me: i64,
    now: chrono::NaiveDateTime,
    with_cyoe: bool,
) -> Result<Value, Fallback> {
    let pool = call.ctx.app.db.default_pool();
    let tag = mdb::content_tags_by_ids(pool, &[tag_id])
        .await?
        .into_iter()
        .next()
        .ok_or(Fallback::AFTER_WRITE)?;
    let all_mods = mdb::course_modules(pool, course.id, true).await?;
    let data = load_fragment_data(
        pool,
        perm,
        course,
        Some(me),
        false,
        true,
        false,
        false,
        false,
        std::slice::from_ref(&tag),
        &all_mods,
    )
    .await?;

    let details = content_details_json(call, course, cm, &tag, me, now, false).await?;
    let asg = item_assignment(&tag, &data);
    let publish_at = item_publish_at(Some(&tag), &data);
    let can_manage_assign_to = match tag.content_type_str() {
        "ExternalUrl" | "ContextModuleSubHeader" => Value::Null,
        _ => Value::Bool(item_can_manage_assign_to(&tag, &data)),
    };
    let quiz_lti = tag.content_type_str() == "Assignment" && asg.is_some_and(|a| a.quiz_lti);
    let mut body = content_tag_as_json(&tag, quiz_lti)?;
    let inner = body["content_tag"].as_object_mut().expect("content_tag_as_json nests an object");
    let extra = json!({
        "publishable": item_publishable(Some(&tag), &data),
        "published": tag.active(),
        "publishable_id": publishable_id_json(&tag, &data),
        "unpublishable": item_unpublishable(Some(&tag), &data),
        "publish_at": if publish_at.is_empty() { Value::Null } else { Value::String(publish_at) },
        "graded": item_graded(&tag, &data),
        "content_details": details,
        "assignment_id": asg.map(|a| a.id),
        "is_checkpointed": asg.map(|a| a.has_sub_assignments),
        "is_cyoe_able": item_cyoe_able(&tag, &data),
        "is_duplicate_able": item_duplicate_able(&tag, &data),
        "can_manage_assign_to": can_manage_assign_to,
    });
    if let Value::Object(mut m) = extra {
        if !with_cyoe {
            m.retain(|k, _| k != "is_cyoe_able");
        }
        inner.extend(m);
    }
    Ok(body)
}

/// `module_item_publishable_id`: page url, content id, or the tag id (integers stay integers).
fn publishable_id_json(tag: &mdb::ContentTagRow, data: &super::html_fragments::FragmentData) -> Value {
    let s = item_publishable_id(Some(tag), data);
    match tag.content_type_str() {
        "WikiPage" => Value::String(s),
        _ => s.parse::<i64>().map(Value::from).unwrap_or(Value::String(s)),
    }
}

/// `Api::V1::ContextModule#content_details(tag, current_user)` via the module item serializer.
pub(super) async fn content_details_json(
    call: &Call,
    course: &mdb::CourseRow,
    cm: &mdb::ContextModuleRow,
    tag: &mdb::ContentTagRow,
    me: i64,
    now: chrono::NaiveDateTime,
    for_admin: bool,
) -> Result<Value, Fallback> {
    let pool = call.ctx.app.db.default_pool();
    let domain_root = call.ctx.domain_root_account.id;
    let need = ModuleNeed {
        course_id: course.id,
        modules: vec![cm.id],
        tags: vec![tag.id],
        viewer: Some(me),
        include_content_details: true,
        include_estimated_durations: false,
        load_module_tags: false,
        include_unpublished_tags: true,
        filter_da: false,
        da_user_ids: vec![],
    };
    let mut mrows = ModuleRows::load(pool, &need, domain_root, now).await?;
    mrows.thumbnail_host = super::default_host(&call.ctx);
    mrows.thumbnail_protocol = crate::routes::context_pages::protocol(call.ctx.app.test_mode);
    let (mut gscope, cw_scope) = match &mrows.assignment_rows {
        Some(ar) => ar.policy_scopes(Some(me), domain_root),
        None => (GroupScope::default(), Default::default()),
    };
    gscope.users.push(UserId(me));
    gscope.courses.push(CourseId(course.id));
    let mut ser_perm = ModPerm::load(
        call,
        gscope,
        mrows.assignment_rows.as_ref().map(|_| &cw_scope),
        &[cm.id],
        &[tag.id],
    )
    .await?;
    let enc_key = encryption_key(call)?;
    let jwt_key = jwt_encryption_key()?;
    let origin = call.origin.clone();
    let obj: Result<Map<String, Value>, Fallback> = ser_perm
        .ask(|p| {
            let base_view = mrows.assignment_rows.as_ref().map(|ar| View {
                p,
                rows: &ar.base,
                viewer: Some(me),
                domain_root,
                origin: &origin,
            });
            let av = mrows.assignment_rows.as_ref().zip(base_view.as_ref()).map(|(ar, v)| {
                AssignmentView { view: v, rows: ar, encryption_key: enc_key, jwt_key }
            });
            let mv = ModuleView {
                p,
                rows: &mrows,
                assignment_view: av,
                viewer: Some(me),
                domain_root,
                origin: &origin,
                now,
            };
            mv.content_details(tag, cm, for_admin).map_err(Fallback::from)
        })
        .await?;
    Ok(Value::Object(obj?))
}

pub(super) async fn tool_from_url(
    perm: &ModPerm<'_>,
    course: &mdb::CourseRow,
    url: Option<&str>,
    preferred: Option<i64>,
) -> Result<Option<canvas_db::lti_rows::ExternalToolRow>, Fallback> {
    let controls = perm
        .account_feature_enabled(course.root_account_id, "lti_registrations_next")
        .await?;
    crate::routes::lti::tool_finder::course_tag_tool(perm.env.pool, course, url, preferred, controls).await
}

pub(super) async fn message_handler(
    pool: &canvas_db::PgPool,
    course: &mdb::CourseRow,
    raw: Option<&str>,
) -> Result<Option<i64>, Fallback> {
    let Some(id) = raw.and_then(crate::api::find::where_id) else { return Ok(None) };
    let accounts = canvas_db::lti_rows::account_chain(pool, course.account_id).await?;
    let ids = accounts.iter().map(|a| a.id).collect::<Vec<_>>();
    let proxies = canvas_db::lti_rows::find_proxies_for_context(pool, "Course", course.id, &ids, true).await?;
    let active = proxies.iter().map(|p| p.id).collect::<Vec<_>>();
    Ok(mdb::module_message_handler(pool, id, &active).await?)
}

/// `Lti::DeepLinkingUtil.validate_custom_params`: only scalar values survive.
fn custom_params(param: Option<&Param>) -> Option<String> {
    let mut value = match param? {
        Param::Str(raw) => serde_json::from_str::<Value>(raw).ok()?,
        param => param.to_json(),
    };
    value.as_object_mut()?.retain(|_, v| !v.is_array() && !v.is_object());
    Some(value.to_string())
}

pub(super) async fn module_resource_link(
    conn: &mut canvas_db::PgConnection,
    course: &mdb::CourseRow,
    tool_id: i64,
    url: Option<&str>,
    lookup_uuid: Option<&str>,
    custom: Option<&str>,
    now: chrono::NaiveDateTime,
) -> Result<i64, Fallback> {
    let link = canvas_db::lti_gates_rows::NewLink {
        tool_id,
        root_account_id: course.root_account_id,
        url,
        title: None,
        custom,
    };
    canvas_db::lti_gates_rows::insert_course_link_in(conn, course.id, &link, lookup_uuid, now)
        .await
        .map_err(crate::api::raised::db_err)
}
