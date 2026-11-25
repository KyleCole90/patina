//! `ContextModulesController` web write actions:
//! - `POST /courses/:course_id/modules` (`create`)
//! - `POST /courses/:course_id/modules/:module_id/reorder` (`reorder_items`)
//! - `POST /courses/:course_id/modules/:id` and `/modules/items/:id` with `_method=delete`

use std::collections::{HashMap, HashSet};

use canvas_db::modules_rows::{self as mdb, ContentTagRow, ContextModuleRow, CourseRow, uniq_i64};
use canvas_policy::enrollment_facts::GroupScope;
use canvas_policy::ids::{CourseId, UserId};
use serde_json::{Value, json};

use super::web_actions::{
    content_tag_as_json, context_module_as_json, destroy_module_action, remove_item_action,
};
use super::{
    ModPerm, Outcome, check_english, course_has_course_paces_setting, find_course, parse_id,
    redirect_302, require_web_user, wants_json, web_json, web_unauthorized,
};
use crate::api::params::Param;
use crate::api::{ApiError, Call, Fallback};

/// Rails routes `POST /modules/:id` only through the `_method` override.
pub(crate) async fn module_method_override_action(
    call: Call,
    raw_course: String,
    raw_module: String,
    lang: Option<String>,
    accept: Option<String>,
) -> Outcome {
    match call.params.get("_method").map(str::to_ascii_lowercase).as_deref() {
        Some("delete") => destroy_module_action(call, raw_course, raw_module, lang, accept).await,
        Some("put" | "patch") => Err(Fallback("context_modules#update web write")),
        _ => Err(Fallback("POST /modules/:id without _method override")),
    }
}

pub(crate) async fn item_method_override_action(
    call: Call,
    raw_course: String,
    raw_id: String,
    lang: Option<String>,
) -> Outcome {
    match call.params.get("_method").map(str::to_ascii_lowercase).as_deref() {
        Some("delete") => remove_item_action(call, raw_course, raw_id, lang).await,
        Some("put" | "patch") => Err(Fallback("context_modules#update_item web write")),
        _ => Err(Fallback("POST /modules/items/:id without _method override")),
    }
}

/// `POST /courses/:course_id/modules` (`ContextModulesController#create`).
pub(crate) async fn create_module_action(
    call: Call,
    raw_course: String,
    lang: Option<String>,
    accept: Option<String>,
) -> Outcome {
    require_web_user(&call)?;
    let course = match find_course(&call, &raw_course).await? {
        Ok(c) => c,
        Err(res) => return Ok(res),
    };
    check_english(&call, lang.as_deref(), Some(&course)).await?;

    let me = call.ctx.login.as_ref().map(|l| l.user.id);
    let scope = GroupScope {
        users: me.into_iter().map(UserId).collect(),
        courses: vec![CourseId(course.id)],
        ..Default::default()
    };
    let mut perm = ModPerm::load(&call, scope, None, &[], &[]).await?;
    let can_create = perm
        .ask(|p| {
            me.is_some()
                && p.grants(
                    &p.facts.courses[&CourseId(course.id)],
                    me.map(UserId),
                    "manage_course_content_add",
                )
        })
        .await?;
    let is_json = wants_json(accept.as_deref());
    if !can_create {
        return web_unauthorized(&call, is_json);
    }
    if course_has_course_paces_setting(&course) {
        return Err(Fallback("context_modules#create with course_paces"));
    }
    for key in [
        "unlock_at",
        "publish_final_grade",
        "requirement_count",
        "completion_requirements",
        "prerequisites",
    ] {
        let value = call.params.value(&format!("context_module[{key}]"));
        if value.is_some_and(|v| !is_default_module_param(key, v)) {
            return Err(Fallback("context_modules#create complex params"));
        }
    }
    // Rails saves a blank name (no presence validation here); not modeled.
    let Some(name) = call
        .params
        .get("context_module[name]")
        .filter(|n| !n.trim().is_empty())
    else {
        return Err(Fallback("context_modules#create blank or missing name"));
    };
    let require_seq = call
        .params
        .has("context_module[require_sequential_progress]")
        .then(|| call.params.boolean("context_module[require_sequential_progress]"));

    let pool = call.ctx.app.db.default_pool();
    let now = call.ctx.clock.now_naive();
    let max_pos = mdb::max_module_position(pool, course.id).await?;
    let empty_prereqs = mdb::dump_prerequisites(&[]);
    let empty_reqs = mdb::dump_completion_requirements(&[]);
    let created = mdb::insert_context_module(
        pool,
        course.id,
        course.root_account_id,
        name,
        max_pos + 1,
        None,
        require_seq,
        Some(&empty_prereqs),
        Some(&empty_reqs),
        None,
        None,
        now,
    )
    .await?;
    mdb::touch_course(pool, course.id, now).await?;

    if !is_json {
        let loc = format!("{}/courses/{}/modules", call.origin, course.id);
        return redirect_302(&loc, true);
    }
    let body = module_with_tags_and_perms(&call, &course, &created, me).await?;
    Ok(web_json(&call, body))
}

/// `POST /courses/:course_id/modules/:module_id/reorder` (`ContextModulesController#reorder_items`).
pub(crate) async fn reorder_items_action(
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
    let module_id = parse_id(&raw_module, "non-numeric context_module_id")?;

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
    let can_update = perm
        .ask(|p| p.grants(p.context_module(cm.id), me.map(UserId), "update"))
        .await?;
    if !can_update {
        return web_unauthorized(&call, wants_json(accept.as_deref()));
    }
    if course_has_course_paces_setting(&course) {
        return Err(Fallback("context_modules#reorder_items with course_paces"));
    }

    // Rails: `params[:order].split(",").map(&:to_i)` (raises on a missing order).
    let Some(raw_order) = call.params.get("order") else {
        return Err(Fallback("reorder_items missing order"));
    };
    let order: Vec<i64> = raw_order.split(',').map(ruby_to_i).collect();

    let tags_by_id: HashMap<i64, ContentTagRow> = mdb::content_tags_by_ids(pool, &order)
        .await?
        .into_iter()
        .filter(|t| {
            t.context_id == course.id
                && t.context_type == "Course"
                && t.tag_type.as_deref() == Some("context_module")
                && !t.deleted()
        })
        .map(|t| (t.id, t))
        .collect();
    let mut seen = HashSet::new();
    let items: Vec<&ContentTagRow> = order
        .iter()
        .filter(|id| seen.insert(**id))
        .filter_map(|id| tags_by_id.get(id))
        .collect();

    let affected_mod_ids = uniq_i64(
        tags_by_id
            .values()
            .filter_map(|t| t.context_module_id)
            .chain([cm.id]),
    );

    // `update_module_item_submissions` recomputes submissions when a graded
    // item moves out of a module with active overrides.
    for t in &items {
        if t.context_module_id != Some(cm.id)
            && matches!(t.content_type_str(), "Assignment" | "Quizzes::Quiz" | "DiscussionTopic")
        {
            let old = t.context_module_id.into_iter().chain([cm.id]).collect::<Vec<_>>();
            if mdb::modules_have_active_overrides(pool, &old).await? {
                return Err(Fallback("reorder_items cross-module move with overrides"));
            }
        }
    }

    let now = call.ctx.clock.now_naive();
    let mut changed: Vec<&ContentTagRow> = Vec::new();
    for (idx, item) in items.iter().enumerate() {
        let pos = (idx + 1) as i32;
        if item.position != Some(pos) || item.context_module_id != Some(cm.id) {
            mdb::update_tag_position_and_module(pool, item.id, pos, cm.id, now).await?;
            changed.push(item);
        }
    }
    mdb::touch_context_modules(pool, &affected_mod_ids, now).await?;
    mark_could_be_locked(pool, &changed).await?;
    mdb::touch_course(pool, course.id, now).await?;

    let body = module_with_tags_and_perms(&call, &course, &cm, me).await?;
    Ok(web_json(&call, body))
}

/// Ruby `String#to_i` for one comma-separated piece: leading digits, else 0.
fn ruby_to_i(s: &str) -> i64 {
    let s = s.trim_start();
    let (neg, rest) = match s.as_bytes().first() {
        Some(b'-') => (true, &s[1..]),
        Some(b'+') => (false, &s[1..]),
        _ => (false, s),
    };
    let digits: String = rest.chars().take_while(char::is_ascii_digit).collect();
    let n = digits.parse::<i64>().unwrap_or(0);
    if neg { -n } else { n }
}

/// `@module.as_json(include: :content_tags, methods: :workflow_state, permissions: {...})`.
async fn module_with_tags_and_perms(
    call: &Call,
    course: &CourseRow,
    cm: &ContextModuleRow,
    me: Option<i64>,
) -> Result<Value, Fallback> {
    let pool = call.ctx.app.db.default_pool();
    let cm = mdb::context_modules_by_ids(pool, &[cm.id])
        .await?
        .into_iter()
        .next()
        .ok_or(Fallback("module vanished after write"))?;
    let mut val = context_module_as_json(&cm)?;
    // `has_many :content_tags, -> { order(position, title) }`: deleted tags included.
    let tags = mdb::module_all_tags_ordered(pool, cm.id).await?;
    // Nested `include: :content_tags` serializes attributes only (no `quiz_lti`).
    let mut tags_json = Vec::with_capacity(tags.len());
    for t in &tags {
        let mut tag = content_tag_as_json(t, false)?;
        if let Some(inner) = tag.get_mut("content_tag").and_then(Value::as_object_mut) {
            inner.remove("quiz_lti");
        }
        tags_json.push(tag);
    }

    let scope = GroupScope {
        users: me.into_iter().map(UserId).collect(),
        courses: vec![CourseId(course.id)],
        ..Default::default()
    };
    let mut perm = ModPerm::load(call, scope, None, &[cm.id], &[]).await?;
    let rights = [
        "read",
        "read_as_admin",
        "create",
        "update",
        "delete",
        "view_unpublished_items",
        "manage_assign_to",
    ];
    let granted = perm
        .ask(|p| {
            let m = p.context_module(cm.id);
            rights.map(|r| p.grants(m, me.map(UserId), r))
        })
        .await?;
    let perms: serde_json::Map<String, Value> = rights
        .iter()
        .zip(granted)
        .map(|(r, g)| ((*r).to_string(), json!(g)))
        .collect();

    if let Some(obj) = val.get_mut("context_module").and_then(Value::as_object_mut) {
        obj.insert("content_tags".into(), Value::Array(tags_json));
        obj.insert("permissions".into(), Value::Object(perms));
    }
    Ok(val)
}

/// `ContentTag.update_could_be_locked(tags)`.
async fn mark_could_be_locked(
    pool: &canvas_db::PgPool,
    tags: &[&ContentTagRow],
) -> Result<(), Fallback> {
    let mut by_table: HashMap<&'static str, Vec<i64>> = HashMap::new();
    for t in tags {
        let Some(cid) = t.content_id else { continue };
        let table = match t.content_type_str() {
            "Assignment" => "assignments",
            "Attachment" => "attachments",
            "DiscussionTopic" => "discussion_topics",
            "Quizzes::Quiz" => "quizzes",
            "WikiPage" => "wiki_pages",
            _ => continue,
        };
        by_table.entry(table).or_default().push(cid);
    }
    for (table, ids) in by_table {
        mdb::mark_could_be_locked(pool, table, &uniq_i64(ids)).await?;
    }
    Ok(())
}

/// A value the new-module form sends that leaves the row as if the key were
/// absent: Rails' before_save sets prerequisites and completion_requirements
/// to `[]`, a blank `requirement_count` or `unlock_at` is nil, and a false
/// `publish_final_grade` leaves `completion_events` nil.
fn is_default_module_param(key: &str, v: &Param) -> bool {
    let blank = matches!(v, Param::Null) || matches!(v, Param::Str(s) if s.is_empty());
    match key {
        "unlock_at" | "requirement_count" | "prerequisites" => blank,
        "completion_requirements" => blank || matches!(v, Param::Hash(h) if h.is_empty()),
        "publish_final_grade" => {
            matches!(v, Param::Null | Param::Bool(false))
                || matches!(v, Param::Str(s) if s == "false" || s == "0")
        }
        _ => false,
    }
}
