//! Route group `discussions` (`rust/docs/route-groups.md`):
//! `AnnouncementsApiController`, `AnnouncementsController` (show redirect),
//! `DiscussionTopicsController` (API actions), `DiscussionTopicsApiController`,
//! `DiscussionEntriesController` (API update/destroy),
//! `DiscussionTopicUsersController`, and `ExternalFeedsController`.

mod a11y_rules;
mod announcements;
pub(crate) mod edit_page;
mod group_edit;
mod group_show;
pub(crate) mod llm_summary;
pub(crate) mod module_action;
pub(crate) mod entry_create;
pub(crate) mod topic_stream;
pub(crate) mod entries;
mod external_feeds;
pub(crate) mod pages;
mod state;
mod w16_b2;
mod topics;
pub(crate) use topics::{duplicate_topic_rows, schedule_copy_delayed_post};


use axum::Router;
use axum::extract::{Path, Request, State};
use axum::http::StatusCode;
use axum::response::Response;
use axum::routing::{delete, get, post, put};
use canvas_core::id::GlobalId;
use canvas_db::discussions_store::{self as ddb, GroupRow};
use canvas_db::serializer_rows as sdb;
use canvas_flags::Env;
use canvas_policy::coursework_facts::{self, CourseworkScope};
use canvas_policy::enrollment_facts::{GroupScope, load_groups};
use canvas_policy::facts::Facts;
use canvas_policy::files_facts::{self, FilesScope};
use canvas_policy::ids::{AccountId, CourseId, UserId};
use canvas_policy::Policy;
use canvas_serializers::discussion::ContextKind;
use canvas_serializers::{Rows, View};
use chrono::NaiveDateTime;

use super::courses::{accept_language, english, english_context, require_user};
use super::ported;
use crate::api::paginate::MAX_PER_PAGE;
use crate::api::{self, ApiError, Call, Fallback, Page, Params};
use crate::policy_flags::PolicyFlags;
use crate::AppState;

pub fn routes() -> Router<AppState> {
    Router::new()
        // --- Announcements API & show redirect ---
        .route("/api/v1/announcements", ported(get(ann_index)))
        .route("/api/v1/announcements.json", ported(get(ann_index)))
        .route(
            "/api/v1/courses/{course_id}/announcements/{announcement_id}/accessibility/scan",
            ported(post(ann_a11y_scan)),
        )
        .route(
            "/api/v1/courses/{course_id}/announcements/{announcement_id}/accessibility/scan.json",
            ported(post(ann_a11y_scan)),
        )
        .route(
            "/api/v1/courses/{course_id}/announcements/{announcement_id}/accessibility/queue_scan",
            ported(post(ann_a11y_queue_scan)),
        )
        .route(
            "/api/v1/courses/{course_id}/announcements/{announcement_id}/accessibility/queue_scan.json",
            ported(post(ann_a11y_queue_scan)),
        )
        .route(
            "/courses/{course_id}/announcements",
            ported(get(pages::course_announcements_index)),
        )
        .route(
            "/courses/{course_id}/announcements/",
            ported(get(pages::course_announcements_index)),
        )
        .route(
            "/groups/{group_id}/announcements",
            ported(get(pages::group_announcements_index)),
        )
        .route(
            "/groups/{group_id}/announcements/",
            ported(get(pages::group_announcements_index)),
        )
        .route(
            "/courses/{course_id}/announcements/{id}",
            ported(get(ann_web_show)),
        )
        .route(
            "/groups/{group_id}/announcements/{id}",
            ported(get(ann_group_web_show)),
        )
        .route(
            "/accounts/{account_id}/announcements",
            ported(get(ann_account_web_index)),
        )
        .route(
            "/accounts/{account_id}/announcements/{id}",
            ported(get(ann_account_web_show)),
        )
        .route(
            "/courses/{course_id}/discussion_topics",
            ported(get(pages::course_topics_index)),
        )
        .route(
            "/courses/{course_id}/discussion_topics/",
            ported(get(pages::course_topics_index)),
        )
        .route(
            "/groups/{group_id}/discussion_topics",
            ported(get(pages::group_topics_index)),
        )
        .route(
            "/groups/{group_id}/discussion_topics/",
            ported(get(pages::group_topics_index)),
        )
        .route(
            "/courses/{course_id}/discussion_topics/new",
            ported(get(pages::course_topics_new)),
        )
        .route(
            "/groups/{group_id}/discussion_topics/new",
            ported(get(pages::group_topics_new)),
        )
        .route(
            "/courses/{course_id}/discussion_topics/{id}",
            ported(get(pages::course_topic_show).delete(course_web_topic_destroy)),
        )
        .route(
            "/courses/{course_id}/discussion_topics/{id}/",
            ported(get(pages::course_topic_show)),
        )
        .route(
            "/groups/{group_id}/discussion_topics/{id}",
            ported(get(pages::group_topic_show).delete(group_web_topic_destroy)),
        )
        .route("/courses/{course_id}/discussion_entries", ported(post(course_web_entry_create)))
        .route("/groups/{group_id}/discussion_entries", ported(post(group_web_entry_create)))
        .route(
            "/courses/{course_id}/discussion_entries/{id}",
            ported(get(course_web_entry_show).delete(course_web_entry_destroy).put(course_web_entry_update).patch(course_web_entry_update)),
        )
        .route(
            "/groups/{group_id}/discussion_entries/{id}",
            ported(get(group_web_entry_show).delete(group_web_entry_destroy).put(group_web_entry_update).patch(group_web_entry_update)),
        )
        .route(
            "/courses/{course_id}/discussion_topics/{id}/edit",
            ported(get(pages::course_topic_edit)),
        )
        .route(
            "/groups/{group_id}/discussion_topics/{id}/edit",
            ported(get(pages::group_topic_edit)),
        )
        .route(
            "/courses/{course_id}/discussion_topics/{id}/insights",
            ported(get(pages::course_topic_insights)),
        )
        .route(
            "/groups/{group_id}/discussion_topics/{id}/insights",
            ported(get(pages::group_topic_insights)),
        )
        .route(
            "/courses/{course_id}/discussion_topics/{id}/{*extras}",
            ported(get(pages::course_topic_show_extras)),
        )
        .route(
            "/groups/{group_id}/discussion_topics/{id}/{*extras}",
            ported(get(pages::group_topic_show_extras)),
        )
        // --- Discussion topics collection & static sub-routes (Course) ---
        .route(
            "/api/v1/courses/{course_id}/discussion_topics",
            ported(get(course_topics_index).post(course_topics_create)),
        )
        .route(
            "/api/v1/courses/{course_id}/discussion_topics.json",
            ported(get(course_topics_index).post(course_topics_create)),
        )
        .route(
            "/api/v1/courses/{course_id}/discussion_topics/reorder",
            ported(post(course_topics_reorder)),
        )
        .route(
            "/api/v1/courses/{course_id}/discussion_topics/reorder.json",
            ported(post(course_topics_reorder)),
        )
        .route(
            "/api/v1/courses/{course_id}/discussion_topics/read_all",
            ported(put(course_mark_all_topics_read)),
        )
        .route(
            "/api/v1/courses/{course_id}/discussion_topics/read_all.json",
            ported(put(course_mark_all_topics_read)),
        )
        .route(
            "/api/v1/courses/{course_id}/discussion_topics/migrate_disallow",
            ported(put(course_migrate_disallow)),
        )
        .route(
            "/api/v1/courses/{course_id}/discussion_topics/migrate_disallow.json",
            ported(put(course_migrate_disallow)),
        )
        .route(
            "/api/v1/courses/{course_id}/discussion_topics/update_discussion_types",
            ported(put(course_update_discussion_types)),
        )
        .route(
            "/api/v1/courses/{course_id}/discussion_topics/update_discussion_types.json",
            ported(put(course_update_discussion_types)),
        )
        // --- Discussion topics collection & static sub-routes (Group) ---
        .route(
            "/api/v1/groups/{group_id}/discussion_topics",
            ported(get(group_topics_index).post(group_topics_create)),
        )
        .route(
            "/api/v1/groups/{group_id}/discussion_topics.json",
            ported(get(group_topics_index).post(group_topics_create)),
        )
        .route(
            "/api/v1/groups/{group_id}/discussion_topics/reorder",
            ported(post(group_topics_reorder)),
        )
        .route(
            "/api/v1/groups/{group_id}/discussion_topics/reorder.json",
            ported(post(group_topics_reorder)),
        )
        .route(
            "/api/v1/groups/{group_id}/discussion_topics/read_all",
            ported(put(group_mark_all_topics_read)),
        )
        .route(
            "/api/v1/groups/{group_id}/discussion_topics/read_all.json",
            ported(put(group_mark_all_topics_read)),
        )
        // --- Single discussion topic (Course) ---
        .route(
            "/api/v1/courses/{course_id}/discussion_topics/{topic_id}",
            ported(
                get(course_topic_show)
                    .put(course_topic_update)
                    .post(course_topic_method_override)
                    .delete(course_topic_destroy),
            ),
        )
        .route(
            "/api/v1/courses/{course_id}/discussion_topics/{topic_id}/duplicate",
            ported(post(course_topic_duplicate)),
        )
        .route(
            "/api/v1/courses/{course_id}/discussion_topics/{topic_id}/duplicate.json",
            ported(post(course_topic_duplicate)),
        )
        .route(
            "/api/v1/courses/{course_id}/discussion_topics/{topic_id}/view",
            ported(get(course_topic_view)),
        )
        .route(
            "/api/v1/courses/{course_id}/discussion_topics/{topic_id}/view.json",
            ported(get(course_topic_view)),
        )
        .route(
            "/api/v1/courses/{course_id}/discussion_topics/{topic_id}/entries",
            ported(get(course_topic_entries).post(course_topic_add_entry)),
        )
        .route(
            "/api/v1/courses/{course_id}/discussion_topics/{topic_id}/entries.json",
            ported(get(course_topic_entries).post(course_topic_add_entry)),
        )
        .route(
            "/api/v1/courses/{course_id}/discussion_topics/{topic_id}/entry_list",
            ported(get(course_topic_entry_list)),
        )
        .route(
            "/api/v1/courses/{course_id}/discussion_topics/{topic_id}/entry_list.json",
            ported(get(course_topic_entry_list)),
        )
        .route(
            "/api/v1/courses/{course_id}/discussion_topics/{topic_id}/entries/{entry_id}",
            ported(put(course_entry_update).delete(course_entry_destroy)),
        )
        .route(
            "/api/v1/courses/{course_id}/discussion_topics/{topic_id}/entries/{entry_id}/replies",
            ported(get(course_entry_replies).post(course_entry_add_reply)),
        )
        .route(
            "/api/v1/courses/{course_id}/discussion_topics/{topic_id}/entries/{entry_id}/replies.json",
            ported(get(course_entry_replies).post(course_entry_add_reply)),
        )
        .route(
            "/api/v1/courses/{course_id}/discussion_topics/{topic_id}/entries/{entry_id}/read",
            ported(put(course_mark_entry_read).delete(course_mark_entry_unread)),
        )
        .route(
            "/api/v1/courses/{course_id}/discussion_topics/{topic_id}/entries/{entry_id}/read.json",
            ported(put(course_mark_entry_read).delete(course_mark_entry_unread)),
        )
        .route(
            "/api/v1/courses/{course_id}/discussion_topics/{topic_id}/entries/{entry_id}/rating",
            ported(post(course_rate_entry)),
        )
        .route(
            "/api/v1/courses/{course_id}/discussion_topics/{topic_id}/entries/{entry_id}/rating.json",
            ported(post(course_rate_entry)),
        )
        .route(
            "/api/v1/courses/{course_id}/discussion_topics/{topic_id}/read",
            ported(put(course_mark_topic_read).delete(course_mark_topic_unread)),
        )
        .route(
            "/api/v1/courses/{course_id}/discussion_topics/{topic_id}/read.json",
            ported(put(course_mark_topic_read).delete(course_mark_topic_unread)),
        )
        .route(
            "/api/v1/courses/{course_id}/discussion_topics/{topic_id}/read_all",
            ported(put(course_mark_all_read).delete(course_mark_all_unread)),
        )
        .route(
            "/api/v1/courses/{course_id}/discussion_topics/{topic_id}/read_all.json",
            ported(put(course_mark_all_read).delete(course_mark_all_unread)),
        )
        .route(
            "/api/v1/courses/{course_id}/discussion_topics/{topic_id}/subscribed",
            ported(put(course_subscribe_topic).delete(course_unsubscribe_topic)),
        )
        .route(
            "/api/v1/courses/{course_id}/discussion_topics/{topic_id}/subscribed.json",
            ported(put(course_subscribe_topic).delete(course_unsubscribe_topic)),
        )
        .route(
            "/api/v1/courses/{course_id}/discussion_topics/{topic_id}/insights",
            ported(get(course_topic_insight).post(course_topic_insight_generation)),
        )
        .route(
            "/api/v1/courses/{course_id}/discussion_topics/{topic_id}/insights/entries",
            ported(get(course_topic_insight_entries)),
        )
        .route(
            "/api/v1/courses/{course_id}/discussion_topics/{topic_id}/insights/entries/{entry_id}",
            ported(put(course_topic_insight_entry_update)),
        )
        .route(
            "/api/v1/courses/{course_id}/discussion_topics/{topic_id}/summaries",
            ported(get(course_topic_find_summary).post(course_topic_find_or_create_summary)),
        )
        .route(
            "/api/v1/courses/{course_id}/discussion_topics/{topic_id}/summaries.json",
            ported(get(course_topic_find_summary).post(course_topic_find_or_create_summary)),
        )
        .route(
            "/api/v1/courses/{course_id}/discussion_topics/{topic_id}/summaries/disable",
            ported(put(course_topic_disable_summary)),
        )
        .route(
            "/api/v1/courses/{course_id}/discussion_topics/{topic_id}/summaries/{summary_id}/feedback",
            ported(post(course_topic_summary_feedback)),
        )
        .route(
            "/api/v1/courses/{course_id}/discussion_topics/{topic_id}/accessibility/scan",
            ported(post(course_topic_a11y_scan)),
        )
        .route(
            "/api/v1/courses/{course_id}/discussion_topics/{topic_id}/accessibility/queue_scan",
            ported(post(course_topic_a11y_queue_scan)),
        )
        .route(
            "/api/v1/courses/{course_id}/discussion_topics/{topic_id}/messageable_users",
            ported(get(course_messageable_users)),
        )
        .route(
            "/api/v1/courses/{course_id}/discussion_topics/{topic_id}/messageable_users.json",
            ported(get(course_messageable_users)),
        )
        // --- Single discussion topic (Group) ---
        .route(
            "/api/v1/groups/{group_id}/discussion_topics/{topic_id}",
            ported(
                get(group_topic_show)
                    .put(group_topic_update)
                    .delete(group_topic_destroy),
            ),
        )
        .route(
            "/api/v1/groups/{group_id}/discussion_topics/{topic_id}/duplicate",
            ported(post(group_topic_duplicate)),
        )
        .route(
            "/api/v1/groups/{group_id}/discussion_topics/{topic_id}/duplicate.json",
            ported(post(group_topic_duplicate)),
        )
        .route(
            "/api/v1/groups/{group_id}/discussion_topics/{topic_id}/view",
            ported(get(group_topic_view)),
        )
        .route(
            "/api/v1/groups/{group_id}/discussion_topics/{topic_id}/view.json",
            ported(get(group_topic_view)),
        )
        .route(
            "/api/v1/groups/{group_id}/discussion_topics/{topic_id}/entries",
            ported(get(group_topic_entries).post(group_topic_add_entry)),
        )
        .route(
            "/api/v1/groups/{group_id}/discussion_topics/{topic_id}/entries.json",
            ported(get(group_topic_entries).post(group_topic_add_entry)),
        )
        .route(
            "/api/v1/groups/{group_id}/discussion_topics/{topic_id}/entry_list",
            ported(get(group_topic_entry_list)),
        )
        .route(
            "/api/v1/groups/{group_id}/discussion_topics/{topic_id}/entry_list.json",
            ported(get(group_topic_entry_list)),
        )
        .route(
            "/api/v1/groups/{group_id}/discussion_topics/{topic_id}/entries/{entry_id}",
            ported(put(group_entry_update).delete(group_entry_destroy)),
        )
        .route(
            "/api/v1/groups/{group_id}/discussion_topics/{topic_id}/entries/{entry_id}/replies",
            ported(get(group_entry_replies).post(group_entry_add_reply)),
        )
        .route(
            "/api/v1/groups/{group_id}/discussion_topics/{topic_id}/entries/{entry_id}/replies.json",
            ported(get(group_entry_replies).post(group_entry_add_reply)),
        )
        .route(
            "/api/v1/groups/{group_id}/discussion_topics/{topic_id}/entries/{entry_id}/read",
            ported(put(group_mark_entry_read).delete(group_mark_entry_unread)),
        )
        .route(
            "/api/v1/groups/{group_id}/discussion_topics/{topic_id}/entries/{entry_id}/read.json",
            ported(put(group_mark_entry_read).delete(group_mark_entry_unread)),
        )
        .route(
            "/api/v1/groups/{group_id}/discussion_topics/{topic_id}/entries/{entry_id}/rating",
            ported(post(group_rate_entry)),
        )
        .route(
            "/api/v1/groups/{group_id}/discussion_topics/{topic_id}/entries/{entry_id}/rating.json",
            ported(post(group_rate_entry)),
        )
        .route(
            "/api/v1/groups/{group_id}/discussion_topics/{topic_id}/read",
            ported(put(group_mark_topic_read).delete(group_mark_topic_unread)),
        )
        .route(
            "/api/v1/groups/{group_id}/discussion_topics/{topic_id}/read.json",
            ported(put(group_mark_topic_read).delete(group_mark_topic_unread)),
        )
        .route(
            "/api/v1/groups/{group_id}/discussion_topics/{topic_id}/read_all",
            ported(put(group_mark_all_read).delete(group_mark_all_unread)),
        )
        .route(
            "/api/v1/groups/{group_id}/discussion_topics/{topic_id}/read_all.json",
            ported(put(group_mark_all_read).delete(group_mark_all_unread)),
        )
        .route(
            "/api/v1/groups/{group_id}/discussion_topics/{topic_id}/subscribed",
            ported(put(group_subscribe_topic).delete(group_unsubscribe_topic)),
        )
        .route(
            "/api/v1/groups/{group_id}/discussion_topics/{topic_id}/subscribed.json",
            ported(put(group_subscribe_topic).delete(group_unsubscribe_topic)),
        )
        .route(
            "/api/v1/groups/{group_id}/discussion_topics/{topic_id}/messageable_users",
            ported(get(group_messageable_users)),
        )
        .route(
            "/api/v1/groups/{group_id}/discussion_topics/{topic_id}/messageable_users.json",
            ported(get(group_messageable_users)),
        )
        .route(
            "/api/v1/groups/{group_id}/discussion_topics/{topic_id}/insights",
            ported(get(group_topic_insight).post(group_topic_insight_generation)),
        )
        .route(
            "/api/v1/groups/{group_id}/discussion_topics/{topic_id}/insights/entries",
            ported(get(group_topic_insight_entries)),
        )
        .route(
            "/api/v1/groups/{group_id}/discussion_topics/{topic_id}/insights/entries/{entry_id}",
            ported(put(group_topic_insight_entry_update)),
        )
        .route(
            "/api/v1/groups/{group_id}/discussion_topics/{topic_id}/summaries",
            ported(get(group_topic_find_summary).post(group_topic_find_or_create_summary)),
        )
        .route(
            "/api/v1/groups/{group_id}/discussion_topics/{topic_id}/summaries/disable",
            ported(put(group_topic_disable_summary)),
        )
        .route(
            "/api/v1/groups/{group_id}/discussion_topics/{topic_id}/summaries/{summary_id}/feedback",
            ported(post(group_topic_summary_feedback)),
        )
        .route(
            "/api/v1/groups/{group_id}/discussion_topics/{topic_id}/accessibility/scan",
            ported(post(group_topic_a11y_scan)),
        )
        .route(
            "/api/v1/groups/{group_id}/discussion_topics/{topic_id}/accessibility/queue_scan",
            ported(post(group_topic_a11y_queue_scan)),
        )
        // --- External Feeds (Course & Group) ---
        .route(
            "/api/v1/courses/{course_id}/external_feeds",
            ported(get(course_feeds_index).post(course_feeds_create)),
        )
        .route(
            "/api/v1/courses/{course_id}/external_feeds.json",
            ported(get(course_feeds_index).post(course_feeds_create)),
        )
        .route(
            "/api/v1/courses/{course_id}/external_feeds/{external_feed_id}",
            ported(delete(course_feeds_destroy)),
        )
        .route(
            "/api/v1/groups/{group_id}/external_feeds",
            ported(get(group_feeds_index).post(group_feeds_create)),
        )
        .route(
            "/api/v1/groups/{group_id}/external_feeds.json",
            ported(get(group_feeds_index).post(group_feeds_create)),
        )
        .route(
            "/api/v1/groups/{group_id}/external_feeds/{external_feed_id}",
            ported(delete(group_feeds_destroy)),
        )
}

// ---------------------------------------------------------------------------
// Axum wrappers
// ---------------------------------------------------------------------------

async fn ann_index(State(app): State<AppState>, req: Request) -> Response {
    let lang = accept_language(&req);
    api::serve(app, req, move |call| announcements::index(call, lang)).await
}

async fn ann_a11y_scan(
    State(app): State<AppState>,
    Path((course_id, announcement_id)): Path<(String, String)>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve_json(app, req, move |call| {
        announcements::accessibility_scan(call, course_id, announcement_id, false, lang)
    })
    .await
}

async fn ann_a11y_queue_scan(
    State(app): State<AppState>,
    Path((course_id, announcement_id)): Path<(String, String)>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve_json(app, req, move |call| {
        announcements::accessibility_scan(call, course_id, announcement_id, true, lang)
    })
    .await
}

async fn ann_web_show(
    State(app): State<AppState>,
    Path((course_id, id)): Path<(String, String)>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve(app, req, move |call| announcements::web_show(call, course_id, id, lang)).await
}

async fn ann_group_web_show(
    State(app): State<AppState>,
    Path((group_id, id)): Path<(String, String)>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve(app, req, move |call| {
        announcements::web_group_show(call, group_id, id, lang)
    })
    .await
}

async fn ann_account_web_index(
    State(app): State<AppState>,
    Path(account_id): Path<String>,
    req: Request,
) -> Response {
    let headers = req.headers().clone();
    crate::page::serve(app, req, move |req| {
        announcements::web_account_index(req, account_id, headers)
    })
    .await
}

async fn ann_account_web_show(State(app): State<AppState>, req: Request) -> Response {
    api::serve(app, req, announcements::web_account_show).await
}

async fn course_topics_index(
    State(app): State<AppState>,
    Path(course_id): Path<String>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve(app, req, move |call| topics::index(call, ContextParam::Course(course_id), lang)).await
}

async fn group_topics_index(
    State(app): State<AppState>,
    Path(group_id): Path<String>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve(app, req, move |call| topics::index(call, ContextParam::Group(group_id), lang)).await
}

async fn course_topics_create(
    State(app): State<AppState>,
    Path(course_id): Path<String>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve_json(app, req, move |call| {
        topics::create(call, ContextParam::Course(course_id), lang)
    })
    .await
}

async fn group_topics_create(
    State(app): State<AppState>,
    Path(group_id): Path<String>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve_json(app, req, move |call| {
        topics::create(call, ContextParam::Group(group_id), lang)
    })
    .await
}

async fn course_topics_reorder(
    State(app): State<AppState>,
    Path(course_id): Path<String>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve_json(app, req, move |call| {
        topics::reorder(call, ContextParam::Course(course_id), lang)
    })
    .await
}

async fn group_topics_reorder(
    State(app): State<AppState>,
    Path(group_id): Path<String>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve_json(app, req, move |call| {
        topics::reorder(call, ContextParam::Group(group_id), lang)
    })
    .await
}

async fn course_topic_show(
    State(app): State<AppState>,
    Path((course_id, topic_id)): Path<(String, String)>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve(app, req, move |call| {
        topics::show(call, ContextParam::Course(course_id), topic_id, lang)
    })
    .await
}

async fn group_topic_show(
    State(app): State<AppState>,
    Path((group_id, topic_id)): Path<(String, String)>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve(app, req, move |call| {
        topics::show(call, ContextParam::Group(group_id), topic_id, lang)
    })
    .await
}

async fn course_topic_update(
    State(app): State<AppState>,
    Path((course_id, topic_id)): Path<(String, String)>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    let (req, raw) = match crate::routes::raw_request::RawRequest::split(req).await {
        Ok(x) => x,
        Err(res) => return res,
    };
    api::serve_json(app, req, move |call| {
        topics::update(call, ContextParam::Course(course_id), topic_id, lang, Some(raw))
    })
    .await
}

/// `Rack::MethodOverride`: a form POST with `_method=put` (the calendar's
/// planner edits) is the update; anything else is Rails' 404.
async fn course_topic_method_override(
    State(app): State<AppState>,
    Path((course_id, topic_id)): Path<(String, String)>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    // Rack reads `_method` from a form body only
    let form = req.headers().get(axum::http::header::CONTENT_TYPE).and_then(|v| v.to_str().ok()).is_some_and(|ct| {
        ct.starts_with("application/x-www-form-urlencoded") || ct.starts_with("multipart/form-data")
    });
    api::serve_json(app, req, move |mut call| async move {
        match call.params.get("_method").map(str::to_ascii_lowercase).as_deref().filter(|_| form) {
            Some("put") | Some("patch") => {
                // routed already, so `check_no_method_override` must not see it
                call.params.remove("_method");
                topics::update(call, ContextParam::Course(course_id), topic_id, lang, None).await
            }
            _ => Err(Fallback::method_override_or_no_route(call.params.get("_method").filter(|_| form))),
        }
    })
    .await
}

async fn group_topic_update(
    State(app): State<AppState>,
    Path((group_id, topic_id)): Path<(String, String)>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve_json(app, req, move |call| {
        topics::update(call, ContextParam::Group(group_id), topic_id, lang, None)
    })
    .await
}

async fn course_topic_destroy(
    State(app): State<AppState>,
    Path((course_id, topic_id)): Path<(String, String)>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve_json(app, req, move |call| {
        topics::destroy(call, ContextParam::Course(course_id), topic_id, lang)
    })
    .await
}

async fn group_topic_destroy(
    State(app): State<AppState>,
    Path((group_id, topic_id)): Path<(String, String)>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve_json(app, req, move |call| {
        topics::destroy(call, ContextParam::Group(group_id), topic_id, lang)
    })
    .await
}

async fn course_topic_duplicate(
    State(app): State<AppState>,
    Path((course_id, topic_id)): Path<(String, String)>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve_json(app, req, move |call| {
        topics::duplicate(call, ContextParam::Course(course_id), topic_id, lang)
    })
    .await
}

async fn group_topic_duplicate(
    State(app): State<AppState>,
    Path((group_id, topic_id)): Path<(String, String)>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve_json(app, req, move |call| {
        topics::duplicate(call, ContextParam::Group(group_id), topic_id, lang)
    })
    .await
}

async fn course_topic_view(
    State(app): State<AppState>,
    Path((course_id, topic_id)): Path<(String, String)>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve(app, req, move |call| {
        entries::view_action(call, ContextParam::Course(course_id), topic_id, lang)
    })
    .await
}

async fn group_topic_view(
    State(app): State<AppState>,
    Path((group_id, topic_id)): Path<(String, String)>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve(app, req, move |call| {
        entries::view_action(call, ContextParam::Group(group_id), topic_id, lang)
    })
    .await
}

async fn course_topic_entries(
    State(app): State<AppState>,
    Path((course_id, topic_id)): Path<(String, String)>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve(app, req, move |call| {
        entries::entries(call, ContextParam::Course(course_id), topic_id, lang)
    })
    .await
}

async fn group_topic_entries(
    State(app): State<AppState>,
    Path((group_id, topic_id)): Path<(String, String)>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve(app, req, move |call| {
        entries::entries(call, ContextParam::Group(group_id), topic_id, lang)
    })
    .await
}

async fn course_topic_add_entry(
    State(app): State<AppState>,
    Path((course_id, topic_id)): Path<(String, String)>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve_json_upload(app, req, "attachment", move |call, upload| {
        entries::add_entry(call, ContextParam::Course(course_id), topic_id, lang, upload)
    })
    .await
}

async fn group_topic_add_entry(
    State(app): State<AppState>,
    Path((group_id, topic_id)): Path<(String, String)>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve_json_upload(app, req, "attachment", move |call, upload| {
        entries::add_entry(call, ContextParam::Group(group_id), topic_id, lang, upload)
    })
    .await
}

async fn course_topic_entry_list(
    State(app): State<AppState>,
    Path((course_id, topic_id)): Path<(String, String)>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve(app, req, move |call| {
        entries::entry_list(call, ContextParam::Course(course_id), topic_id, lang)
    })
    .await
}

async fn group_topic_entry_list(
    State(app): State<AppState>,
    Path((group_id, topic_id)): Path<(String, String)>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve(app, req, move |call| {
        entries::entry_list(call, ContextParam::Group(group_id), topic_id, lang)
    })
    .await
}

async fn course_entry_replies(
    State(app): State<AppState>,
    Path((course_id, topic_id, entry_id)): Path<(String, String, String)>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve(app, req, move |call| {
        entries::replies(call, ContextParam::Course(course_id), topic_id, entry_id, lang)
    })
    .await
}

async fn group_entry_replies(
    State(app): State<AppState>,
    Path((group_id, topic_id, entry_id)): Path<(String, String, String)>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve(app, req, move |call| {
        entries::replies(call, ContextParam::Group(group_id), topic_id, entry_id, lang)
    })
    .await
}

async fn course_entry_add_reply(
    State(app): State<AppState>,
    Path((course_id, topic_id, entry_id)): Path<(String, String, String)>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve_json_upload(app, req, "attachment", move |call, upload| {
        entries::add_reply(call, ContextParam::Course(course_id), topic_id, entry_id, lang, upload)
    })
    .await
}

async fn group_entry_add_reply(
    State(app): State<AppState>,
    Path((group_id, topic_id, entry_id)): Path<(String, String, String)>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve_json_upload(app, req, "attachment", move |call, upload| {
        entries::add_reply(call, ContextParam::Group(group_id), topic_id, entry_id, lang, upload)
    })
    .await
}

async fn course_entry_update(
    State(app): State<AppState>,
    Path((course_id, topic_id, entry_id)): Path<(String, String, String)>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve_json(app, req, move |call| {
        entries::update_entry(call, ContextParam::Course(course_id), topic_id, entry_id, lang)
    })
    .await
}

async fn group_entry_update(
    State(app): State<AppState>,
    Path((group_id, topic_id, entry_id)): Path<(String, String, String)>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve_json(app, req, move |call| {
        entries::update_entry(call, ContextParam::Group(group_id), topic_id, entry_id, lang)
    })
    .await
}

async fn course_entry_destroy(
    State(app): State<AppState>,
    Path((course_id, topic_id, entry_id)): Path<(String, String, String)>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve_json(app, req, move |call| {
        entries::destroy_entry(call, ContextParam::Course(course_id), topic_id, entry_id, lang)
    })
    .await
}

async fn group_entry_destroy(
    State(app): State<AppState>,
    Path((group_id, topic_id, entry_id)): Path<(String, String, String)>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve_json(app, req, move |call| {
        entries::destroy_entry(call, ContextParam::Group(group_id), topic_id, entry_id, lang)
    })
    .await
}

async fn course_rate_entry(
    State(app): State<AppState>,
    Path((course_id, topic_id, entry_id)): Path<(String, String, String)>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve_json(app, req, move |call| {
        entries::rate_entry(call, ContextParam::Course(course_id), topic_id, entry_id, lang)
    })
    .await
}

async fn group_rate_entry(
    State(app): State<AppState>,
    Path((group_id, topic_id, entry_id)): Path<(String, String, String)>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve_json(app, req, move |call| {
        entries::rate_entry(call, ContextParam::Group(group_id), topic_id, entry_id, lang)
    })
    .await
}

async fn course_mark_all_topics_read(
    State(app): State<AppState>,
    Path(course_id): Path<String>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve_json(app, req, move |call| {
        state::mark_all_topics_read(call, ContextParam::Course(course_id), lang)
    })
    .await
}

async fn group_mark_all_topics_read(
    State(app): State<AppState>,
    Path(group_id): Path<String>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve_json(app, req, move |call| {
        state::mark_all_topics_read(call, ContextParam::Group(group_id), lang)
    })
    .await
}

async fn course_mark_topic_read(
    State(app): State<AppState>,
    Path((course_id, topic_id)): Path<(String, String)>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve_json(app, req, move |call| {
        state::mark_topic_read_state(call, ContextParam::Course(course_id), topic_id, "read", lang)
    })
    .await
}

async fn course_mark_topic_unread(
    State(app): State<AppState>,
    Path((course_id, topic_id)): Path<(String, String)>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve_json(app, req, move |call| {
        state::mark_topic_read_state(call, ContextParam::Course(course_id), topic_id, "unread", lang)
    })
    .await
}

async fn group_mark_topic_read(
    State(app): State<AppState>,
    Path((group_id, topic_id)): Path<(String, String)>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve_json(app, req, move |call| {
        state::mark_topic_read_state(call, ContextParam::Group(group_id), topic_id, "read", lang)
    })
    .await
}

async fn group_mark_topic_unread(
    State(app): State<AppState>,
    Path((group_id, topic_id)): Path<(String, String)>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve_json(app, req, move |call| {
        state::mark_topic_read_state(call, ContextParam::Group(group_id), topic_id, "unread", lang)
    })
    .await
}

async fn course_mark_all_read(
    State(app): State<AppState>,
    Path((course_id, topic_id)): Path<(String, String)>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve_json(app, req, move |call| {
        state::mark_all_read_state(call, ContextParam::Course(course_id), topic_id, "read", lang)
    })
    .await
}

async fn course_mark_all_unread(
    State(app): State<AppState>,
    Path((course_id, topic_id)): Path<(String, String)>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve_json(app, req, move |call| {
        state::mark_all_read_state(call, ContextParam::Course(course_id), topic_id, "unread", lang)
    })
    .await
}

async fn group_mark_all_read(
    State(app): State<AppState>,
    Path((group_id, topic_id)): Path<(String, String)>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve_json(app, req, move |call| {
        state::mark_all_read_state(call, ContextParam::Group(group_id), topic_id, "read", lang)
    })
    .await
}

async fn group_mark_all_unread(
    State(app): State<AppState>,
    Path((group_id, topic_id)): Path<(String, String)>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve_json(app, req, move |call| {
        state::mark_all_read_state(call, ContextParam::Group(group_id), topic_id, "unread", lang)
    })
    .await
}

async fn course_mark_entry_read(
    State(app): State<AppState>,
    Path((course_id, topic_id, entry_id)): Path<(String, String, String)>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve_json(app, req, move |call| {
        state::mark_entry_read_state(
            call,
            ContextParam::Course(course_id),
            topic_id,
            entry_id,
            "read",
            lang,
        )
    })
    .await
}

async fn course_mark_entry_unread(
    State(app): State<AppState>,
    Path((course_id, topic_id, entry_id)): Path<(String, String, String)>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve_json(app, req, move |call| {
        state::mark_entry_read_state(
            call,
            ContextParam::Course(course_id),
            topic_id,
            entry_id,
            "unread",
            lang,
        )
    })
    .await
}

async fn group_mark_entry_read(
    State(app): State<AppState>,
    Path((group_id, topic_id, entry_id)): Path<(String, String, String)>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve_json(app, req, move |call| {
        state::mark_entry_read_state(
            call,
            ContextParam::Group(group_id),
            topic_id,
            entry_id,
            "read",
            lang,
        )
    })
    .await
}

async fn group_mark_entry_unread(
    State(app): State<AppState>,
    Path((group_id, topic_id, entry_id)): Path<(String, String, String)>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve_json(app, req, move |call| {
        state::mark_entry_read_state(
            call,
            ContextParam::Group(group_id),
            topic_id,
            entry_id,
            "unread",
            lang,
        )
    })
    .await
}

async fn course_subscribe_topic(
    State(app): State<AppState>,
    Path((course_id, topic_id)): Path<(String, String)>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve_json(app, req, move |call| {
        state::set_subscribed(call, ContextParam::Course(course_id), topic_id, true, lang)
    })
    .await
}

async fn course_unsubscribe_topic(
    State(app): State<AppState>,
    Path((course_id, topic_id)): Path<(String, String)>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve_json(app, req, move |call| {
        state::set_subscribed(call, ContextParam::Course(course_id), topic_id, false, lang)
    })
    .await
}

async fn group_subscribe_topic(
    State(app): State<AppState>,
    Path((group_id, topic_id)): Path<(String, String)>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve_json(app, req, move |call| {
        state::set_subscribed(call, ContextParam::Group(group_id), topic_id, true, lang)
    })
    .await
}

async fn group_unsubscribe_topic(
    State(app): State<AppState>,
    Path((group_id, topic_id)): Path<(String, String)>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve_json(app, req, move |call| {
        state::set_subscribed(call, ContextParam::Group(group_id), topic_id, false, lang)
    })
    .await
}

async fn course_topic_insight(
    State(app): State<AppState>,
    Path((course_id, topic_id)): Path<(String, String)>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve(app, req, move |call| {
        state::insight(call, ContextParam::Course(course_id), topic_id, lang)
    })
    .await
}

async fn group_topic_insight(
    State(app): State<AppState>,
    Path((group_id, topic_id)): Path<(String, String)>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve(app, req, move |call| {
        state::insight(call, ContextParam::Group(group_id), topic_id, lang)
    })
    .await
}

async fn course_topic_insight_generation(
    State(app): State<AppState>,
    Path((course_id, topic_id)): Path<(String, String)>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve_json(app, req, move |call| {
        state::insight_generation(call, ContextParam::Course(course_id), topic_id, lang)
    })
    .await
}

async fn group_topic_insight_generation(
    State(app): State<AppState>,
    Path((group_id, topic_id)): Path<(String, String)>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve_json(app, req, move |call| {
        state::insight_generation(call, ContextParam::Group(group_id), topic_id, lang)
    })
    .await
}

async fn course_topic_insight_entries(
    State(app): State<AppState>,
    Path((course_id, topic_id)): Path<(String, String)>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve(app, req, move |call| {
        state::insight_entries(call, ContextParam::Course(course_id), topic_id, lang)
    })
    .await
}

async fn group_topic_insight_entries(
    State(app): State<AppState>,
    Path((group_id, topic_id)): Path<(String, String)>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve(app, req, move |call| {
        state::insight_entries(call, ContextParam::Group(group_id), topic_id, lang)
    })
    .await
}

async fn course_topic_insight_entry_update(
    State(app): State<AppState>,
    Path((course_id, topic_id, entry_id)): Path<(String, String, String)>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve_json(app, req, move |call| {
        state::insight_entry_update(call, ContextParam::Course(course_id), topic_id, entry_id, lang)
    })
    .await
}

async fn group_topic_insight_entry_update(
    State(app): State<AppState>,
    Path((group_id, topic_id, entry_id)): Path<(String, String, String)>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve_json(app, req, move |call| {
        state::insight_entry_update(call, ContextParam::Group(group_id), topic_id, entry_id, lang)
    })
    .await
}

async fn course_topic_find_summary(
    State(app): State<AppState>,
    Path((course_id, topic_id)): Path<(String, String)>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve(app, req, move |call| {
        state::find_summary(call, ContextParam::Course(course_id), topic_id, lang)
    })
    .await
}

async fn group_topic_find_summary(
    State(app): State<AppState>,
    Path((group_id, topic_id)): Path<(String, String)>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve(app, req, move |call| {
        state::find_summary(call, ContextParam::Group(group_id), topic_id, lang)
    })
    .await
}

async fn course_topic_find_or_create_summary(
    State(app): State<AppState>,
    Path((course_id, topic_id)): Path<(String, String)>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve_json(app, req, move |call| {
        state::find_or_create_summary(call, ContextParam::Course(course_id), topic_id, lang)
    })
    .await
}

async fn group_topic_find_or_create_summary(
    State(app): State<AppState>,
    Path((group_id, topic_id)): Path<(String, String)>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve_json(app, req, move |call| {
        state::find_or_create_summary(call, ContextParam::Group(group_id), topic_id, lang)
    })
    .await
}

async fn course_topic_disable_summary(
    State(app): State<AppState>,
    Path((course_id, topic_id)): Path<(String, String)>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve_json(app, req, move |call| {
        state::disable_summary(call, ContextParam::Course(course_id), topic_id, lang)
    })
    .await
}

async fn group_topic_disable_summary(
    State(app): State<AppState>,
    Path((group_id, topic_id)): Path<(String, String)>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve_json(app, req, move |call| {
        state::disable_summary(call, ContextParam::Group(group_id), topic_id, lang)
    })
    .await
}

async fn course_topic_summary_feedback(
    State(app): State<AppState>,
    Path((course_id, topic_id, summary_id)): Path<(String, String, String)>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve_json(app, req, move |call| {
        state::summary_feedback(call, ContextParam::Course(course_id), topic_id, summary_id, lang)
    })
    .await
}

async fn group_topic_summary_feedback(
    State(app): State<AppState>,
    Path((group_id, topic_id, summary_id)): Path<(String, String, String)>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve_json(app, req, move |call| {
        state::summary_feedback(call, ContextParam::Group(group_id), topic_id, summary_id, lang)
    })
    .await
}

async fn course_topic_a11y_scan(
    State(app): State<AppState>,
    Path((course_id, topic_id)): Path<(String, String)>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve_json(app, req, move |call| {
        announcements::topic_accessibility_scan(call, ContextParam::Course(course_id), topic_id, false, lang)
    })
    .await
}

async fn course_topic_a11y_queue_scan(
    State(app): State<AppState>,
    Path((course_id, topic_id)): Path<(String, String)>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve_json(app, req, move |call| {
        announcements::topic_accessibility_scan(call, ContextParam::Course(course_id), topic_id, true, lang)
    })
    .await
}

async fn group_topic_a11y_scan(
    State(app): State<AppState>,
    Path((group_id, topic_id)): Path<(String, String)>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve_json(app, req, move |call| {
        announcements::topic_accessibility_scan(call, ContextParam::Group(group_id), topic_id, false, lang)
    })
    .await
}

async fn group_topic_a11y_queue_scan(
    State(app): State<AppState>,
    Path((group_id, topic_id)): Path<(String, String)>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve_json(app, req, move |call| {
        announcements::topic_accessibility_scan(call, ContextParam::Group(group_id), topic_id, true, lang)
    })
    .await
}

async fn course_migrate_disallow(
    State(app): State<AppState>,
    Path(course_id): Path<String>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve_json(app, req, move |call| state::migrate_disallow(call, course_id, lang)).await
}

async fn course_update_discussion_types(
    State(app): State<AppState>,
    Path(course_id): Path<String>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve_json(app, req, move |call| state::update_discussion_types(call, course_id, lang)).await
}

async fn course_messageable_users(
    State(app): State<AppState>,
    Path((course_id, topic_id)): Path<(String, String)>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve(app, req, move |call| {
        state::messageable_users(call, ContextParam::Course(course_id), topic_id, lang)
    })
    .await
}

async fn group_messageable_users(
    State(app): State<AppState>,
    Path((group_id, topic_id)): Path<(String, String)>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve(app, req, move |call| {
        state::messageable_users(call, ContextParam::Group(group_id), topic_id, lang)
    })
    .await
}

async fn course_feeds_index(
    State(app): State<AppState>,
    Path(course_id): Path<String>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve(app, req, move |call| {
        external_feeds::index(call, ContextParam::Course(course_id), lang)
    })
    .await
}

async fn group_feeds_index(
    State(app): State<AppState>,
    Path(group_id): Path<String>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve(app, req, move |call| {
        external_feeds::index(call, ContextParam::Group(group_id), lang)
    })
    .await
}

async fn course_feeds_create(
    State(app): State<AppState>,
    Path(course_id): Path<String>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve_json(app, req, move |call| {
        external_feeds::create(call, ContextParam::Course(course_id), lang)
    })
    .await
}

async fn group_feeds_create(
    State(app): State<AppState>,
    Path(group_id): Path<String>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve_json(app, req, move |call| {
        external_feeds::create(call, ContextParam::Group(group_id), lang)
    })
    .await
}

async fn course_feeds_destroy(
    State(app): State<AppState>,
    Path((course_id, feed_id)): Path<(String, String)>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve_json(app, req, move |call| {
        external_feeds::destroy(call, ContextParam::Course(course_id), feed_id, lang)
    })
    .await
}

async fn group_feeds_destroy(
    State(app): State<AppState>,
    Path((group_id, feed_id)): Path<(String, String)>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve_json(app, req, move |call| {
        external_feeds::destroy(call, ContextParam::Group(group_id), feed_id, lang)
    })
    .await
}

// ---------------------------------------------------------------------------
// Shared helpers for discussion handlers
// ---------------------------------------------------------------------------

pub(crate) enum ContextParam {
    Course(String),
    Group(String),
}

pub(crate) enum ResolvedContext {
    Course(sdb::Course),
    Group(GroupRow),
}

impl ResolvedContext {
    pub fn kind(&self) -> ContextKind {
        match self {
            ResolvedContext::Course(c) => ContextKind::Course(c.id),
            ResolvedContext::Group(g) => ContextKind::Group(g.id),
        }
    }

    pub fn context_type(&self) -> &'static str {
        match self {
            ResolvedContext::Course(_) => "Course",
            ResolvedContext::Group(_) => "Group",
        }
    }

    pub fn id(&self) -> i64 {
        match self {
            ResolvedContext::Course(c) => c.id,
            ResolvedContext::Group(g) => g.id,
        }
    }

    pub fn api_prefix(&self) -> String {
        match self {
            ResolvedContext::Course(c) => format!("/api/v1/courses/{}", c.id),
            ResolvedContext::Group(g) => format!("/api/v1/groups/{}", g.id),
        }
    }
}

/// `log_asset_access(@topic, "topics", "topics", "participate")`, with the
/// user's enrollment or group membership as `@context_membership`. An
/// Announcement's `asset_string` names its base class, `discussion_topic`.
pub(crate) async fn log_topic_participate(
    pool: &canvas_db::PgPool,
    ctx: &ResolvedContext,
    me: i64,
    topic_id: i64,
    title: Option<&str>,
    now: NaiveDateTime,
) -> Result<(), canvas_db::Error> {
    let (root_account, membership) = match ctx {
        ResolvedContext::Course(c) => {
            let enr = ddb::user_course_enrollment_feed(pool, c.id, me).await?;
            (c.root_account_id, enr.map(|(_, t)| t))
        }
        ResolvedContext::Group(g) => {
            let gm = ddb::user_group_membership_uuid(pool, g.id, me).await?;
            (g.root_account_id, gm.map(|_| "GroupMembership".to_string()))
        }
    };
    ddb::log_asset_participate(
        pool,
        me,
        ctx.context_type(),
        ctx.id(),
        root_account,
        &format!("discussion_topic_{topic_id}"),
        "topics",
        "topics",
        title,
        membership.as_deref(),
        now,
    )
    .await?;
    Ok(())
}

pub(crate) fn strip_json_ext(raw: &str) -> &str {
    raw.strip_suffix(".json").unwrap_or(raw)
}

pub(crate) fn parse_local_id(raw: &str, what: &'static str) -> Result<i64, Fallback> {
    let s = strip_json_ext(raw);
    let id = GlobalId::parse(s).ok_or(Fallback(what))?;
    Ok(id.0)
}

pub(crate) fn check_no_method_override(call: &Call) -> Result<(), Fallback> {
    // `Rack::MethodOverride` only reroutes a POST to another verb; `$.ajaxJSON` also
    // sends `_method=POST`, which changes nothing.
    let no_op = call.params.get("_method").is_some_and(|m| m.eq_ignore_ascii_case("post"));
    if call.params.has("_method") && !no_op {
        return Err(Fallback("_method override"));
    }
    Ok(())
}

pub(crate) async fn check_utc_user_and_root(call: &Call) -> Result<(), Fallback> {
    check_utc_user_and_root_with(call, false).await
}

/// `check_utc_user_and_root`, letting a non-UTC user through when the caller
/// only reads absolute times (`zoned_dates_absolute`).
pub(crate) async fn check_utc_user_and_root_with(call: &Call, user_zone_ok: bool) -> Result<(), Fallback> {
    let pool = call.ctx.app.db.default_pool();
    if let Some(root) = canvas_db::accounts::layout(pool, call.ctx.domain_root_account.id).await? {
        if root.default_time_zone.as_deref().is_some_and(|tz| tz != "UTC") {
            return Err(Fallback("non-UTC root account time zone"));
        }
    }
    if let Some(login) = &call.ctx.login {
        if let Some(profile) = canvas_db::users::profile(pool, login.user.id).await? {
            if !user_zone_ok && profile.time_zone.as_deref().is_some_and(|tz| tz != "UTC") {
                return Err(Fallback("non-UTC user time zone"));
            }
        }
    }
    Ok(())
}

pub(crate) async fn resolve_context(
    call: &Call,
    param: &ContextParam,
) -> Result<Result<ResolvedContext, Response>, Fallback> {
    let pool = call.ctx.app.db.default_pool();
    match param {
        ContextParam::Course(raw) => {
            let id = parse_local_id(raw, "api_find with a non-numeric course_id")?;
            let Some(course) = sdb::courses(pool, &[id]).await?.pop() else {
                return Ok(Err(call.error(ApiError::NotFound)));
            };
            if course.workflow_state == "deleted" {
                crate::api::find::deleted_course(&call.ctx)?;
                return Ok(Err(call.error(ApiError::NotFound)));
            }
            english_context(call, &course).await?;
            Ok(Ok(ResolvedContext::Course(course)))
        }
        ContextParam::Group(raw) => {
            let id = parse_local_id(raw, "api_find with a non-numeric group_id")?;
            let Some(group) = ddb::groups_by_ids(pool, &[id]).await?.pop() else {
                return Ok(Err(call.error(ApiError::NotFound)));
            };
            if group.workflow_state == "deleted" {
                return Ok(Err(call.error(ApiError::NotFound)));
            }
            if group.context_type == "Course" {
                if let Some(course) = sdb::courses(pool, &[group.context_id]).await?.pop() {
                    english_context(call, &course).await?;
                }
            }
            Ok(Ok(ResolvedContext::Group(group)))
        }
    }
}

pub(crate) struct DiscPerm<'a> {
    pub facts: Facts,
    pub flags: PolicyFlags<'a>,
    pub env: Env<'a>,
    pub now: NaiveDateTime,
    /// `Time.zone`, for the lock explanations the serializers print.
    pub zone: crate::routes::calendar::tz::CalTz,
}

impl<'a> DiscPerm<'a> {
    pub async fn load(
        call: &'a Call,
        scope: &GroupScope,
        cw: &CourseworkScope,
        files: &FilesScope,
    ) -> Result<DiscPerm<'a>, Fallback> {
        let app = &call.ctx.app;
        let pool = app.db.default_pool();
        let site_admin = crate::site_admin::id(&call.ctx).await?;
        let mut scope = scope.clone();
        scope
            .accounts
            .extend([AccountId(site_admin), AccountId(call.ctx.domain_root_account.id)]);
        let mut facts = if !files.attachments.is_empty() || !files.folders.is_empty() {
            let mut fscope = files.clone();
            fscope.users.extend(scope.users.iter().copied());
            fscope.accounts.extend(scope.accounts.iter().copied());
            fscope.courses.extend(scope.courses.iter().copied());
            fscope.groups.extend(scope.groups.iter().copied());
            files_facts::load_files(pool, &fscope).await?
        } else {
            load_groups(pool, &scope).await?
        };
        coursework_facts::load(pool, &mut facts, cw).await?;
        if !cw.discussion_topics.is_empty() && !scope.courses.is_empty() {
            let items: Vec<(&str, i64)> = cw
                .discussion_topics
                .iter()
                .map(|&id| ("DiscussionTopic", id))
                .collect();
            facts.wiki.module_locks = canvas_policy::module_lock::load_module_locks(
                pool,
                &items,
                &scope.users,
            )
            .await?;
        }
        Ok(DiscPerm {
            zone: crate::time_parse::request_zone(&call.ctx).await?,
            facts,
            flags: PolicyFlags::new(&app.flags),
            env: Env {
                pool,
                registry: &app.flags,
                site_admin_id: Some(site_admin),
                domain_root_account_id: Some(call.ctx.domain_root_account.id),
                local: app.test_mode,
            },
            now: call.ctx.clock.now_naive(),
        })
    }

    pub async fn ask<T>(&mut self, mut ask: impl FnMut(&Policy) -> T) -> Result<T, Fallback> {
        let (facts, now, zone) = (&self.facts, self.now, &self.zone);
        Ok(self
            .flags
            .settle(&self.env, |features| {
                canvas_serializers::locked_for::in_zone(crate::time_parse::to_local(zone), || {
                    ask(&Policy::new(facts, features, now))
                })
            })
            .await?)
    }
}

pub(crate) fn context_can(p: &Policy, ctx: &ResolvedContext, user: Option<UserId>, right: &str) -> bool {
    match ctx {
        ResolvedContext::Course(c) => p.grants(&p.facts.courses[&CourseId(c.id)], user, right),
        ResolvedContext::Group(g) => p.grants(&p.facts.group_facts.groups[&g.id], user, right),
    }
}

pub(crate) fn context_base_scope(ctx: &ResolvedContext, me: Option<i64>) -> GroupScope {
    let mut scope = GroupScope {
        users: me.map(UserId).into_iter().collect(),
        ..GroupScope::default()
    };
    match ctx {
        ResolvedContext::Course(c) => {
            scope.courses.push(CourseId(c.id));
            scope.accounts.extend([AccountId(c.account_id), AccountId(c.root_account_id)]);
        }
        ResolvedContext::Group(g) => {
            scope.groups.push(g.id);
            scope.accounts.extend([AccountId(g.account_id), AccountId(g.root_account_id)]);
            if g.context_type == "Course" {
                scope.courses.push(CourseId(g.context_id));
            } else if g.context_type == "Account" {
                scope.accounts.push(AccountId(g.context_id));
            }
        }
    }
    scope
}

pub(crate) fn view<'v>(call: &'v Call, p: &'v Policy<'v>, rows: &'v Rows) -> View<'v> {
    View {
        p,
        rows,
        viewer: call.ctx.login.as_ref().map(|l| l.user.id),
        domain_root: call.ctx.domain_root_account.id,
        origin: &call.origin,
    }
}

pub(crate) use crate::security_yml::jwt_encryption_key;

pub(crate) fn encryption_key(call: &Call) -> Result<&str, Fallback> {
    Ok(call.ctx.app.encryption_keys.current())
}

pub(crate) fn no_content() -> Response {
    let mut res = Response::new(axum::body::Body::empty());
    *res.status_mut() = StatusCode::NO_CONTENT;
    res
}

pub(crate) fn include_list(params: &Params) -> Vec<String> {
    let list = params.list("include");
    if !list.is_empty() {
        return list.into_iter().map(str::to_string).collect();
    }
    params
        .get("include")
        .map(|s| vec![s.to_string()])
        .unwrap_or_default()
}

/// One date of `AnnouncementsApiController#get_dates`: `Api::DATE_REGEX` gives
/// `Time.zone.parse(raw).beginning_of_day` (`end_of_day` for an end date),
/// `Api::ISO8601_REGEX` gives `Time.zone.parse(raw)`, anything else `None`.
pub(crate) fn parse_date_or_iso(
    zone: &crate::routes::calendar::tz::CalTz,
    raw: &str,
    end_of_day: bool,
    now: NaiveDateTime,
) -> Result<Option<NaiveDateTime>, Fallback> {
    static DATE: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
    static ISO: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
    let date = DATE.get_or_init(|| {
        regex::Regex::new(r"^\d{4}[- /.](0[1-9]|1[012])[- /.](0[1-9]|[12][0-9]|3[01])$").expect("DATE_REGEX")
    });
    let iso = ISO.get_or_init(|| {
        regex::Regex::new(
            r"^[0-9]{4}-(1[0-2]|0[1-9])-(3[0-1]|0[1-9]|[1-2][0-9])T(2[0-3]|[0-1][0-9]):[0-5][0-9]:(60|[0-5][0-9])(\.[0-9]+)?(Z|[+-](2[0-3]|[0-1][0-9]):[0-5][0-9])?$",
        )
        .expect("ISO8601_REGEX")
    });
    if raw.contains('\n') {
        // Ruby's `^`/`$` anchor lines
        return Err(Fallback("announcements date param with a newline"));
    }
    if date.is_match(raw) {
        let Some(t) = crate::time_parse::zone_parse(zone, raw, now)? else { return Ok(None) };
        let day = zone.utc_to_local(t).date();
        return Ok(Some(if end_of_day { zone.end_of_day_utc(day) } else { zone.beginning_of_day_utc(day) }));
    }
    if iso.is_match(raw) {
        return Ok(crate::time_parse::zone_parse(zone, raw, now)?);
    }
    Ok(None)
}

/// For handlers whose output meets `Time.zone` only in the serializers'
/// lock explanations, which `DiscPerm::ask` scopes to the request zone.
pub(crate) async fn check_prereqs(call: &Call, lang: Option<&str>) -> Result<Option<Response>, Fallback> {
    check_no_method_override(call)?;
    english(call, lang).await?;
    require_user(call)
}

/// `check_prereqs` for a handler that parses dates, zone-safe only when
/// `user_zone_ok`.
pub(crate) async fn check_prereqs_with(call: &Call, lang: Option<&str>, user_zone_ok: bool) -> Result<Option<Response>, Fallback> {
    check_no_method_override(call)?;
    english(call, lang).await?;
    check_utc_user_and_root_with(call, user_zone_ok).await?;
    require_user(call)
}

/// Whether every date param is blank or carries its own zone (`Z` or an offset),
/// so `Time.zone.parse` gives the same instant in any user time zone. `lock_at`
/// is excluded: its fancy-midnight check runs in the user's zone.
pub(crate) fn zoned_dates_absolute(call: &Call, keys: &[&str]) -> bool {
    !call.params.get("lock_at").is_some_and(|v| !v.trim().is_empty())
        && keys.iter().all(|k| match call.params.get(k).map(str::trim) {
            None | Some("") => true,
            Some(v) => {
                let tail = v.rsplit('T').next().unwrap_or("");
                v.contains('T') && (tail.ends_with('Z') || tail.contains('+') || tail.rfind('-').is_some_and(|i| i > 0))
            }
        })
}

pub(crate) fn forbidden_require_initial_post(_call: &Call) -> Response {
    // Rails `render json: "require_initial_post", status: :forbidden` emits raw string bytes
    // with application/json content-type (ActionController does not re-quote String values).
    let mut res = Response::new(axum::body::Body::from("require_initial_post"));
    *res.status_mut() = StatusCode::FORBIDDEN;
    res.headers_mut().insert(
        axum::http::header::CONTENT_TYPE,
        axum::http::HeaderValue::from_static("application/json; charset=utf-8"),
    );
    res
}

pub(crate) fn not_found_anonymous(call: &Call) -> Response {
    call.error(ApiError::NotFound)
}

pub(crate) fn page_offset(page: &Page) -> i64 {
    (page.current - 1)
        .saturating_mul(i128::from(page.per_page))
        .clamp(0, i128::from(i64::MAX)) as i64
}

pub(crate) fn page_with_default_per_page(
    params: &Params,
    total: usize,
    default_per_page: i64,
) -> Option<Page> {
    let mut page = Page::from_params(params, total)?;
    if params.get("per_page").is_none() {
        page.per_page = default_per_page.clamp(1, MAX_PER_PAGE);
    }
    Some(page)
}

// ---- Wave 16 Batch 2 web discussion entry/topic handlers ----
async fn course_web_entry_show(State(app): State<AppState>, Path((cid, id)): Path<(String, String)>, req: Request) -> Response {
    let wants_json = crate::routes::inbox::wants_json(&req);
    let xhr = crate::routes::inbox::is_xhr(&req);
    let (parts, body) = req.into_parts();
    let again = parts.clone();
    let res = api::serve(app.clone(), Request::from_parts(parts, body), move |call| w16_b2::web_entry_show(call, ContextParam::Course(cid), id, wants_json, xhr)).await;
    crate::routes::files::render_unauthorized_marker(app, again, res).await
}
async fn group_web_entry_show(State(app): State<AppState>, Path((gid, id)): Path<(String, String)>, req: Request) -> Response {
    let wants_json = crate::routes::inbox::wants_json(&req);
    let xhr = crate::routes::inbox::is_xhr(&req);
    let (parts, body) = req.into_parts();
    let again = parts.clone();
    let res = api::serve(app.clone(), Request::from_parts(parts, body), move |call| w16_b2::web_entry_show(call, ContextParam::Group(gid), id, wants_json, xhr)).await;
    crate::routes::files::render_unauthorized_marker(app, again, res).await
}
async fn course_web_entry_destroy(State(app): State<AppState>, Path((cid, id)): Path<(String, String)>, req: Request) -> Response {
    let wants_json = crate::routes::inbox::wants_json(&req);
    let xhr = crate::routes::inbox::is_xhr(&req);
    api::serve_json(app, req, move |call| w16_b2::web_entry_destroy(call, ContextParam::Course(cid), id, wants_json, xhr)).await
}
async fn group_web_entry_destroy(State(app): State<AppState>, Path((gid, id)): Path<(String, String)>, req: Request) -> Response {
    let wants_json = crate::routes::inbox::wants_json(&req);
    let xhr = crate::routes::inbox::is_xhr(&req);
    api::serve_json(app, req, move |call| w16_b2::web_entry_destroy(call, ContextParam::Group(gid), id, wants_json, xhr)).await
}
async fn course_web_entry_create(State(app): State<AppState>, Path(cid): Path<String>, req: Request) -> Response {
    let wants_json = crate::routes::inbox::wants_json(&req);
    let (parts, body) = req.into_parts();
    let again = parts.clone();
    let hdrs = parts.headers.clone();
    let res = api::serve_json(app.clone(), Request::from_parts(parts, body), move |call| w16_b2::web_entry_create(call, ContextParam::Course(cid), wants_json, hdrs)).await;
    crate::routes::files::render_unauthorized_marker(app, again, res).await
}

async fn group_web_entry_create(State(app): State<AppState>, Path(gid): Path<String>, req: Request) -> Response {
    let wants_json = crate::routes::inbox::wants_json(&req);
    let (parts, body) = req.into_parts();
    let again = parts.clone();
    let hdrs = parts.headers.clone();
    let res = api::serve_json(app.clone(), Request::from_parts(parts, body), move |call| w16_b2::web_entry_create(call, ContextParam::Group(gid), wants_json, hdrs)).await;
    crate::routes::files::render_unauthorized_marker(app, again, res).await
}

async fn course_web_entry_update(State(app): State<AppState>, Path((cid, id)): Path<(String, String)>, req: Request) -> Response {
    let wants_json = crate::routes::inbox::wants_json(&req);
    let xhr = crate::routes::inbox::is_xhr(&req);
    let headers = req.headers().clone();
    let (parts, body) = req.into_parts();
    let again = parts.clone();
    let res = api::serve_json(app.clone(), Request::from_parts(parts, body), move |call| w16_b2::web_entry_update(call, ContextParam::Course(cid), id, headers, wants_json, xhr)).await;
    crate::routes::files::render_unauthorized_marker(app, again, res).await
}
async fn group_web_entry_update(State(app): State<AppState>, Path((gid, id)): Path<(String, String)>, req: Request) -> Response {
    let wants_json = crate::routes::inbox::wants_json(&req);
    let xhr = crate::routes::inbox::is_xhr(&req);
    let headers = req.headers().clone();
    let (parts, body) = req.into_parts();
    let again = parts.clone();
    let res = api::serve_json(app.clone(), Request::from_parts(parts, body), move |call| w16_b2::web_entry_update(call, ContextParam::Group(gid), id, headers, wants_json, xhr)).await;
    crate::routes::files::render_unauthorized_marker(app, again, res).await
}
async fn course_web_topic_destroy(State(app): State<AppState>, Path((cid, id)): Path<(String, String)>, req: Request) -> Response {
    let wants_json = crate::routes::inbox::wants_json(&req);
    let xhr = crate::routes::inbox::is_xhr(&req);
    let headers = req.headers().clone();
    api::serve_json(app, req, move |call| w16_b2::web_topic_destroy(call, ContextParam::Course(cid), id, headers, wants_json, xhr)).await
}
async fn group_web_topic_destroy(State(app): State<AppState>, Path((gid, id)): Path<(String, String)>, req: Request) -> Response {
    let wants_json = crate::routes::inbox::wants_json(&req);
    let xhr = crate::routes::inbox::is_xhr(&req);
    let headers = req.headers().clone();
    api::serve_json(app, req, move |call| w16_b2::web_topic_destroy(call, ContextParam::Group(gid), id, headers, wants_json, xhr)).await
}
