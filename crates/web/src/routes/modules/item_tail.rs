//! Remaining `ContextModulesController` item routes:
//! - `GET /courses/{course_id}/modules/items/{id}/choose` (`choose_mastery_path`)
//! - `GET /courses/{course_id}/modules/items/{id}/edit_mastery_paths` (`item_redirect_mastery_paths`)
//! - `GET /courses/{course_id}/modules/items/sequence/{id}` (`item_details`)

use axum::extract::{Path, Request, State};
use axum::http::StatusCode;
use axum::response::Response;
use canvas_db::modules_rows as mdb;
use canvas_policy::coursework_facts::CourseworkScope;
use canvas_policy::enrollment_facts::GroupScope;
use canvas_policy::ids::{CourseId, UserId};
use serde_json::{Map, Value, json};

use super::mastery_paths::mastery_paths_for_items;
use super::web_actions::{content_tag_as_json, context_module_as_json};
use super::{
    ModPerm, Outcome, accept_language, check_english, find_course, modules_visible_to, parse_id,
    redirect_302,
};
use crate::AppState;
use crate::api::{ApiError, Call, Encoding, Fallback};
use crate::page::{self, CourseShell, Page, Req, Shell};
use crate::routes::grading_content::serve_web;

// ---------------------------------------------------------------------------
// 1. `GET /courses/{course_id}/modules/items/{id}/choose`
// ---------------------------------------------------------------------------

pub(crate) async fn choose_mastery_path(
    State(app): State<AppState>,
    Path((course_id, item_id)): Path<(String, String)>,
    req: Request,
) -> Response {
    let headers = req.headers().clone();
    page::serve(app, req, move |r| choose_mastery_path_page(r, course_id, item_id, headers)).await
}

async fn choose_mastery_path_page(
    mut req: Req,
    raw_course: String,
    raw_item: String,
    headers: axum::http::HeaderMap,
) -> Result<Response, Fallback> {
    crate::api::format::segment(&raw_course)?;
    crate::api::format::segment(&raw_item)?;
    req.ctx.localized = true;
    // require_user (a logged-out viewer falls back here), then require_context
    let shell = Shell::load(&req).await?;
    let cid = match crate::routes::courses::page_course_id(&req, &raw_course, &headers, None).await? {
        Ok(id) => id,
        Err(res) => return Ok(res),
    };
    let ctx = CourseShell::load_any_root(&req, &shell, cid, &["participate_as_student"]).await?;
    if !ctx.can("participate_as_student") {
        return Err(Fallback::unauthorized_at(crate::page::error_pages::ErrorAt::new("Course", cid, Some("modules"))));
    }
    let pool = req.ctx.app.db.default_pool();
    // `@context.context_module_tags.not_deleted.find(params[:id])`
    let Some(tid) = crate::api::find::find_id(&raw_item)? else {
        return Err(Fallback::not_found_at(crate::page::error_pages::ErrorAt::new("Course", cid, Some("modules"))));
    };
    let tags = mdb::content_tags_by_ids(pool, &[tid]).await?;
    let Some(item) = tags.into_iter().find(|t| {
        t.context_id == cid && t.context_type == "Course" && t.workflow_state != "deleted"
    }) else {
        return Err(Fallback::not_found_at(crate::page::error_pages::ErrorAt::new("Course", cid, Some("modules"))));
    };
    let Some(cm_id) = item.context_module_id else {
        return Err(Fallback::raised("NoMethodError", "undefined method 'published?' for nil".into()));
    };
    let mods = mdb::context_modules_by_ids(pool, &[cm_id]).await?;
    let Some(cm) = mods.into_iter().next() else {
        return Err(Fallback::raised("NoMethodError", "undefined method 'published?' for nil".into()));
    };
    let item_published = item.workflow_state == "active";
    let mod_published = cm.workflow_state == "active";
    if !item_published || !mod_published {
        return Err(super::not_found_message(cid));
    }

    // Load mastery_paths rule for this item (if it's an Assignment/Quiz/Discussion triggering a rule)
    let asg_id = match item.content_type.as_deref() {
        Some("Assignment") => item.content_id,
        Some("Quizzes::Quiz") => {
            if let Some(qid) = item.content_id {
                mdb::quizzes_meta(pool, &[qid])
                    .await?
                    .get(&qid)
                    .and_then(|q| q.assignment_id)
            } else {
                None
            }
        }
        Some("DiscussionTopic") => {
            if let Some(did) = item.content_id {
                mdb::discussions_meta(pool, &[did])
                    .await?
                    .get(&did)
                    .and_then(|d| d.assignment_id)
            } else {
                None
            }
        }
        _ => None,
    };

    let me = shell.user.id;
    let call = Call {
        origin: shell.base_url.clone(),
        ctx: req.ctx.clone(),
        params: req.params.clone(),
        enc: Encoding::default(),
    };
    let mp_map = mastery_paths_for_items(&call, cid, me, me, &[(item.id, asg_id)]).await?;
    let Some(Value::Object(rule)) = mp_map.get(&item.id) else {
        return Err(super::not_found_message(cid));
    };
    let locked = rule.get("locked").and_then(Value::as_bool).unwrap_or(false);
    let selected_set_id = rule.get("selected_set_id").cloned().unwrap_or(Value::Null);
    let sets = rule
        .get("assignment_sets")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();

    if !(locked || selected_set_id.is_null() || sets.len() > 1) {
        return Err(super::not_found_message(cid));
    }
    if locked {
        // Sets `flash[:warning] = "Module Item is locked."` and redirects to modules
        let loc = format!("{}/courses/{cid}/modules", shell.base_url);
        let mut res = redirect_302(&loc, true)?;
        let key = &req.ctx.app.cookie_key;
        let now_ts = req.ctx.clock.now().timestamp();
        let mut sess = match req.ctx.session {
            Some(_) => crate::routes::auth::session_cookie::SessionHash::from_headers_with_expiry(
                key,
                &headers,
                now_ts,
                req.ctx.session_expire_after,
            ),
            None => crate::routes::auth::session_cookie::SessionHash::default(),
        };
        let msg = crate::i18n::t_inferred(&shell.locale, "Module Item is locked.", &[]);
        let flash = crate::routes::auth::session_cookie::marshal_hash(vec![
            ("discard", crate::routes::auth::session_cookie::SessionVal::Array(Vec::new())),
            (
                "flashes",
                crate::routes::auth::session_cookie::marshal_hash(vec![(
                    "warning",
                    crate::routes::auth::session_cookie::SessionVal::Str(
                        msg.into_bytes(),
                        canvas_core::marshal::Encoding::Utf8,
                    ),
                )]),
            ),
        ]);
        sess.set("flash", flash);
        res.headers_mut().append(
            axum::http::header::SET_COOKIE,
            sess.to_set_cookie(key, now_ts),
        );
        res.extensions_mut().insert(crate::page::FlashSwept);
        return Ok(res);
    }

    let mut options = Vec::with_capacity(sets.len());
    for s in sets {
        let Some(sm) = s.as_object() else { continue };
        let set_id = sm.get("id").cloned().unwrap_or(Value::Null);
        let assocs = sm
            .get("assignment_set_associations")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        let mut assignments = Vec::with_capacity(assocs.len());
        for a in assocs {
            let Some(am) = a.as_object() else { continue };
            let aid = am.get("assignment_id").cloned().unwrap_or(Value::Null);
            let mut model = am
                .get("model")
                .and_then(Value::as_object)
                .cloned()
                .unwrap_or_default();
            model.insert("assignmentId".into(), aid);
            assignments.push(Value::Object(model));
        }
        options.push(json!({
            "setId": set_id,
            "assignments": assignments,
        }));
    }

    let mut env = Map::new();
    env.insert(
        "CHOOSE_MASTERY_PATH_DATA".into(),
        json!({
            "options": options,
            "selectedOption": selected_set_id,
            "courseId": cid,
            "moduleId": cm.id,
            "itemId": raw_item,
        }),
    );
    let l = shell.locale.as_str();
    let course_name = ctx.course.name.clone().unwrap_or_default();
    let choose_lbl = crate::i18n::t_inferred(l, "Choose Assignment Set", &[]);
    let page = ctx.page(Page {
        title: Some(crate::i18n::join_title(l, &[&choose_lbl, &course_name])),
        css_bundles: vec!["choose_mastery_path"],
        js_bundles: vec!["choose_mastery_path"],
        env,
        content: String::new(),
        ..Page::default()
    });
    page::render(&req, &shell, page).await
}

// ---------------------------------------------------------------------------
// 2. `GET /courses/{course_id}/modules/items/{id}/edit_mastery_paths`
// ---------------------------------------------------------------------------

pub(crate) async fn item_redirect_mastery_paths(
    State(app): State<AppState>,
    Path((course_id, item_id)): Path<(String, String)>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    serve_web(app, req, false, move |call| {
        item_redirect_mastery_paths_action(call, course_id, item_id, lang)
    })
    .await
}

async fn item_redirect_mastery_paths_action(
    call: Call,
    raw_course: String,
    raw_item: String,
    lang: Option<String>,
) -> Outcome {
    let course = match find_course(&call, &raw_course).await? {
        Ok(c) => c,
        Err(res) => return Ok(res),
    };
    check_english(&call, lang.as_deref(), Some(&course)).await?;
    let tid = parse_id(&raw_item, "non-numeric item id")?;
    let pool = call.ctx.app.db.default_pool();
    let me = call.ctx.login.as_ref().map(|l| l.user.id);

    let tags = mdb::content_tags_by_ids(pool, &[tid]).await?;
    let Some(tag) = tags.into_iter().find(|t| {
        t.context_id == course.id && t.context_type == "Course" && t.workflow_state != "deleted"
    }) else {
        return Ok(call.error(ApiError::NotFound));
    };

    let Some(content_id) = tag.content_id else {
        return Err(Fallback::raised("NoMethodError", "undefined method 'grants_right?' for nil".into()));
    };
    let ctype = tag.content_type.as_deref().unwrap_or("");

    let scope = GroupScope {
        users: me.into_iter().map(UserId).collect(),
        courses: vec![CourseId(course.id)],
        ..Default::default()
    };
    let cw_scope = match ctype {
        "Assignment" => CourseworkScope {
            assignments: vec![content_id],
            ..Default::default()
        },
        _ => CourseworkScope::default(),
    };
    let mut perm = ModPerm::load(&call, scope, Some(&cw_scope), &[], &[]).await?;
    let can_update = perm
        .ask(|p| {
            let c = &p.facts.courses[&CourseId(course.id)];
            let u = me.map(UserId);
            match ctype {
                "Assignment" => p
                    .facts
                    .coursework
                    .assignments
                    .get(&content_id)
                    .is_some_and(|a| p.grants(a, u, "update")),
                "Quizzes::Quiz" => p.grants(c, u, "manage_assignments_edit"),
                "DiscussionTopic" => {
                    p.grants(c, u, "moderate_forum") || p.grants(c, u, "manage_course_content_edit")
                }
                _ => p.grants(c, u, "manage_course_content_edit"),
            }
        })
        .await?;
    if !can_update {
        // `ApplicationController`'s `require_user` ran first
        super::require_web_user(&call)?;
        return Err(Fallback::unauthorized_at(crate::page::error_pages::ErrorAt::new("Course", course.id, Some("modules"))));
    }

    let path_segment = match ctype {
        "Assignment" => "assignments",
        "Quizzes::Quiz" => "quizzes",
        "DiscussionTopic" => "discussion_topics",
        _ => return Err(super::not_found_message(course.id)),
    };
    let mut url = format!("{}/courses/{}/{}/{}/edit", call.origin, course.id, path_segment, content_id);
    if let Some(rt) = call.params.get("return_to").filter(|v| !v.is_empty()) {
        let enc: String = form_urlencoded::byte_serialize(rt.as_bytes()).collect();
        url.push_str(&format!("?return_to={enc}"));
    }
    url.push_str("#mastery-paths-editor");
    redirect_302(&url, false)
}

// ---------------------------------------------------------------------------
// 3. `GET /courses/{course_id}/modules/items/sequence/{id}` (`item_details`)
// ---------------------------------------------------------------------------

pub(crate) async fn item_details(
    State(app): State<AppState>,
    Path((course_id, asset_str)): Path<(String, String)>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    serve_web(app, req, false, move |call| {
        item_details_action(call, course_id, asset_str, lang)
    })
    .await
}

fn classify_asset_type(prefix: &str) -> String {
    // Mirrors ActiveSupport `code.join("_").classify` for Canvas asset types
    match prefix {
        "assignment" => "Assignment".into(),
        "quiz" | "quizzes/quiz" => "Quizzes::Quiz".into(),
        "discussion_topic" => "DiscussionTopic".into(),
        "wiki_page" => "WikiPage".into(),
        "attachment" => "Attachment".into(),
        "content_tag" => "ContentTag".into(),
        "context_module_sub_header" => "ContextModuleSubHeader".into(),
        "context_external_tool" => "ContextExternalTool".into(),
        other => other
            .split('/')
            .map(|seg| {
                seg.split('_')
                    .filter(|p| !p.is_empty())
                    .map(|p| {
                        let mut c = p.chars();
                        match c.next() {
                            Some(first) => first.to_uppercase().to_string() + c.as_str(),
                            None => String::new(),
                        }
                    })
                    .collect::<String>()
            })
            .collect::<Vec<_>>()
            .join("::"),
    }
}

async fn item_details_action(
    call: Call,
    raw_course: String,
    raw_id: String,
    lang: Option<String>,
) -> Outcome {
    let course = match find_course(&call, &raw_course).await? {
        Ok(c) => c,
        Err(res) => return Ok(res),
    };
    check_english(&call, lang.as_deref(), Some(&course)).await?;
    let pool = call.ctx.app.db.default_pool();
    let me = call.ctx.login.as_ref().map(|l| l.user.id);

    let scope = GroupScope {
        users: me.into_iter().map(UserId).collect(),
        courses: vec![CourseId(course.id)],
        ..Default::default()
    };
    let mut perm = ModPerm::load(&call, scope, None, &[], &[]).await?;
    let can_read = perm
        .ask(|p| p.grants(&p.facts.courses[&CourseId(course.id)], me.map(UserId), "read"))
        .await?;
    if !can_read {
        // `ApplicationController`'s `require_user` ran first
        super::require_web_user(&call)?;
        return Err(Fallback::unauthorized_at(crate::page::error_pages::ErrorAt::new("Course", course.id, Some("modules"))));
    }

    let cleaned = raw_id.strip_suffix(".json").unwrap_or(&raw_id);
    let tr = cleaned.replace(':', "/");
    let parts: Vec<&str> = tr.split('_').collect();
    let target_id: i64 = parts.last().and_then(|s| s.parse().ok()).unwrap_or(0);
    let prefix = if parts.len() > 1 {
        parts[..parts.len() - 1].join("_")
    } else {
        String::new()
    };
    let ctype = classify_asset_type(&prefix);

    let modules = modules_visible_to(pool, &mut perm, &course, me).await?;
    let mut tags = mdb::course_context_module_tags(pool, course.id, true).await?;
    tags.sort_by_key(|t| t.position.unwrap_or(999));

    let possible: Vec<usize> = tags
        .iter()
        .enumerate()
        .filter(|(_, t)| t.content_type.as_deref() == Some(ctype.as_str()) && t.content_id == Some(target_id))
        .map(|(i, _)| i)
        .collect();

    let current_idx: Option<usize> = if possible.len() > 1 {
        if let Some(mid) = call.params.get("module_item_id").and_then(|v| v.parse::<i64>().ok()) {
            possible.into_iter().find(|&i| tags[i].id == mid)
        } else {
            None
        }
    } else if let Some(&idx) = possible.first() {
        Some(idx)
    } else {
        // Fallback lookup: `find_asset` for content_tag, quiz->assignment, discussion->assignment
        match ctype.as_str() {
            "ContentTag" => tags.iter().position(|t| t.id == target_id),
            "Quizzes::Quiz" => {
                let qm = mdb::quizzes_meta(pool, &[target_id]).await?;
                qm.get(&target_id)
                    .and_then(|q| q.assignment_id)
                    .and_then(|aid| {
                        tags.iter().position(|t| {
                            t.content_type.as_deref() == Some("Assignment") && t.content_id == Some(aid)
                        })
                    })
            }
            "DiscussionTopic" => {
                let dm = mdb::discussions_meta(pool, &[target_id]).await?;
                dm.get(&target_id)
                    .and_then(|d| d.assignment_id)
                    .and_then(|aid| {
                        tags.iter().position(|t| {
                            t.content_type.as_deref() == Some("Assignment") && t.content_id == Some(aid)
                        })
                    })
            }
            _ => None,
        }
    };

    let mut result = Map::new();
    if let Some(idx) = current_idx {
        let cur = &tags[idx];
        // Note: `evaluate_for(@current_user)` may update progression for students with requirements.
        // If the module has completion requirements and the user is a student, fall back to Rails
        // so progression side effects run identically.
        if let Some(uid) = me {
            if let Some(cm) = modules.iter().find(|m| Some(m.id) == cur.context_module_id) {
                let has_reqs = cm
                    .completion_requirements
                    .as_deref()
                    .is_some_and(|r| !r.trim().is_empty() && r.trim() != "--- []");
                if has_reqs {
                    let is_student = perm
                        .ask(|p| {
                            p.grants(
                                &p.facts.courses[&CourseId(course.id)],
                                Some(UserId(uid)),
                                "participate_as_student",
                            )
                        })
                        .await?;
                    if is_student {
                        let now = call.ctx.clock.now_naive();
                        let _ = super::progression::evaluate_for(pool, &mut perm, &course, cm, uid, now)
                            .await?;
                    }
                }
            }
        }

        // Load quiz_lti flags for the tags we serialize
        let mut asg_ids: Vec<i64> = Vec::new();
        let prev_tag = if cur.position.is_some() {
            tags.iter().rev().find(|t| {
                t.id != cur.id
                    && t.context_module_id == cur.context_module_id
                    && t.position.is_some()
                    && t.position <= cur.position
                    && t.content_type.as_deref() != Some("ContextModuleSubHeader")
            })
        } else {
            None
        };
        let next_tag = if cur.position.is_some() {
            tags.iter().find(|t| {
                t.id != cur.id
                    && t.context_module_id == cur.context_module_id
                    && t.position.is_some()
                    && t.position >= cur.position
                    && t.content_type.as_deref() != Some("ContextModuleSubHeader")
            })
        } else {
            None
        };
        for t in [Some(cur), prev_tag, next_tag].into_iter().flatten() {
            if t.content_type.as_deref() == Some("Assignment") {
                if let Some(aid) = t.content_id {
                    asg_ids.push(aid);
                }
            }
        }
        let quiz_lti_map = mdb::assignments_basic_meta(pool, &asg_ids).await?;
        let is_qlti = |t: &mdb::ContentTagRow| -> bool {
            t.content_type.as_deref() == Some("Assignment")
                && t.content_id.is_some_and(|aid| quiz_lti_map.get(&aid).is_some_and(|a| a.quiz_lti))
        };

        result.insert("current_item".into(), content_tag_as_json(cur, is_qlti(cur))?);
        if cur.position.is_some() {
            result.insert(
                "previous_item".into(),
                match prev_tag {
                    Some(t) => content_tag_as_json(t, is_qlti(t))?,
                    None => Value::Null,
                },
            );
            result.insert(
                "next_item".into(),
                match next_tag {
                    Some(t) => content_tag_as_json(t, is_qlti(t))?,
                    None => Value::Null,
                },
            );
            if let Some(cm) = modules.iter().find(|m| Some(m.id) == cur.context_module_id) {
                let cm_pos = cm.position.unwrap_or(0);
                let prev_mod = modules
                    .iter()
                    .rev()
                    .find(|m| m.position.unwrap_or(0) < cm_pos);
                let next_mod = modules.iter().find(|m| m.position.unwrap_or(0) > cm_pos);
                result.insert(
                    "previous_module".into(),
                    match prev_mod {
                        Some(m) => context_module_as_json(m)?,
                        None => Value::Null,
                    },
                );
                result.insert(
                    "next_module".into(),
                    match next_mod {
                        Some(m) => context_module_as_json(m)?,
                        None => Value::Null,
                    },
                );
            }
        }
    } else {
        result.insert("current_item".into(), Value::Null);
    }

    Ok(call.enc.render(StatusCode::OK, Value::Object(result)))
}
