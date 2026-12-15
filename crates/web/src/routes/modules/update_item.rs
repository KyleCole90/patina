//! `PUT /courses/:course_id/modules/items/:id` and `POST` with `_method=put|patch`
//! (`ContextModulesController#update_item`).

use crate::page::error_pages::ErrorAt;
use canvas_core::yaml::{self, Value as Yaml};
use canvas_db::modules_rows::{self as mdb, ContentTagRow, CourseRow};
use canvas_db::pages_store::{self as pdb, UpdateWikiPage, WikiPageRow};
use canvas_policy::enrollment_facts::GroupScope;
use canvas_policy::ids::{CourseId, UserId};
use chrono::NaiveDateTime;

use super::web_actions::content_tag_as_json;
use super::{
    ModPerm, Outcome, check_english, find_course, is_horizon_course, parse_id, require_web_user, wants_json, web_json,
    web_unauthorized_in,
};
use crate::api::params::Param;
use crate::api::{Call, Fallback};

const MAX_ASSET_TITLE_LEN: usize = 255;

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

/// An http(s) URL's host, to tell whether the tool must be reassociated.
fn url_host(u: &str) -> Option<&str> {
    let rest = u
        .strip_prefix("http://")
        .or_else(|| u.strip_prefix("https://"))?;
    let host_end = rest.find(['/', '?', '#', ':']).unwrap_or(rest.len());
    let host = &rest[..host_end];
    (!host.is_empty()).then_some(host)
}

fn is_link_item_type(ct: &str) -> bool {
    matches!(ct, "ExternalUrl" | "ContextExternalTool")
}

fn asset_table(ct: &str) -> Option<&'static str> {
    match ct {
        "Assignment" => Some("assignments"),
        "Attachment" => Some("attachments"),
        "WikiPage" => Some("wiki_pages"),
        "Quizzes::Quiz" => Some("quizzes"),
        "DiscussionTopic" => Some("discussion_topics"),
        _ => None,
    }
}

fn estimated_duration_asset_col(ct: &str) -> Option<&'static str> {
    match ct {
        "Attachment" => Some("attachment_id"),
        "Assignment" => Some("assignment_id"),
        "WikiPage" => Some("wiki_page_id"),
        "Quizzes::Quiz" => Some("quiz_id"),
        "DiscussionTopic" => Some("discussion_topic_id"),
        _ => None,
    }
}

fn safe_asset_title(title: &str) -> String {
    if title.chars().count() > MAX_ASSET_TITLE_LEN {
        title.chars().take(MAX_ASSET_TITLE_LEN).collect()
    } else {
        title.to_string()
    }
}

pub(super) enum AssetRenamePlan {
    None,
    RejectedWiki {
        url: String,
    },
    Assignment {
        id: i64,
        quiz: Option<i64>,
        could_be_locked: Option<bool>,
        topic: Option<i64>,
        title: String,
    },
    Quiz {
        id: i64,
        title: String,
        sync_assignment_id: Option<i64>,
    },
    DiscussionTopic {
        id: i64,
        title: String,
        sync_assignment_id: Option<i64>,
    },
    WikiPage {
        page: WikiPageRow,
        published_first: bool,
        assignment_shard: Option<i64>,
        title: String,
        base_url: String,
    },
}

pub(crate) async fn update_item_action(
    call: Call,
    raw_course: String,
    raw_id: String,
    lang: Option<String>,
    accept: Option<String>,
) -> Outcome {
    require_web_user(&call)?;
    let course = match find_course(&call, &raw_course).await? {
        Ok(c) => c,
        Err(res) => return Ok(res),
    };
    check_english(&call, lang.as_deref(), Some(&course)).await?;
    let tag_id = parse_id(&raw_id)?;
    let pool = call.ctx.app.db.default_pool();
    let me = call.ctx.login.as_ref().map(|l| l.user.id);
    let Some(tag) = mdb::content_tags_by_ids(pool, &[tag_id])
        .await?
        .into_iter()
        .find(|t| {
            t.context_id == course.id
                && t.context_type == "Course"
                && t.tag_type.as_deref() == Some("context_module")
                && !t.deleted()
        })
    else {
        return Err(Fallback::not_found_at(ErrorAt::new("Course", course.id, Some("modules"))));
    };
    let Some(cm_id) = tag.context_module_id else {
        return Err(Fallback::not_found_at(ErrorAt::new("Course", course.id, Some("modules"))));
    };
    let scope = GroupScope {
        users: me.into_iter().map(UserId).collect(),
        courses: vec![CourseId(course.id)],
        ..Default::default()
    };
    let mut perm = ModPerm::load(&call, scope, None, &[cm_id], &[tag.id]).await?;
    let can_update = perm
        .ask(|p| p.grants(p.context_module(cm_id), me.map(UserId), "update"))
        .await?;
    if !can_update {
        return web_unauthorized_in(&call, wants_json(accept.as_deref()), course.id);
    }
    let me = me.expect("require_web_user returned without a login");

    match call.params.value("content_tag") {
        Some(Param::Hash(_)) => {}
        None | Some(Param::Null) => return Err(Fallback::nil_method("[]")),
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

    let is_horizon = is_horizon_course(&perm, &course).await?;
    let ct = tag.content_type_str();
    let p = |k: &str| call.params.value(&format!("content_tag[{k}]"));

    // Rails checks `if params[:content_tag][:title]` (in Ruby: truthy for any string including `""`, falsey for nil/false).
    let title_owned: Option<String> = match p("title") {
        None | Some(Param::Null) | Some(Param::Bool(false)) => None,
        Some(Param::Str(s) | Param::Num(s)) => Some(s.clone()),
        Some(Param::Bool(true)) => Some("t".into()),
        Some(Param::List(_) | Param::Hash(_)) => None,
    };
    let title_param: Option<&str> = title_owned.as_deref();
    let new_title: Option<String> = match title_param {
        Some(s) => Some(s.to_string()),
        None => tag.title.clone(),
    };

    let mut invalid_url = false;
    let mut reassociated_tool: Option<i64> = None;
    let new_url: Option<String> = if is_link_item_type(ct) {
        match p("url") {
            None | Some(Param::Null) | Some(Param::Bool(false)) => tag.url.clone(),
            Some(Param::Str(raw) | Param::Num(raw)) => match crate::ruby_uri::validate_url_with_encoding(pool, raw).await? {
                Some(u) => {
                    if ct == "ContextExternalTool" {
                        let old_host = tag.url.as_deref().and_then(url_host);
                        let new_host = url_host(&u);
                        if old_host != new_host || tag.content_id.is_none() {
                            if let Some(t) =
                                super::add_item::tool_from_url(&perm, &course, Some(&u), None).await?
                            {
                                reassociated_tool = Some(t.id);
                            }
                        }
                    }
                    Some(u)
                }
                None => {
                    invalid_url = true;
                    tag.url.clone()
                }
            },
            Some(Param::Bool(true) | Param::List(_) | Param::Hash(_)) => {
                invalid_url = true;
                tag.url.clone()
            }
        }
    } else {
        tag.url.clone()
    };

    let new_indent: Option<i32> = if !is_horizon {
        match p("indent") {
            None | Some(Param::Null) | Some(Param::Bool(false)) => tag.indent,
            Some(Param::Str(s) | Param::Num(s)) if s.is_empty() => None,
            // `@tag.save` raises before it writes
            Some(Param::Str(s) | Param::Num(s)) => Some(
                crate::api::raised::int4(crate::api::paginate::ruby_to_i128(s))
                    .map_err(crate::api::raised::before_write)?,
            ),
            Some(Param::Bool(true)) => Some(1),
            Some(Param::List(_) | Param::Hash(_)) => Some(0),
        }
    } else {
        tag.indent
    };

    let new_tab: Option<bool> = match p("new_tab") {
        None | Some(Param::Null) | Some(Param::Bool(false)) => tag.new_tab,
        Some(Param::Bool(true) | Param::List(_) | Param::Hash(_)) => Some(true),
        Some(Param::Str(s) | Param::Num(s)) => match s.as_str() {
            "" => None,
            "0" | "f" | "F" | "false" | "FALSE" | "off" | "OFF" => Some(false),
            _ => Some(true),
        },
    };

    let horizon_duration: Option<Option<String>> = if is_horizon {
        let minutes = match p("estimated_duration_minutes") {
            None | Some(Param::Null | Param::Bool(_)) => 0,
            Some(Param::Str(s) | Param::Num(s)) => ruby_to_i(s),
            Some(other) => {
                let n = crate::api::raised::param_to_i(other)
                    .map_err(crate::api::raised::before_write)?;
                i64::try_from(n).unwrap_or(0)
            }
        };
        Some(if minutes == 0 {
            None
        } else {
            Some(format!("PT{minutes}M"))
        })
    } else {
        None
    };

    // Plan asset rename BEFORE writing `content_tags` so any unsupported asset edge case
    // falls back cleanly without a partial DB write.
    let rename_plan = if invalid_url {
        AssetRenamePlan::None
    } else {
        plan_asset_rename(
            pool,
            &mut perm,
            &course,
            &tag,
            title_param,
            new_title.as_deref(),
        )
        .await?
    };

    // Validate preference YAML decoding before any write (for link items).
    let pref_raw = if !invalid_url && is_link_item_type(ct) {
        let raw = mdb::user_preferences_raw(pool, me).await?;
        let parsed = decode_prefs_hash(raw.as_deref())?;
        Some(parsed)
    } else {
        None
    };

    let now = call.ctx.clock.now_naive();

    // 1. Estimated duration (Horizon courses only), matching Rails order before `@tag.save`.
    if let Some(duration) = horizon_duration {
        apply_estimated_duration(pool, &tag, duration.as_deref(), now).await?;
    }
    if invalid_url {
        return Ok(super::web_status_json(
            &call,
            axum::http::StatusCode::BAD_REQUEST,
            super::add_item::invalid_url_errors(),
        ));
    }

    // 2. `@tag.save` (only executes UPDATE if columns changed; always runs `update_could_be_locked`
    //    and `touch_context_module_after_transaction`).
    let tag_changed = new_title != tag.title
        || new_url != tag.url
        || new_indent != tag.indent
        || new_tab != tag.new_tab;
    let tag_mid = canvas_db::master_courses::content_migration_id(pool, "ContentTag", tag.id).await?;
    let mut tag_mc_changed: Vec<&'static str> = Vec::new();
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
        return Ok(super::web_status_json(
            &call,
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
        return Ok(super::web_status_json(
            &call,
            axum::http::StatusCode::BAD_REQUEST,
            serde_json::json!({ "errors": { "title": [{ "attribute": "title", "message": msg, "type": msg }] } }),
        ));
    }
    let saved_tag = if tag_changed {
        let saved = mdb::update_content_tag_fields(
            pool,
            tag.id,
            new_title.as_deref(),
            new_url.as_deref(),
            new_indent,
            new_tab,
            now,
        )
        .await?;
        if let Some(tid) = reassociated_tool {
            let mut tx = pool.begin().await.map_err(Fallback::after_write)?;
            mdb::set_tag_content_id_conn(&mut tx, tag.id, tid).await?;
            tx.commit().await?;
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
        saved
    } else {
        tag.clone()
    };
    if let (Some(table), Some(cid)) = (asset_table(ct), saved_tag.content_id) {
        mdb::mark_could_be_locked(pool, table, &[cid]).await?;
    }
    mdb::touch_context_modules(pool, &[cm_id], now).await?;
    let saved = [super::course_paces::SavedTag { id: tag.id, deleted: false, position_changed: false }];
    super::course_paces::after_tag_saves(pool, &course, &saved, now).await?;

    // 3. `update_module_link_default_tab(@tag)`
    if let Some(mut prefs) = pref_raw {
        update_module_link_default_tab(pool, me, &mut prefs, saved_tag.new_tab.unwrap_or(false), now)
            .await.map_err(crate::api::Fallback::after_write)?;
    }

    // 4. `@tag.update_asset_name!(@current_user) if params[:content_tag][:title]`
    apply_asset_rename(&call, &course, me, rename_plan, now)
        .await
        .map_err(Fallback::after_write)?;

    // 5. `render json: @tag` (uses `@tag` from step 2, matching Rails' in-memory instance).
    let quiz_lti = if saved_tag.content_type_str() == "Assignment" {
        if let Some(cid) = saved_tag.content_id {
            let m = mdb::assignments_basic_meta(pool, &[cid]).await?;
            m.get(&cid).is_some_and(|a| a.quiz_lti)
        } else {
            false
        }
    } else {
        false
    };
    Ok(web_json(&call, content_tag_as_json(&saved_tag, quiz_lti)?))
}

async fn apply_estimated_duration(
    pool: &canvas_db::PgPool,
    tag: &ContentTagRow,
    duration: Option<&str>,
    now: NaiveDateTime,
) -> Result<(), Fallback> {
    let ct = tag.content_type_str();
    let asset_col = estimated_duration_asset_col(ct);
    let existing_id = match (asset_col, tag.content_id) {
        (Some(col), Some(cid)) => {
            if let Some(id) = mdb::find_estimated_duration_id(pool, col, cid).await? {
                Some(id)
            } else {
                mdb::find_estimated_duration_id(pool, "content_tag_id", tag.id).await?
            }
        }
        _ => mdb::find_estimated_duration_id(pool, "content_tag_id", tag.id).await?,
    };

    match (duration, existing_id) {
        (None, Some(id)) => {
            mdb::delete_estimated_duration(pool, id).await?;
        }
        (None, None) => {}
        (Some(dur), Some(id)) => {
            mdb::update_estimated_duration(pool, id, dur, now).await?;
        }
        (Some(dur), None) => {
            if !tag.can_set_estimated_duration() {
                return Ok(());
            }
            let (col, ref_id) = match (asset_col, tag.content_id) {
                (Some(col), Some(cid)) => (col, cid),
                _ => ("content_tag_id", tag.id),
            };
            mdb::insert_estimated_duration(pool, col, ref_id, tag.root_account_id, dur, now)
                .await?;
        }
    }
    Ok(())
}

pub(super) async fn plan_asset_rename(
    pool: &canvas_db::PgPool,
    perm: &mut ModPerm<'_>,
    course: &CourseRow,
    tag: &ContentTagRow,
    title_param: Option<&str>,
    new_title: Option<&str>,
) -> Result<AssetRenamePlan, Fallback> {
    if title_param.is_none() {
        return Ok(AssetRenamePlan::None);
    }
    let ct = tag.content_type_str();
    if matches!(
        ct,
        "ContextExternalTool" | "Attachment" | "ExternalUrl" | "ContextModuleSubHeader"
    ) {
        return Ok(AssetRenamePlan::None);
    }
    let Some(content_id) = tag.content_id else {
        return Ok(AssetRenamePlan::None);
    };
    let Some(asset) = mdb::load_asset_for_rename(pool, course.id, ct, content_id).await? else {
        return Ok(AssetRenamePlan::None);
    };
    let safe = safe_asset_title(new_title.unwrap_or(""));
    if asset.title.as_deref() == Some(safe.as_str()) {
        return Ok(AssetRenamePlan::None);
    }
    match ct {
        "Assignment" => {
            if safe.trim().is_empty() {
                return Ok(AssetRenamePlan::None);
            }
            // AbstractAssignment#update_submittable saves the linked
            // quiz or root topic. Titles are not checkpoint sync attributes.
            use canvas_db::assignments_submittable as linked;
            let kinds = asset.submission_types.as_deref().unwrap_or_default();
            let quiz = if kinds.contains("online_quiz") {
                linked::quiz_for_assignment(pool, asset.id).await?
            } else {
                None
            };
            let topic = if kinds.contains("discussion_topic") {
                linked::topic_for_assignment(pool, asset.id).await?
            } else {
                None
            };
            Ok(AssetRenamePlan::Assignment {
                id: asset.id,
                quiz,
                could_be_locked: asset.could_be_locked,
                topic,
                title: safe,
            })
        }
        "Quizzes::Quiz" => {
            if safe.trim().is_empty() {
                return Ok(AssetRenamePlan::None);
            }
            let sync_assignment_id = asset.assignment_id.filter(|_| {
                matches!(
                    asset.quiz_type.as_deref(),
                    Some("assignment" | "graded_survey")
                )
            });
            Ok(AssetRenamePlan::Quiz {
                id: asset.id,
                title: safe,
                sync_assignment_id,
            })
        }
        "DiscussionTopic" => {
            if safe.trim().is_empty() {
                return Ok(AssetRenamePlan::None);
            }
            Ok(AssetRenamePlan::DiscussionTopic {
                id: asset.id,
                title: safe,
                sync_assignment_id: asset.assignment_id,
            })
        }
        "WikiPage" => {
            if safe.trim().is_empty() {
                return Ok(AssetRenamePlan::None);
            }
            let Some(wiki_id) = asset.wiki_id else {
                return Ok(AssetRenamePlan::None);
            };
            let Some(page) = pdb::find_page_by_id(pool, wiki_id, asset.id, true).await? else {
                return Ok(AssetRenamePlan::None);
            };
            if page.workflow_state == "deleted" {
                return Ok(AssetRenamePlan::None);
            }
            let permanent_links = match perm.env.site_admin_id {
                Some(sa) => perm.account_feature_enabled(sa, "permanent_page_links").await?,
                None => false,
            };
            let safe = if permanent_links {
                safe
            } else {
                let mut conn = pool.acquire().await?;
                let Some(title) = crate::routes::pages::unique_page_title(
                    &mut conn,
                    "Course",
                    course.id,
                    safe.clone(),
                    Some(page.id),
                )
                .await?
                else {
                    // update_asset_name! ignores a failed save, but the in-memory
                    // page still has the slug built by its validation callbacks.
                    let base = crate::stringex::url_for(&safe);
                    let url = wiki_slug(&mut conn, course.id, page.id, base).await?;
                    return Ok(AssetRenamePlan::RejectedWiki { url });
                };
                title
            };
            let base_url = Some(crate::stringex::url_for(&safe))
                .filter(|u| !u.trim().is_empty())
                .unwrap_or_else(|| page.url.clone().unwrap_or_else(|| "page".to_string()));
            Ok(AssetRenamePlan::WikiPage {
                published_first: false,
                assignment_shard: wiki_assignment_shard(perm, course, &page).await?,
                page,
                title: safe,
                base_url,
            })
        }
        _ => Ok(AssetRenamePlan::None),
    }
}

/// The page save hooks only synchronize the assignment when Mastery Paths is enabled.
pub(crate) async fn wiki_slug(
    conn: &mut canvas_db::PgConnection,
    course: i64,
    page: i64,
    base: String,
) -> Result<String, Fallback> {
    let urls = pdb::existing_urls_with_prefix(conn, "Course", course, &base, Some(page)).await?;
    if !urls.contains(&base) {
        return Ok(base);
    }
    let mut n = 2;
    while urls.contains(&format!("{base}-{n}")) {
        n += 1;
    }
    Ok(format!("{base}-{n}"))
}

pub(super) async fn wiki_assignment_shard(
    perm: &mut ModPerm<'_>,
    course: &CourseRow,
    page: &WikiPageRow,
) -> Result<Option<i64>, Fallback> {
    if page.assignment_id.is_some() && super::course_conditional_release_enabled(perm, course).await? {
        return Ok(Some(canvas_db::default_shard_id(perm.env.pool).await?));
    }
    Ok(None)
}

pub(super) async fn sync_wiki_assignment(
    conn: &mut canvas_db::PgConnection,
    page: &WikiPageRow,
    assignment_shard: Option<i64>,
    publishing: bool,
    now: NaiveDateTime,
) -> Result<(), Fallback> {
    if let (Some(aid), Some(shard)) = (page.assignment_id, assignment_shard) {
        let changed_state = mdb::sync_wiki_assignment(
            conn,
            page.context_id,
            aid,
            page.title.as_deref(),
            page.workflow_state == "active",
            publishing,
            now,
        )
        .await
        .map_err(Fallback::after_write)?;
        if changed_state {
            crate::routes::assignments::refresh_participation_counts_in(conn, shard, page.context_id, 1, now).await?;
        }
    }
    Ok(())
}

async fn rename_topic(
    call: &Call,
    course: &CourseRow,
    id: i64,
    title: &str,
    now: NaiveDateTime,
) -> Result<(), Fallback> {
    mdb::update_discussion_topic_title(call.ctx.app.db.default_pool(), id, title, now).await?;
    super::api_modules_writes::update_topic_streams(call, course.id, &[id], true, true, now)
        .await
        .map_err(Fallback::after_write)
}

pub(super) async fn apply_asset_rename(
    call: &Call,
    course: &CourseRow,
    me: i64,
    plan: AssetRenamePlan,
    now: NaiveDateTime,
) -> Result<(), Fallback> {
    let pool = call.ctx.app.db.default_pool();
    match plan {
        AssetRenamePlan::None | AssetRenamePlan::RejectedWiki { .. } => Ok(()),
        AssetRenamePlan::Assignment {
            id,
            title,
            quiz,
            topic,
            could_be_locked,
        } => {
            mdb::update_assignment_title(pool, id, &title, Some(could_be_locked), now)
                .await
                .map_err(Fallback::after_write)?;
            let mid = canvas_db::master_courses::content_migration_id(pool, "Assignment", id).await?;
            crate::master_courses::mark_downstream_if_child(pool, "Assignment", id, mid.as_deref(), canvas_db::master_courses::RestrictedModel::Assignment, &["title"], false, now).await?;
            let mut mod_ids = mdb::sync_content_tags_title(pool, "Assignment", id, &title, now).await?;
            if let Some(qid) = quiz {
                mdb::update_quiz_title(pool, qid, &title, true, now).await?;
                mod_ids.extend(mdb::sync_content_tags_title(pool, "Quizzes::Quiz", qid, &title, now).await?);
            }
            if let Some(tid) = topic {
                rename_topic(call, course, tid, &title, now)
                    .await
                    .map_err(Fallback::after_write)?;
                mod_ids.extend(mdb::sync_content_tags_title(pool, "DiscussionTopic", tid, &title, now).await?);
            }
            mdb::touch_context_modules(pool, &mod_ids, now).await?;
            mdb::touch_course(pool, course.id, now).await?;
            Ok(())
        }
        AssetRenamePlan::Quiz {
            id,
            title,
            sync_assignment_id,
        } => {
            mdb::update_quiz_title(pool, id, &title, false, now).await?;
            let mid = canvas_db::master_courses::content_migration_id(pool, "Quizzes::Quiz", id).await?;
            crate::master_courses::mark_downstream_if_child(pool, "Quizzes::Quiz", id, mid.as_deref(), canvas_db::master_courses::RestrictedModel::Quiz, &["title"], false, now).await?;
            let mut mod_ids =
                mdb::sync_content_tags_title(pool, "Quizzes::Quiz", id, &title, now).await?;
            if let Some(aid) = sync_assignment_id {
                mdb::update_assignment_title(pool, aid, &title, None, now).await.map_err(Fallback::after_write)?;
                mod_ids
                    .extend(mdb::sync_content_tags_title(pool, "Assignment", aid, &title, now).await?);
            }
            mdb::touch_context_modules(pool, &super::unique_i64(mod_ids), now).await?;
            mdb::touch_course(pool, course.id, now).await?;
            Ok(())
        }
        AssetRenamePlan::DiscussionTopic {
            id,
            title,
            sync_assignment_id,
        } => {
            rename_topic(call, course, id, &title, now)
                .await
                .map_err(Fallback::after_write)?;
            let mid = canvas_db::master_courses::content_migration_id(pool, "DiscussionTopic", id).await?;
            crate::master_courses::mark_downstream_if_child(pool, "DiscussionTopic", id, mid.as_deref(), canvas_db::master_courses::RestrictedModel::DiscussionTopic, &["title"], false, now).await?;
            let mut mod_ids =
                mdb::sync_content_tags_title(pool, "DiscussionTopic", id, &title, now).await?;
            if let Some(aid) = sync_assignment_id {
                mdb::update_assignment_title(pool, aid, &title, None, now).await.map_err(Fallback::after_write)?;
                mod_ids
                    .extend(mdb::sync_content_tags_title(pool, "Assignment", aid, &title, now).await?);
            }
            mdb::touch_context_modules(pool, &super::unique_i64(mod_ids), now).await?;
            mdb::touch_course(pool, course.id, now).await?;
            Ok(())
        }
        AssetRenamePlan::WikiPage {
            page,
            published_first,
            assignment_shard,
            title,
            base_url,
        } => {
            let mut tx = pool.begin().await?;
            let final_url = wiki_slug(&mut tx, course.id, page.id, base_url).await?;
            let mut saved = pdb::update_wiki_page(
                &mut tx,
                &UpdateWikiPage {
                    id: page.id,
                    title: &title,
                    url: &final_url,
                    body: page.body.as_deref(),
                    workflow_state: &page.workflow_state,
                    user_id: Some(me),
                    editing_roles: page.editing_roles.as_deref(),
                    revised_at: Some(now),
                    todo_date: page.todo_date,
                    publish_at: page.publish_at,
                    now,
                },
            )
            .await?;
            let lid = pdb::create_lookup(
                &mut tx,
                saved.id,
                "Course",
                course.id,
                course.root_account_id,
                &final_url,
                now,
            )
            .await?;
            saved.current_lookup_id = Some(lid);
            let leading = if published_first {
                publish_version_fields(&saved, false)
            } else {
                vec!["title"]
            };
            let yaml = crate::routes::pages::json::page_version_yaml(
                &mut tx,
                &saved,
                false,
                &leading,
                &crate::routes::calendar::tz::CalTz::utc(),
            )
            .await
            .map_err(Fallback::after_write)?;
            pdb::insert_version(&mut tx, saved.id, &yaml, now).await?;
            sync_wiki_assignment(&mut tx, &saved, assignment_shard, published_first, now).await?;
            pdb::touch_wiki_and_context(&mut tx, saved.wiki_id, "Course", course.id, now).await?;
            tx.commit().await?;
            let mid = canvas_db::master_courses::content_migration_id(pool, "WikiPage", saved.id).await?;
            let mut wp_cols: Vec<&'static str> = vec!["title"];
            if page.url.as_deref() != Some(final_url.as_str()) {
                wp_cols.push("url");
            }
            crate::master_courses::mark_downstream_if_child(
                pool,
                "WikiPage",
                saved.id,
                mid.as_deref(),
                canvas_db::master_courses::RestrictedModel::WikiPage,
                &wp_cols,
                false,
                now,
            )
            .await?;

            let mod_ids =
                mdb::sync_content_tags_title(pool, "WikiPage", saved.id, &title, now).await?;
            mdb::touch_context_modules(pool, &mod_ids, now).await?;
            Ok(())
        }
    }
}

pub(super) fn decode_prefs_hash(raw: Option<&str>) -> Result<Vec<(Yaml, Yaml)>, Fallback> {
    let Some(s) = raw.filter(|t| !t.trim().is_empty()) else {
        return Ok(vec![]);
    };
    match crate::api::raised::yaml(s)? {
        Yaml::Hash(entries) | Yaml::HashWithIndifferentAccess(entries) => Ok(entries),
        Yaml::Nil => Ok(vec![]),
        _ => Err(Fallback::raised(
            "NoMethodError",
            "undefined method '[]' for user preferences".into(),
        )),
    }
}

fn pref_hash_get<'a>(entries: &'a [(Yaml, Yaml)], key: &str) -> Option<&'a Yaml> {
    entries.iter().find_map(|(k, v)| match k {
        Yaml::Symbol(s) | Yaml::Str(s) if s == key => Some(v),
        _ => None,
    })
}

fn pref_hash_set(entries: &mut Vec<(Yaml, Yaml)>, key: &str, value: Yaml) {
    if let Some((_, v)) = entries.iter_mut().find(|(k, _)| {
        matches!(k, Yaml::Symbol(s) | Yaml::Str(s) if s == key)
    }) {
        *v = value;
    } else {
        entries.push((Yaml::Symbol(key.to_string()), value));
    }
}

fn yaml_truthy(v: &Yaml) -> bool {
    !matches!(v, Yaml::Nil | Yaml::Bool(false))
}

pub(super) async fn update_module_link_default_tab(
    pool: &canvas_db::PgPool,
    user_id: i64,
    prefs: &mut Vec<(Yaml, Yaml)>,
    tag_new_tab: bool,
    now: NaiveDateTime,
) -> Result<(), Fallback> {
    const KEY: &str = "module_links_default_new_tab";
    let current = match pref_hash_get(prefs, KEY) {
        None => false,
        Some(Yaml::Symbol(s)) if s == "external" => {
            match mdb::get_user_preference_value(pool, user_id, KEY).await? {
                Some(raw) => {
                    let v = crate::api::raised::yaml(&raw)?;
                    yaml_truthy(&v)
                }
                None => false,
            }
        }
        Some(v) => yaml_truthy(v),
    };
    if current && !tag_new_tab {
        // `false.present?` is false in Rails, so `set_preference(:module_links_default_new_tab, false)`
        // stores `false` directly in `users.preferences` without modifying `user_preference_values`.
        pref_hash_set(prefs, KEY, Yaml::Bool(false));
        let encoded = yaml::encode(&Yaml::Hash(prefs.clone()));
        mdb::update_user_preferences_yaml(pool, user_id, &encoded, now).await?;
    } else if !current && tag_new_tab {
        // `true.present?` is true in Rails: upserts `user_preference_values` and sets `:external`.
        let val_yaml = yaml::encode(&Yaml::Bool(true));
        mdb::upsert_user_preference_value(pool, user_id, KEY, &val_yaml).await?;
        let already_ext =
            matches!(pref_hash_get(prefs, KEY), Some(Yaml::Symbol(s)) if s == "external");
        if !already_ext {
            pref_hash_set(prefs, KEY, Yaml::Symbol("external".into()));
            let encoded = yaml::encode(&Yaml::Hash(prefs.clone()));
            mdb::update_user_preferences_yaml(pool, user_id, &encoded, now).await?;
        }
    }
    Ok(())
}

/// SimplyVersioned emits attributes already read on the model first.
pub(super) fn publish_version_fields(page: &WikiPageRow, bulk: bool) -> Vec<&'static str> {
    let mut fields = vec!["user_id", "publish_at", "context_type", "title", "assignment_id"];
    if bulk {
        fields.swap(0, 1);
    }
    if page.assignment_id.is_some() {
        fields.push("old_assignment_id");
    }
    fields.extend(["body", "revised_at"]);
    fields
}
