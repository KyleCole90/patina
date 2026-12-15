//! SmartSearch.perform_search: differentiate before paging, then apply
//! show_in_search_for_user? to the page. A locked item still uses a slot.
use super::Env;
use crate::{
    api::{Fallback, paginate},
    policy_flags::PolicyFlags,
    routes::{discussions, modules},
};
use canvas_db::{
    modules_rows as mdb,
    polls_ai::{self as db, SearchMatch},
};
use canvas_policy::{
    Policy,
    coursework_facts::load as load_coursework,
    enrollment_facts::load_groups,
    ids::{AccountId, CourseId, UserId},
    wiki_page::{WikiPageLockInfo, WikiScope, load_wiki},
};
use canvas_serializers::{
    Unported, View,
    assignment::{AssignmentNeed, AssignmentRows, AssignmentView},
    discussion::{DiscussionNeed, DiscussionRows, DiscussionView},
};
use serde_json::{Value, json};

async fn embedding(e: &Env<'_>, version: i64, query: &str) -> Result<Value, Fallback> {
    match version {
        2 => discussions::llm_summary::embed_search_query(query, e.call.ctx.app.test_mode).await,
        1 => {
            let creds =
                crate::inst_access::credentials_section("smart_search", e.call.ctx.app.test_mode);
            let key = creds
                .as_ref()
                .and_then(|c| c["openai_api_token"].as_str())
                .unwrap_or_default();
            let body = json!({"input": query, "model":"text-embedding-ada-002"}).to_string();
            let response = crate::canvas_http::service_request(
                "POST",
                "https://api.openai.com/v1/embeddings",
                &[
                    ("Authorization", &format!("Bearer {key}")),
                    ("Content-Type", "application/json"),
                ],
                body.as_bytes(),
            )
            .await
            .map_err(|err| Fallback::raised("SocketError", format!("{err:?}")))?;
            let data: Value = serde_json::from_slice(&response.body)
                .map_err(|err| Fallback::raised("JSON::ParserError", err.to_string()))?;
            if !data["error"].is_null() {
                return Err(Fallback::raised(
                    "RuntimeError",
                    data["error"]["message"]
                        .as_str()
                        .unwrap_or_default()
                        .to_owned(),
                ));
            }
            Ok(data["data"][0]["embedding"].clone())
        }
        _ => Err(Fallback::raised(
            "ArgumentError",
            format!("Unsupported embedding version {version}"),
        )),
    }
}

async fn scope(e: &Env<'_>, course: i64, rows: &mut Vec<SearchMatch>) -> Result<bool, Fallback> {
    let grants = e
        .course_grants(
            course,
            &[
                "read_as_admin",
                "manage_assignments_add",
                "manage_assignments_edit",
                "manage_assignments_delete",
                "manage_grades",
                "manage_course_content_add",
                "manage_course_content_edit",
                "manage_course_content_delete",
                "view_unpublished_items",
            ],
        )
        .await?;
    let admin = grants[0];
    let show_assignments = grants[..4].iter().any(|v| *v);
    rows.retain(|m| match m.kind.as_str() {
        "Assignment" => show_assignments || m.state == "published",
        "WikiPage" => grants[8] || m.state == "active",
        _ => true,
    });
    if grants[..8].iter().any(|v| *v)
        || !mdb::course_includes_user(e.pool, course, e.user_id).await?
    {
        return Ok(admin);
    }
    let mut users = Vec::new();
    if mdb::course_user_has_been_observer(e.pool, course, e.user_id).await? {
        users = mdb::observed_student_ids(e.pool, course, e.user_id).await?;
        if users.is_empty() {
            return Ok(admin);
        }
    }
    users.push(e.user_id);
    let assignments = mdb::visible_assignment_ids_for_students(e.pool, course, &users).await?;
    let pages = mdb::visible_wiki_page_ids_for_students(e.pool, course, &users).await?;
    let discussions =
        mdb::visible_discussion_ids_for_students(e.pool, course, &users, &assignments).await?;
    rows.retain(|m| match m.kind.as_str() {
        "Assignment" => assignments.contains(&m.id),
        "WikiPage" => pages.contains(&m.id),
        _ => discussions.contains(&m.id),
    });
    Ok(admin)
}

async fn assignment(e: &Env<'_>, course: i64, id: i64) -> Result<(bool, Option<String>), Fallback> {
    let viewer = Some(e.user_id);
    let root = e.call.ctx.domain_root_account.id;
    let now = e.call.ctx.clock.now_naive();
    let need = AssignmentNeed {
        course: Some(course),
        assignments: vec![id],
        viewer,
        ..Default::default()
    };
    let mut rows = AssignmentRows::load(e.pool, &need, root, now).await?;
    let (mut scope, coursework) = rows.policy_scopes(viewer, root);
    scope.accounts.push(AccountId(e.site_admin));
    let mut facts = load_groups(e.pool, &scope).await?;
    load_coursework(e.pool, &mut facts, &coursework).await?;
    let encryption_key = discussions::encryption_key(e.call)?;
    let jwt_key = discussions::jwt_encryption_key()?;
    let mut flags = PolicyFlags::new(&e.call.ctx.app.flags);
    loop {
        let answer = flags
            .settle(&e.flag_env(), |features| {
                let p = Policy::new(&facts, features, now);
                let view = View {
                    p: &p,
                    rows: &rows.base,
                    viewer,
                    domain_root: root,
                    origin: &e.call.origin,
                };
                let av = AssignmentView {
                    view: &view,
                    rows: &rows,
                    encryption_key,
                    jwt_key,
                };
                let Some(row) = rows.assignments.get(&id) else {
                    return Ok((false, None));
                };
                let lock = av.assignment_lock_info(row)?;
                let visible =
                    lock.is_none_or(|l| l.can_view == Some(true) && l.context_module.is_none());
                Ok((
                    visible,
                    av.overridden_dates_for(row, viewer)
                        .2
                        .map(super::format_time),
                ))
            })
            .await?;
        match answer {
            Err(Unported(modules::progression::GATED_LOCK)) if rows.module_tag_locks.is_none() => {
                rows.module_tag_locks = Some(
                    modules::progression::assignment_gated_locks(
                        &e.call.ctx,
                        course,
                        e.user_id,
                        &rows,
                        id,
                    )
                    .await?,
                );
            }
            result => return Ok(result?),
        }
    }
}

async fn discussion(e: &Env<'_>, course: i64, id: i64, admin: bool) -> Result<bool, Fallback> {
    let viewer = Some(e.user_id);
    let root = e.call.ctx.domain_root_account.id;
    let now = e.call.ctx.clock.now_naive();
    let need = DiscussionNeed {
        course: Some(course),
        topics: vec![id],
        viewer,
        include_assignment: true,
        ..Default::default()
    };
    let rows = DiscussionRows::load(e.pool, &need, root, now).await?;
    let Some(topic) = rows.topics.get(&id) else {
        return Ok(false);
    };
    if topic.anonymous()
        && !e
            .course_feature_enabled(course, "react_discussions_post")
            .await?
    {
        return Ok(false);
    }
    if admin {
        return Ok(true);
    }
    let (mut scope, coursework, _) = rows.policy_scopes(viewer, root);
    scope.accounts.push(AccountId(e.site_admin));
    let mut facts = load_groups(e.pool, &scope).await?;
    load_coursework(e.pool, &mut facts, &coursework).await?;
    let Some(dt) = facts.coursework.discussion_topics.get(&id) else {
        return Ok(false);
    };
    let encryption_key = discussions::encryption_key(e.call)?;
    let jwt_key = discussions::jwt_encryption_key()?;
    let mut flags = PolicyFlags::new(&e.call.ctx.app.flags);
    let allowed = flags
        .settle(&e.flag_env(), |features| {
            let p = Policy::new(&facts, features, now);
            let view = View {
                p: &p,
                rows: &rows.base,
                viewer,
                domain_root: root,
                origin: &e.call.origin,
            };
            let dv = DiscussionView {
                view: &view,
                rows: &rows,
                encryption_key,
                jwt_key,
            };
            dv.topic_lock_info(id, true).map(|l| match l {
                Some(l) => l.can_view == Some(true) && l.context_module.is_none(),
                None => p.topic_visible(dt, Some(UserId(e.user_id))),
            })
        })
        .await?;
    Ok(allowed?)
}

async fn wiki(e: &Env<'_>, course: i64, id: i64) -> Result<bool, Fallback> {
    let me = UserId(e.user_id);
    let scope = WikiScope {
        users: vec![me],
        accounts: vec![
            AccountId(e.site_admin),
            AccountId(e.call.ctx.domain_root_account.id),
        ],
        courses: vec![CourseId(course)],
        wiki_pages: vec![id],
        ..Default::default()
    };
    let facts = load_wiki(e.pool, &scope).await?;
    let Some(page) = facts.wiki.wiki_pages.get(&id) else {
        return Ok(false);
    };
    let now = e.call.ctx.clock.now_naive();
    let mut flags = PolicyFlags::new(&e.call.ctx.app.flags);
    let (edit, lock) = flags
        .settle(&e.flag_env(), |features| {
            let p = Policy::new(&facts, features, now);
            (
                p.wiki_page_can_edit(page, Some(me)),
                p.wiki_page_lock_info(page, Some(me), false, true),
            )
        })
        .await?;
    if edit {
        return Ok(true);
    }
    let tabs = canvas_db::quizzes_store::course_tab_configuration(e.pool, course).await?;
    let hidden = crate::page::context::tab_configuration(tabs.as_deref())?
        .iter()
        .any(|(tab, hide)| {
            *hide && *tab == crate::page::nav::TabId::Builtin(crate::page::nav::TAB_PAGES)
        });
    let locks = &facts.wiki.module_locks;
    if hidden
        && !locks
            .item_tags
            .get(&("WikiPage".into(), id))
            .into_iter()
            .flatten()
            .filter_map(|tag| locks.modules.get(&tag.module_id))
            .any(|m| m.workflow_state == "active")
    {
        return Ok(false);
    }
    if matches!(lock, WikiPageLockInfo::NeedsEvaluation) {
        if modules::progression::item_locked_deep(&e.call.ctx, locks, "WikiPage", id, e.user_id)
            .await?
            .is_some()
        {
            return Ok(false);
        }
        let p = Policy::new(&facts, &flags, now);
        return Ok(matches!(
            p.wiki_page_lock_after_modules(page, Some(me)),
            WikiPageLockInfo::Unlocked
        ));
    }
    Ok(matches!(lock, WikiPageLockInfo::Unlocked))
}

fn collection(m: &SearchMatch) -> &str {
    if m.kind == "Announcement" {
        "DiscussionTopic"
    } else {
        &m.kind
    }
}

fn page(e: &Env<'_>, course: i64, rows: &mut Vec<SearchMatch>) -> String {
    let params = &e.call.params;
    let per_page = params
        .get("per_page")
        .map_or(paginate::PER_PAGE, paginate::ruby_to_i)
        .clamp(1, paginate::MAX_PER_PAGE);
    let current = params.get("page").filter(|p| p.starts_with("bookmark:"));
    if let Some(token) = current
        .and_then(|p| p.strip_prefix("bookmark:"))
        .and_then(paginate::json_token_decode)
        && let (Some(kind), Some(distance), Some(id)) = (
            token[0].as_str(),
            token[1][0].as_f64(),
            token[1][1].as_i64(),
        )
    {
        rows.retain(|m| (m.distance, m.id, collection(m)) > (distance, id, kind));
    }
    let next = if rows.len() > per_page as usize {
        rows.truncate(per_page as usize);
        rows.last().map(|m| {
            format!(
                "bookmark:{}",
                paginate::json_token_encode(&json!([collection(m), [crate::api::json::oj_round(m.distance), m.id]]))
            )
        })
    } else {
        None
    };
    let base = format!("{}/api/v1/courses/{course}/smartsearch", e.call.origin);
    paginate::bookmark_link_header(params, &base, per_page, current, next.as_deref())
}

pub(super) async fn query(
    e: &Env<'_>,
    course: i64,
    version: i64,
    text: &str,
) -> Result<(Vec<Value>, String), Fallback> {
    let vector = embedding(e, version, text).await?;
    let mut types = e.call.params.array("filter");
    if types.is_empty() {
        types = ["assignments", "pages", "discussion_topics", "announcements"]
            .into_iter()
            .map(str::to_owned)
            .collect();
    }
    let mut rows =
        db::embedding_matches(e.pool, course, version, &vector.to_string(), &types).await?;
    let admin = scope(e, course, &mut rows).await?;
    let link = page(e, course, &mut rows);
    let includes = e.call.params.array("include");
    let status = includes.iter().any(|s| s == "status");
    let module_course = if includes.iter().any(|s| s == "modules") {
        mdb::find_course(e.pool, course).await?
    } else {
        None
    };
    let mut results = Vec::new();
    for m in rows {
        let mut due = None;
        let (label, path) = match m.kind.as_str() {
            "Assignment" => {
                let (allowed, date) = assignment(e, course, m.id).await?;
                if !allowed {
                    continue;
                }
                due = date;
                ("Assignment", format!("assignments/{}", m.id))
            }
            "WikiPage" => {
                if !wiki(e, course, m.id).await? {
                    continue;
                }
                (
                    "Page",
                    format!("pages/{}", m.slug.as_deref().unwrap_or_default()),
                )
            }
            _ => {
                if !discussion(e, course, m.id, admin).await? {
                    continue;
                }
                if status && let Some(aid) = m.assignment {
                    due = assignment(e, course, aid).await?.1;
                }
                let label = if m.kind == "Announcement" {
                    "Announcement"
                } else {
                    "Discussion Topic"
                };
                (label, format!("discussion_topics/{}", m.id))
            }
        };
        let relevance = (100.0 * (2.0 / (1.0 + (-18.0 * (1.0 - m.distance).powi(3)).exp()) - 1.0))
            .round() as i64;
        let html = m.body.as_deref().unwrap_or_default();
        let body = canvas_a11y::html_text::html_to_text(html)
            .unwrap_or_else(|_| canvas_serializers::submissions_ext::html_to_text(html));
        let mut item = json!({
            "content_id":m.id,"content_type":m.kind,"readable_type":label,
            "title":m.title,"body":body,"html_url":format!("{}/courses/{course}/{path}",e.call.origin),
            "distance":crate::api::json::oj_round(m.distance),"relevance":relevance
        });
        if let Some(c) = &module_course {
            let sequence = modules::sequence_items_by_asset_id(
                &e.call.ctx,
                &e.call.origin,
                false,
                c,
                Some(e.user_id),
                admin,
                &m.kind,
                &m.id.to_string(),
            )
            .await?;
            item["modules"] = sequence["modules"].clone();
        }
        if status {
            item["published"] = json!(matches!(
                m.state.as_str(),
                "published" | "active" | "locked"
            ));
            item["due_date"] = json!(due);
        }
        results.push(item);
    }
    Ok((results, link))
}
