//! `AddressBook::MessageableUser`, `MessageableUser::Calculator`, `SearchHelper`,
//! and `SearchController#recipients` (`GET /api/v1/search/recipients`,
//! `GET /search/recipients`, `GET /api/v1/conversations/find_recipients`).

pub use canvas_web_core::routes::inbox::address_book::*;
use std::collections::{BTreeMap, HashSet};

use axum::http::{HeaderValue, StatusCode, header};
use axum::response::Response;
use canvas_db::feature_flags::ContextRef;
use canvas_db::inbox_store;
use canvas_db::inbox_store::{AccountBrief, EnrollmentTermBrief, UserBrief};
use canvas_flags::{Env, Target};
use canvas_policy::facts::Settings;
use serde_json::{Map, Value, json};

use super::serialize::{avatar_url_for_user, user_short_name};
use super::{Outcome, format_pronouns, parse_local_id, require_inbox_user, str_to_bool};
use crate::api::{self, ApiError, Call, Fallback, Params};

pub async fn recipients_action(call: Call, lang: Option<String>, _xhr: bool) -> Outcome {
    let login = match require_inbox_user(&call, lang.as_deref(), false).await? {
        Ok(l) => l,
        Err(res) => return Ok(res),
    };
    let me = login.user.id;
    let pool = call.ctx.app.db.default_pool();
    let params = &call.params;

    let root = inbox_store::find_account(pool, call.ctx.domain_root_account.id)
        .await?
        .ok_or(Fallback::NOT_FOUND)?;
    let root_settings = Settings::parse(root.settings.as_deref());
    let can_add_pronouns = root_settings.truthy("can_add_pronouns");

    // 1. Optional `user_id` param: `api_find(User, params[:user_id]).id`
    let target_user_id: Option<i64> = match params.get("user_id") {
        None => None,
        Some(raw) => {
            let found = crate::api::find::user_id(pool, root.id, Some(me), raw).await?;
            let Some(id) = found else { return Err(Fallback::NOT_FOUND) };
            if inbox_store::users_by_ids(pool, &[id]).await?.is_empty() {
                return Err(Fallback::NOT_FOUND);
            }
            Some(id)
        }
    };

    // 2. Validate `context` param (`AddressBook.load_context`)
    let raw_context = params.get("context").filter(|s| !s.is_empty());
    let mut valid_context_str: Option<String> = None;
    let mut loaded_context: Option<(String, i64)> = None;
    if let Some(ctx_str) = raw_context {
        if let Some(parsed) = parse_context_recipient(ctx_str) {
            let exists = match parsed.kind.as_str() {
                "course" => inbox_store::find_course(pool, parsed.id).await?.is_some(),
                "section" => inbox_store::find_section(pool, parsed.id).await?.is_some(),
                "group" | "differentiation_tag" => {
                    inbox_store::find_group(pool, parsed.id).await?.is_some()
                }
                "discussion_topic" => canvas_db::graphql_w17_discussions::topic_context(pool, parsed.id)
                    .await?.is_some(),
                _ => false,
            };
            if exists {
                valid_context_str = Some(ctx_str.to_string());
                loaded_context = Some((parsed.kind, parsed.id));
            } else {
                return Ok(call.error(ApiError::NotFound));
            }
        }
    }

    let mut extra_courses = Vec::new();
    let mut extra_groups = Vec::new();
    if let Some((ref k, id)) = loaded_context {
        match k.as_str() {
            "course" => extra_courses.push(id),
            "section" => {
                if let Some(sec) = inbox_store::find_section(pool, id).await? {
                    extra_courses.push(sec.course_id);
                }
            }
            "group" | "differentiation_tag" => {
                extra_groups.push(id);
                if let Some(g) = inbox_store::find_group(pool, id).await? {
                    if g.context_type == "Course" {
                        extra_courses.push(g.context_id);
                    }
                }
            }
            _ => {}
        }
    }

    let mut ab = AddressBook::load(&call, me, &extra_courses, &extra_groups).await?;

    // Check `restrict_student_access` feature flag
    let site_admin = crate::site_admin::id(&call.ctx).await?;
    let fenv = Env {
        pool,
        registry: &call.ctx.app.flags,
        site_admin_id: Some(site_admin),
        domain_root_account_id: Some(root.id),
        local: call.ctx.app.test_mode,
    };
    let root_target = Target::existing(&fenv, ContextRef::Account(root.id))
        .await?;
    let restrict_student_access = fenv
        .feature_enabled(&root_target, "restrict_student_access")
        .await?;
    let has_student_enrollment = ab
        .my_enrollments
        .iter()
        .any(|e| e.kind == "StudentEnrollment" && e.workflow_state == "active");
    let restrict_to_teachers = restrict_student_access && has_student_enrollment;

    // 3. `user_id` direct lookup path
    if let Some(uid) = target_user_id {
        let from_conv = match params
            .get("from_conversation_id")
            .filter(|s| !s.is_empty())
        {
            Some(raw) => parse_local_id(raw)?,
            None => None,
        };
        let entries = if let Some(ref ctx_str) = valid_context_str {
            let admin_ctx = is_admin_in_context(&call, pool, &ab, me, &loaded_context, site_admin).await?;
            ab.users_in_context(pool, ctx_str, admin_ctx, true, true, false)
                .await?
                .into_iter()
                .filter(|e| e.user.id == uid)
                .collect()
        } else {
            ab.load_messageable_users(pool, &[uid], None, from_conv, true)
                .await?
        };
        let mut out = Vec::new();
        for e in &entries {
            out.push(recipient_user_json(
                &e.user,
                &e.common,
                &call,
                &root,
                can_add_pronouns,
                true,
            ).await?);
        }
        return Ok(call.json(Value::Array(out)));
    }

    // 4. Context / Search path
    let search_str = params.get("search");
    if valid_context_str.is_none() && search_str.is_none() {
        return Ok(call.json(json!([])));
    }

    // Parse permissions[]
    let mut requested_perms: Vec<String> = super::param_array(params, "permissions");
    let messageable_only = params.get("messageable_only").is_some_and(str_to_bool);
    if messageable_only && !requested_perms.iter().any(|p| p == "send_messages") {
        requested_perms.push("send_messages".into());
    }

    // Parse type / types[]
    let mut raw_types: Vec<String> = super::param_array(params, "types");
    if raw_types.is_empty() {
        if let Some(t) = params.get("type").filter(|s| !s.is_empty()) {
            raw_types.push(t.to_string());
        }
    }
    let (want_user, want_context_types): (bool, Vec<&'static str>) = if raw_types.is_empty() {
        (true, vec!["course", "section", "group"])
    } else {
        let mut expanded: Vec<&'static str> = Vec::new();
        let mut has_user = false;
        let mut had_context = false;
        for t in &raw_types {
            match t.as_str() {
                "user" => has_user = true,
                "context" => had_context = true,
                "course" => expanded.push("course"),
                "section" => expanded.push("section"),
                "group" => expanded.push("group"),
                "differentiation_tag" => expanded.push("differentiation_tag"),
                _ => {}
            }
        }
        if had_context {
            for k in ["course", "section", "group"] {
                if !expanded.contains(&k) {
                    expanded.push(k);
                }
            }
        }
        (has_user, expanded)
    };

    let exclude_raw = super::param_array(params, "exclude");
    let (exclude_user_vec, exclude_context_vec) = partition_recipients(&exclude_raw);
    let exclude_users: HashSet<i64> = exclude_user_vec.into_iter().collect();
    let exclude_contexts: HashSet<String> = exclude_context_vec.into_iter().collect();

    let synthetic_contexts = params.get("synthetic_contexts").is_some_and(|s| !s.is_empty() && s != "0" && s != "false");
    let include_inactive = params.get("include_inactive").is_some_and(|s| !s.is_empty() && s != "0" && s != "false");
    let include_concluded = params.get("include_concluded").map_or(true, str_to_bool);
    let search_all_contexts = params.get("search_all_contexts").is_some_and(str_to_bool);
    let skip_visibility_checks = params.get("skip_visibility_checks").is_some_and(str_to_bool);

    // Load all contexts (`load_all_contexts`)
    let loaded_contexts = load_all_contexts(
        &call,
        pool,
        &ab,
        &loaded_context,
        &requested_perms,
        site_admin,
    )
    .await?;

    // Build matching contexts
    let mut skip_users = false;
    let context_items: Vec<Value> = if !want_context_types.is_empty() {
        build_matching_contexts(
            pool,
            &mut ab,
            &loaded_contexts,
            valid_context_str.as_deref(),
            search_str,
            &want_context_types,
            &exclude_contexts,
            synthetic_contexts,
            include_inactive,
            messageable_only,
            search_all_contexts,
            restrict_to_teachers,
            &call.origin,
            &mut skip_users,
        )
        .await?
    } else {
        vec![]
    };

    // Build matching users
    let user_items: Vec<MessageableUserEntry> = if want_user && !skip_users {
        if let Some(ref ctx_str) = valid_context_str {
            let admin_ctx = is_admin_in_context(&call, pool, &ab, me, &loaded_context, site_admin).await?;
            let all_in_ctx = ab
                .users_in_context(
                    pool,
                    ctx_str,
                    admin_ctx,
                    include_concluded,
                    !skip_visibility_checks,
                    restrict_to_teachers,
                )
                .await?;
            all_in_ctx
                .into_iter()
                .filter(|e| !exclude_users.contains(&e.user.id) && user_matches_search(&e.user, search_str))
                .collect()
        } else {
            ab.search_all_users(
                pool,
                search_str,
                &exclude_users,
                !skip_visibility_checks,
                include_concluded,
                restrict_to_teachers,
            )
            .await?
        }
    } else {
        vec![]
    };

    // Pagination (`BookmarkedCollection`)
    // `params[:per_page] = nil if params[:per_page].to_i <= 0`
    let per_page: usize = match params.get("per_page") {
        None => api::paginate::PER_PAGE as usize,
        Some(raw) => {
            let n = api::paginate::ruby_to_i(raw);
            if n <= 0 {
                api::paginate::PER_PAGE as usize
            } else {
                n.clamp(1, api::paginate::MAX_PER_PAGE) as usize
            }
        }
    };

    let has_ctx_col = !want_context_types.is_empty();
    let has_user_col = want_user && !skip_users;
    let user_col_is_merge = valid_context_str.is_none();

    let (page_items, cur_page_str, next_page_str) = paginate_recipients(
        params,
        per_page,
        has_ctx_col,
        has_user_col,
        user_col_is_merge,
        &context_items,
        &user_items,
    )?;

    let include_avatars = page_items.len() <= 100;
    let mut rendered = Vec::with_capacity(page_items.len());
    for item in page_items {
        match item {
            RecipientItem::Context(v) => rendered.push(v),
            RecipientItem::User(u) => {
                rendered.push(recipient_user_json(
                    &u.user,
                    &u.common,
                    &call,
                    &root,
                    can_add_pronouns,
                    include_avatars,
                ).await?);
            }
        }
    }

    let base_url = format!("{}/api/v1/search/recipients", call.origin);
    let link = build_bookmarked_link_header(&base_url, params, per_page, &cur_page_str, next_page_str.as_deref());
    let res = call.json(Value::Array(rendered));
    Ok(api::with_link(res, &link))
}

enum RecipientItem<'a> {
    Context(Value),
    User(&'a MessageableUserEntry),
}

#[allow(clippy::too_many_arguments)]
fn paginate_recipients<'a>(
    params: &Params,
    per_page: usize,
    has_ctx_col: bool,
    has_user_col: bool,
    user_col_is_merge: bool,
    contexts: &'a [Value],
    users: &'a [MessageableUserEntry],
) -> Result<(Vec<RecipientItem<'a>>, String, Option<String>), Fallback> {
    let raw_page = params.get("page").unwrap_or("");
    let cur_bm = decode_bookmark(raw_page)?;

    // Determine start offsets in `contexts` and `users`
    let (ctx_start, user_start) = match &cur_bm {
        None => (0usize, 0usize),
        Some(Value::Array(arr)) => {
            let label = arr.first().and_then(|v| v.as_str()).unwrap_or("");
            if label == "contexts" {
                let idx = arr.last().and_then(|v| v.as_u64()).unwrap_or(0) as usize;
                (idx + 1, 0)
            } else if label == "participants" {
                // Leaf bookmark is [sortable_name, id]
                let leaf = arr.last();
                let target_id = leaf
                    .and_then(|v| v.as_array())
                    .and_then(|a| a.get(1))
                    .and_then(|v| v.as_i64());
                let pos = match target_id {
                    Some(tid) => users
                        .iter()
                        .position(|u| u.user.id == tid)
                        .map_or(users.len(), |i| i + 1),
                    None => 0,
                };
                (contexts.len(), pos)
            } else {
                (0, 0)
            }
        }
        _ => (0, 0),
    };

    let mut page: Vec<RecipientItem<'a>> = Vec::with_capacity(per_page);
    let mut last_ctx_idx: Option<usize> = None;
    let mut last_user: Option<&'a MessageableUserEntry> = None;

    let mut ci = ctx_start;
    while has_ctx_col && ci < contexts.len() && page.len() < per_page {
        page.push(RecipientItem::Context(contexts[ci].clone()));
        last_ctx_idx = Some(ci);
        ci += 1;
    }

    let mut ui = user_start;
    while has_user_col && ui < users.len() && page.len() < per_page {
        page.push(RecipientItem::User(&users[ui]));
        last_user = Some(&users[ui]);
        ui += 1;
    }

    let has_more = (has_ctx_col && ci < contexts.len()) || (has_user_col && ui < users.len());
    let cur_page_str = match &cur_bm {
        Some(bm) => encode_bookmark(bm),
        None => "first".into(),
    };
    let next_page_str = if has_more {
        if let Some(u) = last_user {
            let sname = u.user.sortable_name.clone().unwrap_or_default();
            let bm = if user_col_is_merge {
                json!(["participants", "courses:default", [sname, u.user.id]])
            } else {
                json!(["participants", [sname, u.user.id]])
            };
            Some(encode_bookmark(&bm))
        } else if let Some(idx) = last_ctx_idx {
            let bm = if has_user_col && user_col_is_merge {
                json!(["contexts", "contexts", idx])
            } else {
                json!(["contexts", idx])
            };
            Some(encode_bookmark(&bm))
        } else {
            None
        }
    } else {
        None
    };

    Ok((page, cur_page_str, next_page_str))
}

async fn recipient_user_json(
    user: &UserBrief,
    common: &CommonContexts,
    call: &Call,
    root: &AccountBrief,
    can_add_pronouns: bool,
    include_avatar: bool,
) -> Result<Value, Fallback> {
    let mut obj = Map::new();
    obj.insert("id".into(), json!(user.id));
    obj.insert("name".into(), json!(user_short_name(user)));
    obj.insert("full_name".into(), json!(user.name));
    obj.insert(
        "pronouns".into(),
        format_pronouns(user.pronouns.as_deref(), can_add_pronouns),
    );
    obj.insert("common_courses".into(), common_map_json(&common.courses));
    obj.insert("common_groups".into(), common_map_json(&common.groups));
    if include_avatar {
        obj.insert(
            "avatar_url".into(),
            json!(avatar_url_for_user(user, call, root).await?),
        );
    }
    Ok(Value::Object(obj))
}

#[allow(dead_code)]
fn _unused(_: BTreeMap<i64, EnrollmentTermBrief>, _: StatusCode, _: HeaderValue, _: header::HeaderName, _: Response) {}
