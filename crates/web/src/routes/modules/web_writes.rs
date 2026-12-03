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
        Some("put" | "patch") => update_module_action(call, raw_course, raw_module, lang, accept).await,
        _ => Err(Fallback("POST /modules/:id without _method override")),
    }
}

pub(crate) async fn item_method_override_action(
    call: Call,
    raw_course: String,
    raw_id: String,
    lang: Option<String>,
    accept: Option<String>,
) -> Outcome {
    match call.params.get("_method").map(str::to_ascii_lowercase).as_deref() {
        Some("delete") => remove_item_action(call, raw_course, raw_id, lang).await,
        Some("put" | "patch") => {
            super::update_item::update_item_action(call, raw_course, raw_id, lang, accept).await
        }
        // write-safety: the write is in the other arm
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
    let p = |k: &str| call.params.value(&format!("context_module[{k}]"));
    // Rails saves a blank name (no presence validation here); not modeled.
    let Some(name) = call
        .params
        .get("context_module[name]")
        .filter(|n| !n.trim().is_empty())
    else {
        return Err(Fallback("context_modules#create blank or missing name"));
    };
    let unlock_at = match p("unlock_at") {
        None => None,
        Some(v) if is_default_module_param("unlock_at", v) => None,
        Some(Param::Str(t)) => Some(
            chrono::DateTime::parse_from_rfc3339(t)
                .map_err(|_| Fallback("context_modules#create unlock_at value"))?
                .naive_utc(),
        ),
        Some(_) => return Err(Fallback("context_modules#create unlock_at value")),
    };
    let require_seq = call
        .params
        .has("context_module[require_sequential_progress]")
        .then(|| call.params.boolean("context_module[require_sequential_progress]"));
    let completion_events: Option<String> = match p("publish_final_grade") {
        None => None,
        Some(v) => {
            let on = match v {
                Param::Bool(b) => *b,
                Param::Null => false,
                Param::Str(s) | Param::Num(s) => matches!(
                    s.to_ascii_lowercase().as_str(),
                    "yes" | "y" | "true" | "t" | "on" | "1"
                ),
                _ => return Err(Fallback("context_modules#create publish_final_grade shape")),
            };
            on.then(|| "publish_final_grade".to_string())
        }
    };
    let requirement_count: Option<i32> = match p("requirement_count") {
        None | Some(Param::Null) => None,
        Some(Param::Str(s) | Param::Num(s)) if s.is_empty() => None,
        Some(Param::Str(s) | Param::Num(s)) if s.bytes().all(|b| b.is_ascii_digit()) => {
            Some(s.parse::<i32>().map_err(|_| Fallback("requirement_count range"))?)
        }
        Some(_) => return Err(Fallback("context_modules#create requirement_count value")),
    };

    let pool = call.ctx.app.db.default_pool();
    let now = call.ctx.clock.now_naive();
    let max_pos = mdb::max_module_position(pool, course.id).await?;
    let my_pos = max_pos + 1;

    let new_prereqs: Vec<mdb::Prerequisite> = match p("prerequisites") {
        None | Some(Param::Null) => vec![],
        Some(Param::Str(s)) => {
            let modules = mdb::not_deleted_module_names_positions(pool, course.id).await?;
            let names: HashMap<i64, Option<String>> =
                modules.iter().map(|(id, n, _)| (*id, n.clone())).collect();
            let positions: HashMap<i64, i32> =
                modules.iter().map(|(id, _, pos)| (*id, pos.unwrap_or(0))).collect();
            let mut res = vec![];
            for piece in s.split(',') {
                let Some(id) = module_ref_id(piece) else { continue };
                let Some(n) = names.get(&id) else { continue };
                let Some(n) = n else {
                    return Err(Fallback("context_modules#create prerequisite without name"));
                };
                if positions.get(&id).copied().unwrap_or(0) < my_pos {
                    res.push(mdb::Prerequisite {
                        id,
                        kind: "context_module".into(),
                        name: Some(n.clone()),
                    });
                }
            }
            res
        }
        Some(_) => return Err(Fallback("context_modules#create prerequisites shape")),
    };
    let prereqs_yaml = mdb::dump_prerequisites(&new_prereqs);
    // A newly created module has no tags yet, so confirm_valid_requirements yields [].
    let empty_reqs = mdb::dump_completion_requirements(&[]);
    let created = mdb::insert_context_module(
        pool,
        course.id,
        course.root_account_id,
        name,
        my_pos,
        unlock_at,
        require_seq,
        Some(&prereqs_yaml),
        Some(&empty_reqs),
        completion_events.as_deref(),
        requirement_count,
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

/// `POST /courses/:course_id/modules/reorder` (`ContextModulesController#reorder`).
pub(crate) async fn reorder_modules_action(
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
    let is_json = wants_json(accept.as_deref());

    let pool = call.ctx.app.db.default_pool();
    let me = call.ctx.login.as_ref().map(|l| l.user.id);
    let scope = GroupScope {
        users: me.into_iter().map(UserId).collect(),
        courses: vec![CourseId(course.id)],
        ..Default::default()
    };
    let mut perm = ModPerm::load(&call, scope, None, &[], &[]).await?;
    let can_update = perm
        .ask(|p| {
            p.grants(
                &p.facts.courses[&CourseId(course.id)],
                me.map(UserId),
                "manage_course_content_edit",
            )
        })
        .await?;
    if !can_update {
        return web_unauthorized(&call, is_json);
    }
    if course_has_course_paces_setting(&course) {
        return Err(Fallback("context_modules#reorder with course_paces"));
    }
    let Some(raw_order) = call.params.get("order") else {
        return Err(Fallback("context_modules#reorder missing order"));
    };
    let order_ids: Vec<i64> = raw_order
        .split(',')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ruby_to_i)
        .collect();

    let now = call.ctx.clock.now_naive();
    let mut tx = pool.begin().await.map_err(|_| Fallback("db tx"))?;
    let existing = mdb::course_modules_not_deleted_conn(&mut tx, course.id).await?;
    if existing.is_empty() {
        tx.commit().await?;
        return Ok(web_json(&call, Value::Array(vec![])));
    }
    let existing_by_id: HashMap<i64, &mdb::ContextModuleRow> =
        existing.iter().map(|m| (m.id, m)).collect();

    // `acts_as_list#update_order`: ordered IDs first, then any remaining non-deleted modules.
    let mut ordered_ids: Vec<i64> = Vec::with_capacity(existing.len());
    let mut seen: std::collections::HashSet<i64> = std::collections::HashSet::new();
    for id in order_ids {
        if existing_by_id.contains_key(&id) && seen.insert(id) {
            ordered_ids.push(id);
        }
    }
    for m in &existing {
        if seen.insert(m.id) {
            ordered_ids.push(m.id);
        }
    }
    let new_positions: HashMap<i64, i32> = ordered_ids
        .iter()
        .enumerate()
        .map(|(i, id)| (*id, (i + 1) as i32))
        .collect();

    for m in &existing {
        let pos = new_positions[&m.id];
        let old_prereqs = mdb::parse_prerequisites(m.prerequisites.as_deref())
            .map_err(|_| Fallback("context_modules#reorder prerequisites yaml"))?;
        let filtered: Vec<mdb::Prerequisite> = old_prereqs
            .into_iter()
            .filter(|pre| {
                pre.kind == "context_module"
                    && new_positions.get(&pre.id).copied().unwrap_or(i32::MAX) < pos
            })
            .collect();
        let prereqs_yaml = mdb::dump_prerequisites(&filtered);
        mdb::update_module_position_and_prereqs_conn(&mut tx, m.id, pos, &prereqs_yaml, now)
            .await?;
    }
    mdb::touch_course_conn(&mut tx, course.id, now).await?;
    tx.commit().await?;

    let updated = mdb::course_modules(pool, course.id, true).await?;
    let mut out = Vec::with_capacity(updated.len());
    for m in &updated {
        out.push(module_with_tags_json(&call, &course, m).await?);
    }
    Ok(web_json(&call, Value::Array(out)))
}

async fn module_with_tags_json(
    call: &Call,
    _course: &mdb::CourseRow,
    cm: &mdb::ContextModuleRow,
) -> Result<Value, Fallback> {
    let pool = call.ctx.app.db.default_pool();
    let tags = mdb::module_all_tags_ordered(pool, cm.id).await?;
    let tags_json: Result<Vec<Value>, Fallback> = tags
        .iter()
        .map(|t| {
            let mut m = serde_json::Map::new();
            m.insert("id".into(), Value::from(t.id));
            m.insert("context_id".into(), Value::from(t.context_id));
            m.insert("context_type".into(), Value::String(t.context_type.clone()));
            m.insert(
                "content_id".into(),
                t.content_id.map_or(Value::Null, Value::from),
            );
            m.insert(
                "content_type".into(),
                t.content_type
                    .as_deref()
                    .map_or(Value::Null, |s| Value::String(s.to_string())),
            );
            m.insert(
                "title".into(),
                t.title
                    .as_deref()
                    .map_or(Value::Null, |s| Value::String(s.to_string())),
            );
            m.insert(
                "position".into(),
                t.position.map_or(Value::Null, Value::from),
            );
            m.insert("indent".into(), t.indent.map_or(Value::Null, Value::from));
            m.insert("workflow_state".into(), Value::String(t.workflow_state.clone()));
            m.insert(
                "context_module_id".into(),
                t.context_module_id.map_or(Value::Null, Value::from),
            );
            m.insert("url".into(), t.url.as_deref().map_or(Value::Null, |s| Value::String(s.to_string())));
            m.insert("new_tab".into(), t.new_tab.map_or(Value::Null, Value::Bool));
            Ok(Value::Object(m))
        })
        .collect();
    let mut body = super::web_actions::context_module_as_json(cm)?;
    if let Some(obj) = body
        .get_mut("context_module")
        .and_then(|v| v.as_object_mut())
    {
        obj.insert("content_tags".into(), Value::Array(tags_json?));
    }
    Ok(body)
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
    // Saved tags run `update_course_pace_module_items`, which only acts on published paces.
    let paces = course_has_course_paces_setting(&course);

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
            if paces {
                let moved = item.position != Some(pos);
                crate::routes::pacing::update_course_pace_module_items(pool, course.id, item.id, moved, now)
                    .await?;
            }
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
    module_as_json_with_tags(call, course, cm, me, true).await
}

/// `@module.as_json(include: :content_tags, methods: :workflow_state)`, with
/// the `permissions:` hash when `with_perms`.
pub(super) async fn module_as_json_with_tags(
    call: &Call,
    course: &CourseRow,
    cm: &ContextModuleRow,
    me: Option<i64>,
    with_perms: bool,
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
    if !with_perms {
        if let Some(obj) = val.get_mut("context_module").and_then(Value::as_object_mut) {
            obj.insert("content_tags".into(), Value::Array(tags_json));
        }
        return Ok(val);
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

/// ActiveRecord's boolean cast for a column write: `""`/nil is nil,
/// the false strings are false, anything else true.
fn ar_bool(v: &Param) -> Result<Option<bool>, Fallback> {
    match v {
        Param::Null => Ok(None),
        Param::Bool(b) => Ok(Some(*b)),
        Param::Str(s) | Param::Num(s) => Ok(match s.as_str() {
            "" => None,
            "0" | "f" | "F" | "false" | "FALSE" | "off" | "OFF" => Some(false),
            _ => Some(true),
        }),
        _ => Err(Fallback("context_modules#update non-scalar boolean")),
    }
}

/// Ruby `String#to_f` for the plain decimals the module tray sends.
fn ruby_to_f(v: &Param) -> Result<f64, Fallback> {
    let s = v.text().ok_or(Fallback("context_modules#update min_score shape"))?;
    let s = s.trim_start();
    let end = s
        .char_indices()
        .take_while(|(i, c)| c.is_ascii_digit() || *c == '.' || (*i == 0 && (*c == '-' || *c == '+')))
        .map(|(i, c)| i + c.len_utf8())
        .last()
        .unwrap_or(0);
    let head = &s[..end];
    if head.matches('.').count() > 1 || head.ends_with('.') {
        return Err(Fallback("context_modules#update min_score format"));
    }
    if head.is_empty() || head == "-" || head == "+" {
        return Ok(0.0);
    }
    head.parse().map_err(|_| Fallback("context_modules#update min_score format"))
}

/// `PUT /courses/:course_id/modules/:id` (`ContextModulesController#update`)
/// for the settings the module edit tray and dialog send. Publishing,
/// unlock dates, progression re-evaluation and blueprint children stay in Rails.
pub(crate) async fn update_module_action(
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
    let can_update = perm
        .ask(|p| p.grants(p.context_module(cm.id), me.map(UserId), "update"))
        .await?;
    if !can_update {
        return web_unauthorized(&call, wants_json(accept.as_deref()));
    }
    if call.params.has("publish") || call.params.has("unpublish") {
        return Err(Fallback("context_modules#update publish or unpublish"));
    }
    if !matches!(call.params.value("context_module"), Some(Param::Hash(_))) {
        return Err(Fallback("context_modules#update missing context_module"));
    }
    if course_has_course_paces_setting(&course) {
        return Err(Fallback("context_modules#update with course_paces"));
    }
    let p = |k: &str| call.params.value(&format!("context_module[{k}]"));

    let name: Option<String> = match p("name") {
        None => cm.name.clone(),
        Some(Param::Null) => None,
        Some(Param::Str(s)) => Some(s.clone()),
        Some(_) => return Err(Fallback("context_modules#update name shape")),
    };
    let unlock_at = match p("unlock_at") {
        None => cm.unlock_at,
        Some(v) if is_default_module_param("unlock_at", v) => None,
        // An explicit offset parses the same in every time zone.
        Some(Param::Str(t)) => Some(
            chrono::DateTime::parse_from_rfc3339(t)
                .map_err(|_| Fallback("context_modules#update unlock_at value"))?
                .naive_utc(),
        ),
        Some(_) => return Err(Fallback("context_modules#update unlock_at value")),
    };
    let require_seq = match p("require_sequential_progress") {
        None => cm.require_sequential_progress,
        Some(v) => ar_bool(v)?,
    };
    let completion_events: Option<String> = match p("publish_final_grade") {
        None => cm.completion_events.clone(),
        Some(v) => {
            let on = match v {
                Param::Bool(b) => *b,
                Param::Null => false,
                Param::Str(s) | Param::Num(s) => matches!(
                    s.to_ascii_lowercase().as_str(),
                    "yes" | "y" | "true" | "t" | "on" | "1"
                ),
                _ => return Err(Fallback("context_modules#update publish_final_grade shape")),
            };
            let mut events: Vec<String> = cm
                .completion_events
                .as_deref()
                .unwrap_or("")
                .split(',')
                .filter(|e| !e.is_empty())
                .map(str::to_string)
                .collect();
            if on {
                if !events.iter().any(|e| e == "publish_final_grade") {
                    events.push("publish_final_grade".into());
                }
            } else {
                events.retain(|e| e != "publish_final_grade");
            }
            events.retain(|e| e == "publish_final_grade");
            (!events.is_empty()).then(|| events.join(","))
        }
    };
    let requirement_count = match p("requirement_count") {
        None => cm.requirement_count,
        Some(Param::Null) => None,
        Some(Param::Str(s) | Param::Num(s)) if s.is_empty() => None,
        Some(Param::Str(s) | Param::Num(s)) if s.bytes().all(|b| b.is_ascii_digit()) => {
            Some(s.parse().map_err(|_| Fallback("requirement_count range"))?)
        }
        Some(_) => return Err(Fallback("context_modules#update requirement_count value")),
    };

    // Prerequisites: the setter, then `validate_prerequisites` on save.
    let old_prereqs = mdb::parse_prerequisites(cm.prerequisites.as_deref())
        .map_err(|_| Fallback("context_module prerequisites yaml"))?;
    let modules = mdb::not_deleted_module_names_positions(pool, course.id).await?;
    let names: HashMap<i64, Option<String>> =
        modules.iter().map(|(id, n, _)| (*id, n.clone())).collect();
    let positions: HashMap<i64, i32> =
        modules.iter().map(|(id, _, pos)| (*id, pos.unwrap_or(0))).collect();
    let set_prereqs: Vec<mdb::Prerequisite> = match p("prerequisites") {
        None => old_prereqs.clone(),
        Some(Param::Null) => vec![],
        Some(Param::Str(s)) => {
            let mut res = vec![];
            for piece in s.split(',') {
                let Some(id) = module_ref_id(piece) else { continue };
                let Some(n) = names.get(&id) else { continue };
                let Some(n) = n else {
                    return Err(Fallback("context_modules#update prerequisite without name"));
                };
                res.push(mdb::Prerequisite { id, kind: "context_module".into(), name: Some(n.clone()) });
            }
            res
        }
        Some(_) => return Err(Fallback("context_modules#update prerequisites shape")),
    };
    if set_prereqs.iter().any(|pre| pre.name.is_none()) {
        return Err(Fallback("context_modules#update stored prerequisite without name"));
    }
    let my_pos = cm.position.unwrap_or(0);
    let new_prereqs: Vec<mdb::Prerequisite> = set_prereqs
        .into_iter()
        .filter(|pre| pre.kind == "context_module" && positions.get(&pre.id).copied().unwrap_or(0) < my_pos)
        .collect();

    // Completion requirements: the setter, then `confirm_valid_requirements`.
    let old_reqs = mdb::parse_completion_requirements(cm.completion_requirements.as_deref())
        .map_err(|_| Fallback("context_module completion_requirements yaml"))?;
    let tags: HashMap<i64, ContentTagRow> = mdb::module_all_tags_ordered(pool, cm.id)
        .await?
        .into_iter()
        .filter(|t| !t.deleted())
        .map(|t| (t.id, t))
        .collect();
    let topic_ids: Vec<i64> = tags
        .values()
        .filter(|t| t.content_type_str() == "DiscussionTopic")
        .filter_map(|t| t.content_id)
        .collect();
    let topics = mdb::discussions_meta(pool, &topic_ids).await?;
    let scoreable = |t: &ContentTagRow| match t.content_type_str() {
        "Quizzes::Quiz" | "Assignment" => true,
        "DiscussionTopic" => t
            .content_id
            .and_then(|id| topics.get(&id))
            .is_some_and(|d| d.assignment_id.is_some()),
        _ => false,
    };
    let validate = |reqs: Vec<mdb::CompletionRequirement>| -> Vec<mdb::CompletionRequirement> {
        reqs.into_iter()
            .filter(|r| match tags.get(&r.id) {
                Some(t) => match r.kind.as_str() {
                    "must_view" | "must_mark_done" | "must_contribute" => true,
                    "must_submit" | "min_score" | "min_percentage" => scoreable(t),
                    _ => false,
                },
                None => false,
            })
            .collect()
    };
    let dedupe = |reqs: Vec<mdb::CompletionRequirement>| {
        let mut out: Vec<mdb::CompletionRequirement> = vec![];
        for r in reqs {
            match out.iter_mut().find(|o| o.id == r.id) {
                Some(slot) => *slot = r,
                None => out.push(r),
            }
        }
        out
    };
    let normalize = |r: mdb::CompletionRequirement| mdb::CompletionRequirement {
        min_score: r.min_score.filter(|_| r.kind == "min_score"),
        min_percentage: r.min_percentage.filter(|_| r.kind == "min_percentage"),
        ..r
    };
    let first: Vec<mdb::CompletionRequirement> = match p("completion_requirements") {
        None => validate(dedupe(old_reqs.clone()).into_iter().map(normalize).collect()),
        Some(Param::Hash(h)) => {
            let mut parsed = vec![];
            for (key, req) in h {
                let Param::Hash(req) = req else { continue };
                let id = match req.get("id") {
                    None | Some(Param::Null) => ruby_to_i(key),
                    Some(v) => ruby_to_i(v.text().ok_or(Fallback("requirement id shape"))?),
                };
                let kind = match req.get("type") {
                    None | Some(Param::Null) => String::new(),
                    Some(v) => v.text().ok_or(Fallback("requirement type shape"))?.to_string(),
                };
                let num = |k: &str| -> Result<Option<f64>, Fallback> {
                    match req.get(k) {
                        Some(v) if kind == k && !matches!(v, Param::Null) => ruby_to_f(v).map(Some),
                        _ => Ok(None),
                    }
                };
                parsed.push(mdb::CompletionRequirement {
                    min_score: num("min_score")?,
                    min_percentage: num("min_percentage")?,
                    id,
                    kind,
                });
            }
            let valid = validate(parsed);
            let added_contribute = valid.iter().any(|r| {
                r.kind == "must_contribute"
                    && tags.get(&r.id).is_some_and(|t| t.content_type_str() == "DiscussionTopic")
                    && !old_reqs.iter().any(|o| o.id == r.id && o.kind == r.kind)
            });
            if added_contribute {
                return Err(Fallback("context_modules#update discussion must_contribute recalc"));
            }
            valid
        }
        Some(Param::Null | Param::Str(_)) => vec![],
        Some(_) => return Err(Fallback("context_modules#update completion_requirements shape")),
    };
    let new_reqs = validate(dedupe(first).into_iter().map(normalize).collect());

    let changed = name != cm.name
        || unlock_at != cm.unlock_at
        || require_seq != cm.require_sequential_progress
        || completion_events != cm.completion_events
        || requirement_count != cm.requirement_count
        || new_prereqs != old_prereqs
        || new_reqs != old_reqs;
    let now = call.ctx.clock.now_naive();
    let cm_mid = canvas_db::master_courses::content_migration_id(pool, "ContextModule", cm.id).await?;
    let mut mc_changed: Vec<&'static str> = Vec::new();
    if new_prereqs != old_prereqs {
        mc_changed.push("prerequisites");
    }
    if new_reqs != old_reqs {
        mc_changed.push("completion_requirements");
    }
    if requirement_count != cm.requirement_count {
        mc_changed.push("requirement_count");
    }
    if require_seq != cm.require_sequential_progress {
        mc_changed.push("require_sequential_progress");
    }
    if let Some(msg) = crate::master_courses::check_child_write_restrictions(
        pool,
        cm_mid.as_deref(),
        canvas_db::master_courses::RestrictedModel::ContextModule,
        &mc_changed,
    )
    .await?
    {
        return Ok(super::web_status_json(
            &call,
            axum::http::StatusCode::BAD_REQUEST,
            crate::master_courses::locked_error_active_model_json(&msg),
        ));
    }
    if changed {
        mdb::update_context_module_settings(
            pool,
            cm.id,
            name.as_deref(),
            unlock_at,
            require_seq,
            &mdb::dump_prerequisites(&new_prereqs),
            &mdb::dump_completion_requirements(&new_reqs),
            completion_events.as_deref(),
            requirement_count,
            now,
        )
        .await?;
        crate::master_courses::mark_downstream_if_child(
            pool,
            "ContextModule",
            cm.id,
            cm_mid.as_deref(),
            canvas_db::master_courses::RestrictedModel::ContextModule,
            &mc_changed,
            false,
            now,
        )
        .await?;
    }
    mdb::touch_course(pool, course.id, now).await?;

    // after_save `invalidate_progressions`: outside production
    // `evaluate_all_progressions` runs inline.
    if mdb::invalidate_module_progressions(pool, cm.id).await? > 0 {
        let saved = mdb::context_modules_by_ids(pool, &[cm.id])
            .await?
            .into_iter()
            .next()
            .ok_or(crate::api::Fallback::AFTER_WRITE)?;
        for prog in mdb::stale_module_progressions(pool, cm.id).await? {
            let uid = prog.user_id.ok_or(crate::api::Fallback::AFTER_WRITE)?;
            if mdb::concluded_enrollment_user(pool, course.id, uid).await? {
                if prog.current != Some(true) {
                    mdb::mark_progression_current(pool, prog.id).await?;
                }
                continue;
            }
            super::progression::evaluate_existing(pool, &mut perm, &course, &saved, prog, now).await?;
        }
    }

    // `relock_warning_check`: only stricter settings on an active module in an available course.
    let relock = course.workflow_state == "available"
        && cm.active()
        && ((unlock_at.is_some() && cm.unlock_at.is_none())
            || new_reqs.iter().any(|r| !old_reqs.contains(r))
            || new_prereqs.iter().any(|r| !old_prereqs.contains(r)));
    let mut body = module_with_tags_and_perms(&call, &course, &cm, me).await?;
    if let Some(inner) = body.get_mut("context_module").and_then(Value::as_object_mut) {
        if let Some(ref mid) = cm_mid {
            inner.insert("migration_id".into(), Value::String(mid.clone()));
        }
        if relock {
            inner.insert("relock_warning".into(), Value::Bool(true));
        }
    }
    Ok(web_json(&call, body))
}

/// `/module_(\d+)/.match(pre)` then `to_i`.
fn module_ref_id(piece: &str) -> Option<i64> {
    let at = piece.find("module_")?;
    let digits: String = piece[at + 7..].chars().take_while(char::is_ascii_digit).collect();
    if digits.is_empty() {
        // Ruby's regex would try later occurrences.
        return module_ref_id(&piece[at + 7..]);
    }
    digits.parse().ok()
}
