//! `POST /courses/:course_id/modules/:context_module_id/items`
//! (`ContextModulesController#add_item`, which calls `ContextModule#add_item`).
//!
//! Ported item types: pages, files, assignments (not quiz/discussion/page
//! backed), classic quizzes, external URLs and text headers. Discussions
//! (stream item callbacks), external tools (LTI lookups) and anything that
//! triggers `SubmissionLifecycleManager` or course pace syncs fall back.

use canvas_db::modules_rows::{self as mdb, NewModuleTag};
use canvas_policy::enrollment_facts::GroupScope;
use canvas_policy::ids::{CourseId, UserId};
use canvas_serializers::assignment::AssignmentView;
use canvas_serializers::context_module::{ModuleItemArgs, ModuleNeed, ModuleRows, ModuleView};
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
    web_status_json, web_unauthorized, web_unauthorized_in,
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

/// `validates_as_url` (`CanvasHttp.validate_url`) for URLs it stores unchanged.
/// `validates_as_url :url` on a module item's url: the value the save
/// writes back, or `None` for "is not a valid URL".
pub(super) fn validated_url(raw: &str) -> Result<Option<String>, Fallback> {
    match crate::ruby_uri::validate_url(raw) {
        crate::ruby_uri::Checked::Valid(v) => Ok(Some(v)),
        crate::ruby_uri::Checked::Invalid => Ok(None),
        crate::ruby_uri::Checked::Unported(why) => Err(Fallback(why)),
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
    let module_id = parse_id(&raw_module, "non-numeric module id")?;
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
        "lti/message_handler" => return Err(Fallback("add_item lti message handler")),
        "context_external_tool" | "external_tool" => None,
        _ => None,
    };
    let is_tool = matches!(kind.as_str(), "context_external_tool" | "external_tool");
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
    let tableless = matches!(
        kind.as_str(),
        "external_url" | "context_module_sub_header" | "context_external_tool" | "external_tool"
    );
    if !tableless && asset.is_none() {
        return Ok(web_status_json(
            &call,
            axum::http::StatusCode::BAD_REQUEST,
            json!({"error": "Could not find item to tag"}),
        ));
    }
    let from_assignment = kind == "assignment";
    let (kind, asset) = submittable(pool, kind, asset).await?;
    if from_assignment && kind == "wiki_page" {
        // the response's `content_details` for a graded page, checked before the write
        return Err(Fallback("add_item graded wiki_page content_details"));
    }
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
            Some(u) => match validated_url(u)? {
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
    let tool = if is_tool {
        let pref = p("id").map(ruby_to_i).filter(|n| *n != 0);
        tool_from_url_simple(pool, &course, url.as_deref(), pref).await?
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
        (Some(a), "discussion_topic") => topic_stream_clear(&call, &cm, workflow_state).await?.then_some(a.id),
        _ => None,
    };
    let tag_id = mdb::insert_module_tag(
        pool,
        &NewModuleTag {
            course_id: course.id,
            root_account_id: course.root_account_id,
            module_id: cm.id,
            content_id: tool.as_ref().map_or_else(|| asset.as_ref().map_or(0, |a| a.id), |t| t.id),
            content_type,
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
        mdb::set_tag_link_settings(pool, tag_id, ls).await?;
    }
    let saved = [super::course_paces::SavedTag { id: tag_id, deleted: workflow_state == "deleted", position_changed: true }];
    super::course_paces::after_tag_saves(pool, &course, &saved, now).await?;
    if kind == "external_url" || is_tool {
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
        canvas_db::discussions_store::delete_topic_stream_items(pool, topic_id).await?;
    }
    if let Some(a) = &asset {
        mdb::mark_could_be_locked(pool, table, &[a.id]).await?;
    }
    mdb::touch_context_modules(pool, &[cm.id], now).await?;
    mdb::touch_course(pool, course.id, now).await?;
    if let Some(r) = recompute {
        r.run(&call, course.id, course.root_account_id).await?;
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
pub(super) async fn topic_stream_clear(
    call: &Call,
    cm: &mdb::ContextModuleRow,
    tag_state: &str,
) -> Result<bool, Fallback> {
    let clear = cm.workflow_state == "unpublished" || tag_state == "unpublished";
    if clear && !call.ctx.app.test_mode {
        return Err(Fallback("add_item topic stream clear outside test mode"));
    }
    Ok(clear)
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

    let details = content_details_json(call, course, cm, &tag, me, now).await?;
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
async fn content_details_json(
    call: &Call,
    course: &mdb::CourseRow,
    cm: &mdb::ContextModuleRow,
    tag: &mdb::ContentTagRow,
    me: i64,
    now: chrono::NaiveDateTime,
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
    let includes = vec!["content_details".to_string()];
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
            mv.module_item_json(&ModuleItemArgs {
                tag_id: tag.id,
                module_id: Some(cm.id),
                progression: None,
                includes: &includes,
                can_view_published: Some(true),
                can_have_estimated_time: false,
                frame_external_urls: false,
                only: None,
                for_admin: false,
            })
            .map_err(Fallback::from)
        })
        .await?;
    Ok(obj?.remove("content_details").unwrap_or_else(|| json!({})))
}

/// `ContextExternalTool#matches_host?`: the tool's domain, or its URL's host.
fn tool_matches_host(t: &canvas_db::lti_rows::ExternalToolRow, url: &str) -> bool {
    fn host_port(u: &str) -> Option<String> {
        let rest = u.split_once("://").map_or(u, |(_, r)| r);
        let end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
        let hp = &rest[..end];
        let hp = hp.rsplit_once('@').map_or(hp, |(_, h)| h);
        Some(hp.to_ascii_lowercase()).filter(|s| !s.is_empty())
    }
    let Some(target) = host_port(url) else { return false };
    let target_host = target.split(':').next().unwrap_or("").to_string();
    if let Some(d) = t.domain.as_deref().filter(|d| !d.trim().is_empty()) {
        let d = d.to_ascii_lowercase().replace("http://", "").replace("https://", "");
        if format!(".{target}").ends_with(&format!(".{d}")) {
            return true;
        }
    }
    t.url
        .as_deref()
        .filter(|u| !u.is_empty())
        .and_then(host_port)
        .is_some_and(|h| h.split(':').next() == Some(target_host.as_str()))
}

/// `ContextExternalTool.standardize_url`: scheme added when missing, scheme and host
/// lowercased, default port dropped, empty path as `/`, query params sorted.
/// `None` for input this port doesn't normalize like Addressable (escapes, non-ASCII).
fn standardize_url(raw: &str) -> Option<(String, String, Vec<String>)> {
    let u: String = raw.chars().filter(|c| !c.is_whitespace()).collect();
    if u.is_empty() || !u.is_ascii() || u.contains('%') || u.contains('#') {
        return None;
    }
    let u = if u.contains("://") { u } else { format!("http://{u}") };
    let (scheme, rest) = u.split_once("://")?;
    let scheme = scheme.to_ascii_lowercase();
    let (hostport, path_q) = match rest.find('/') {
        Some(i) => (&rest[..i], &rest[i..]),
        None => match rest.find('?') {
            Some(i) => (&rest[..i], &rest[i..]),
            None => (rest, ""),
        },
    };
    if hostport.contains('@') {
        return None;
    }
    let mut hp = hostport.to_ascii_lowercase();
    if (scheme == "http" && hp.ends_with(":80")) || (scheme == "https" && hp.ends_with(":443")) {
        hp.truncate(hp.rfind(':')?);
    }
    let (path, query) = match path_q.split_once('?') {
        Some((p, q)) => (p, q),
        None => (path_q, ""),
    };
    let path = if path.is_empty() && matches!(scheme.as_str(), "http" | "https") { "/" } else { path };
    let mut params: Vec<String> = query.split('&').filter(|p| !p.is_empty()).map(str::to_string).collect();
    params.sort();
    Some((format!("{scheme}://{hp}{path}"), hp, params))
}

/// `ContextExternalTool#matches_url?` (exact, or ignoring request params the tool lacks).
fn tool_matches_url(t: &canvas_db::lti_rows::ExternalToolRow, url: &str, exact: bool) -> Option<bool> {
    let Some(tool_url) = t.url.as_deref().filter(|u| !u.is_empty()) else { return Some(false) };
    let (tb, _, tq) = standardize_url(tool_url)?;
    let (ub, _, uq) = standardize_url(url)?;
    if exact {
        return Some(tb == ub && tq == uq);
    }
    let kept: Vec<String> = uq.into_iter().filter(|p| tq.contains(p)).collect();
    Some(tb == ub && kept == tq)
}

/// `Lti::ToolFinder.from_url(url, context, preferred_tool_id:)` when every active tool in
/// the context chain is LTI 1.1 (1.3 tools bring context controls and resource links,
/// which are the LTI area's). Tools sort as Rails' `potential_matching_tools` does:
/// non-duplicate first, closer context, more specific domain, preferred id. Rails has no
/// further tiebreak, so a tie between matching tools falls back.
pub(crate) async fn tool_from_url_simple(
    pool: &canvas_db::PgPool,
    course: &mdb::CourseRow,
    url: Option<&str>,
    preferred: Option<i64>,
) -> Result<Option<canvas_db::lti_rows::ExternalToolRow>, Fallback> {
    let chain = canvas_db::lti_rows::account_chain(pool, course.account_id).await?;
    let account_ids: Vec<i64> = chain.iter().map(|a| a.id).collect();
    let tools =
        canvas_db::lti_rows::list_active_tools_for_contexts(pool, &[course.id], &account_ids, &[])
            .await?;
    if tools.iter().any(|t| t.lti_version != "1.1") {
        return Err(Fallback("add_item external tool LTI 1.3 in context"));
    }
    let pref = preferred.and_then(|id| tools.iter().find(|t| t.id == id));
    let Some(url) = url.filter(|u| !u.is_empty()) else {
        return Ok(pref.cloned());
    };
    if let Some(p) = pref {
        if tool_matches_host(p, url) {
            return Ok(Some(p.clone()));
        }
    }
    let ctx_rank = |t: &canvas_db::lti_rows::ExternalToolRow| -> usize {
        match t.context_type.as_deref() {
            Some("Course") => 0,
            _ => t
                .context_id
                .and_then(|cid| account_ids.iter().position(|a| *a == cid))
                .map_or(usize::MAX, |i| i + 1),
        }
    };
    let key = |t: &canvas_db::lti_rows::ExternalToolRow| {
        let dup = t.identity_hash.as_deref() == Some("duplicate");
        let prec = match t.domain.as_deref() {
            Some(d) => 25 - d.split('.').count() as i64,
            None if t.url.is_some() => 25,
            None => 26,
        };
        (dup, ctx_rank(t), prec, Some(t.id) != preferred)
    };
    for stage in 0..3 {
        let mut hits = Vec::new();
        for t in &tools {
            let m = match stage {
                0 => tool_matches_url(t, url, true),
                1 => tool_matches_url(t, url, false),
                _ => Some(t.domain.as_deref().is_some_and(|d| !d.is_empty()) && {
                    let mut only_domain = t.clone();
                    only_domain.url = None;
                    tool_matches_host(&only_domain, url)
                }),
            };
            match m {
                None => return Err(Fallback("add_item external tool url normalization")),
                Some(true) => hits.push(t),
                Some(false) => {}
            }
        }
        if hits.is_empty() {
            continue;
        }
        hits.sort_by_key(|t| key(t));
        if hits.len() > 1 && key(hits[0]) == key(hits[1]) {
            return Err(Fallback("add_item external tool ambiguous match"));
        }
        return Ok(Some(hits[0].clone()));
    }
    Ok(None)
}
