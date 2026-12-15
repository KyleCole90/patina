//! Route group `files`: `files`, `folders`, and `usage_rights` endpoints,
//! built on `canvas_policy` (`Folder` / `Attachment`), `canvas_serializers::attachment`,
//! and `crate::file_store` (shared piece 8).

use axum::Router;
use axum::body::Body;
use axum::extract::{Path, Request, State};
use axum::http::{HeaderValue, StatusCode, header};
use axum::response::Response;
use axum::routing::{get, post, put};
use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use canvas_db::files_store::{self as fdb, AttachmentRow, FolderRow};
use canvas_flags::Env;
use canvas_policy::Policy;
use canvas_policy::facts::{Facts, Settings};
use canvas_policy::files_facts::{FileContext, FilesScope, load_files};
use canvas_policy::ids::{AccountId, CourseId, UserId};
use canvas_serializers::attachment::{
    AttachmentNeed, AttachmentOpts, AttachmentRows, AttachmentUrlOpts, CONTENT_LICENSES,
    attachment_json, folder_json, usage_rights_json,
};
use chrono::NaiveDateTime;
use serde_json::{Map, Value, json};

use super::ported;

mod canvadoc_session;
pub(crate) use canvadoc_session::render_annotation;
mod file_session;
mod inline_view;
pub(crate) mod thumbnail;
mod verifier;
mod quiz_access;
mod media_objects;
pub(crate) mod kaltura;
pub(crate) use media_objects::{kaltura_config, media_object_grants_captions};
mod media_player;
mod media_tracks;
mod rce_linked;
mod smart_search;
mod safe_domain;
mod purge;
pub(crate) use purge::purge_generated_attachment;
pub(crate) use safe_domain::{hs512, instfs_thumbnail_url, instfs_url, InstFsRequest};
mod services_api;
mod show_html;
pub(crate) use show_html::ensure_media_object;
mod show_json;
mod user_files_html;
mod w16_routes;
mod w16_b2;
mod w16_b2_folders;
mod w16_b2_more;
mod fuc_tail;
mod account_files;
mod ctx_files;
use crate::api::{self, ApiError, Call, Fallback, Page, Param, Params};
use crate::file_store::{self, LocalStore, PreflightOpts};
use crate::page::error_pages::ErrorAt;
use crate::policy_flags::PolicyFlags;
use crate::{AppState, Source};

pub fn routes() -> Router<AppState> {
    Router::new()
        .merge(ctx_files::routes())
        // rce_next_spec's `<img src='some/image'/>`, resolved at the root or
        // against a page path: no route, so Rails' routing 404
        .route("/some/image", ported(get(super::chrome::routing_not_found_route)))
        // and its `<img src="image.jpg">` in the a11y checker badge example
        .route("/image.jpg", ported(get(image_jpg_not_found)))
        .route(
            "/courses/{course_id}/pages/{id}/some/image",
            ported(get(super::chrome::routing_not_found_route)),
        )
        .route("/media_attachments_iframe/{attachment_id}", ported(get(media_player::iframe)))
        .route("/assignments/{assignment_id}/files/{id}/inline_view", ported(post(|s, p, req| inline_view::show(s, p, req, None))))
        .route("/media_attachments/{attachment_id}/info", ported(get(media_player::info)))
        // ---- Media Objects ----
        .route(
            "/api/v1/media_objects",
            ported(get(media_objects::user_index).post(media_objects::create_media_object)),
        )
        .route(
            "/api/v1/media_objects.json",
            ported(get(media_objects::user_index).post(media_objects::create_media_object)),
        )
        .route(
            "/api/v1/media_attachments",
            ported(get(media_objects::user_index).post(media_objects::create_media_object)),
        )
        .route(
            "/api/v1/media_attachments.json",
            ported(get(media_objects::user_index).post(media_objects::create_media_object)),
        )
        .route(
            "/api/v1/courses/{course_id}/media_objects",
            ported(get(media_objects::course_index)),
        )
        .route(
            "/api/v1/courses/{course_id}/media_objects.json",
            ported(get(media_objects::course_index)),
        )
        .route(
            "/api/v1/courses/{course_id}/media_attachments",
            ported(get(media_objects::course_index)),
        )
        .route(
            "/api/v1/courses/{course_id}/media_attachments.json",
            ported(get(media_objects::course_index)),
        )
        .route(
            "/api/v1/groups/{group_id}/media_objects",
            ported(get(media_objects::group_index)),
        )
        .route(
            "/api/v1/groups/{group_id}/media_objects.json",
            ported(get(media_objects::group_index)),
        )
        .route(
            "/api/v1/groups/{group_id}/media_attachments",
            ported(get(media_objects::group_index)),
        )
        .route(
            "/api/v1/groups/{group_id}/media_attachments.json",
            ported(get(media_objects::group_index)),
        )
        .route("/media_objects", ported(post(media_objects::create_media_object)))
        .route("/media_attachments", ported(post(media_objects::create_media_object)))
        .route(
            "/api/v1/media_objects/{media_object_id}",
            ported(put(media_objects::update_by_media_object)),
        )
        .route(
            "/api/v1/media_attachments/{attachment_id}",
            ported(put(media_objects::update_by_attachment)),
        )
        .route("/media_objects/{media_object_id}/info", ported(get(media_objects::media_object_info)))
        .route(
            "/media_objects_iframe/{media_object_id}",
            ported(get(media_objects::media_object_iframe)),
        )
        .route("/media_objects_iframe", ported(get(media_objects::media_object_iframe_bare)))
        .route("/media_objects/{id}", ported(get(media_objects::media_object_inline)))
        .route(
            "/media_objects/{media_object_id}/redirect",
            ported(get(media_objects::redirect_by_media_object)),
        )
        .route(
            "/media_attachments/{attachment_id}/redirect",
            ported(get(media_objects::redirect_by_attachment)),
        )
        .route(
            "/media_objects/{media_object_id}/thumbnail",
            ported(get(media_objects::thumbnail_by_media_object)),
        )
        .route(
            "/media_attachments/{attachment_id}/thumbnail",
            ported(get(media_objects::thumbnail_by_attachment)),
        )
        .route(
            "/media_attachments/{attachment_id}/immersive_view",
            ported(get(media_objects::immersive_view)),
        )
        // ---- Media Tracks ----
        .route(
            "/api/v1/media_objects/{media_object_id}/media_tracks",
            ported(get(media_tracks::index_by_media_object).put(media_tracks::update_by_media_object)),
        )
        .route(
            "/api/v1/media_attachments/{attachment_id}/media_tracks",
            ported(get(media_tracks::index_by_attachment).put(media_tracks::update_by_attachment)),
        )
        .route(
            "/media_objects/{media_object_id}/media_tracks",
            ported(post(media_tracks::create_by_media_object)),
        )
        .route(
            "/media_attachments/{attachment_id}/media_tracks",
            ported(post(media_tracks::create_by_attachment)),
        )
        .route(
            "/media_objects/{media_object_id}/media_tracks/{id}",
            ported(get(media_tracks::show_by_media_object).delete(media_tracks::destroy_by_media_object)),
        )
        .route(
            "/media_attachments/{attachment_id}/media_tracks/{id}",
            ported(get(media_tracks::show_by_attachment).delete(media_tracks::destroy_by_attachment)),
        )
        .route(
            "/api/v1/media_objects/{media_object_id}/asr",
            ported(post(media_tracks::create_asr_by_media_object)),
        )
        .route(
            "/api/v1/media_attachments/{attachment_id}/asr",
            ported(post(media_tracks::create_asr_by_attachment)),
        )
        .route(
            "/api/v1/canvadoc_session",
            ported(get(canvadoc_session::show).post(canvadoc_session::create)),
        )
        // ---- Folders ----
        .route(
            "/api/v1/courses/{course_id}/folders/by_path",
            ported(get(course_resolve_path_root)),
        )
        .route(
            "/api/v1/courses/{course_id}/folders/by_path/",
            ported(get(course_resolve_path_root)),
        )
        .route(
            "/api/v1/courses/{course_id}/folders/by_path/{*full_path}",
            ported(get(course_resolve_path)),
        )
        .route(
            "/api/v1/groups/{group_id}/folders/by_path",
            ported(get(group_resolve_path_root)),
        )
        .route(
            "/api/v1/groups/{group_id}/folders/by_path/",
            ported(get(group_resolve_path_root)),
        )
        .route(
            "/api/v1/groups/{group_id}/folders/by_path/{*full_path}",
            ported(get(group_resolve_path)),
        )
        .route(
            "/api/v1/users/{user_id}/folders/by_path",
            ported(get(user_resolve_path_root)),
        )
        .route(
            "/api/v1/users/{user_id}/folders/by_path/",
            ported(get(user_resolve_path_root)),
        )
        .route(
            "/api/v1/users/{user_id}/folders/by_path/{*full_path}",
            ported(get(user_resolve_path)),
        )
        .route(
            "/api/v1/courses/{course_id}/folders/media",
            ported(get(course_media_folder)),
        )
        .route(
            "/api/v1/groups/{group_id}/folders/media",
            ported(get(group_media_folder)),
        )
        .route(
            "/api/v1/courses/{course_id}/folders/icon_maker",
            ported(get(course_icon_maker_folder)),
        )
        .route(
            "/api/v1/courses/{course_id}/folders/{id}/duplicates",
            ported(get(course_folder_duplicates)),
        )
        .route(
            "/api/v1/groups/{group_id}/folders/{id}/duplicates",
            ported(get(group_folder_duplicates)),
        )
        .route(
            "/api/v1/users/{user_id}/folders/{id}/duplicates",
            ported(get(user_folder_duplicates)),
        )
        .route(
            "/api/v1/courses/{course_id}/folders/{id}",
            ported(get(course_folder_show)),
        )
        .route(
            "/api/v1/groups/{group_id}/folders/{id}",
            ported(get(group_folder_show)),
        )
        .route(
            "/api/v1/users/{user_id}/folders/{id}",
            ported(get(user_folder_show)),
        )
        .route(
            "/api/v1/accounts/{account_id}/folders/{id}",
            ported(get(account_folder_show)),
        )
        .route(
            "/api/v1/courses/{course_id}/folders",
            ported(get(course_list_all_folders).post(course_folder_create)),
        )
        .route(
            "/api/v1/groups/{group_id}/folders",
            ported(get(group_list_all_folders).post(group_folder_create)),
        )
        .route(
            "/api/v1/users/{user_id}/folders",
            ported(get(user_list_all_folders).post(user_folder_create)),
        )
        .route(
            "/api/v1/accounts/{account_id}/folders",
            ported(post(account_folder_create)),
        )
        .route(
            "/api/v1/folders/{id}",
            ported(
                get(folder_show)
                    .put(folder_update)
                    .delete(folder_api_destroy)
                    .post(folder_method_override),
            ),
        )
        .route(
            "/api/v1/folders/{id}/folders",
            ported(get(folder_api_index).post(subfolder_create)),
        )
        .route(
            "/api/v1/folders/{id}/all",
            ported(get(folder_list_folders_and_files)),
        )
        .route(
            "/api/v1/courses/{course_id}/folders_and_files",
            ported(get(course_list_all_folders_and_files)),
        )
        .route(
            "/api/v1/groups/{group_id}/folders_and_files",
            ported(get(group_list_all_folders_and_files)),
        )
        .route(
            "/api/v1/users/{user_id}/folders_and_files",
            ported(get(user_list_all_folders_and_files)),
        )
        .route(
            "/api/v1/folders/{folder_id}/files",
            ported(get(folder_files_index).post(folder_create_file)),
        )
        .route(
            "/api/v1/folders/{dest_folder_id}/copy_file",
            ported(post(folder_copy_file)),
        )
        .route(
            "/api/v1/folders/{dest_folder_id}/copy_folder",
            ported(post(folder_copy_folder)),
        )
        // ---- Files API ----
        .route(
            "/api/v1/courses/{course_id}/files/quota",
            ported(get(course_files_quota)),
        )
        .route(
            "/api/v1/groups/{group_id}/files/quota",
            ported(get(group_files_quota)),
        )
        .route(
            "/api/v1/users/{user_id}/files/quota",
            ported(get(user_files_quota)),
        )
        .route(
            "/api/v1/courses/{course_id}/files/file_ref/{migration_id}",
            ported(get(course_file_ref)),
        )
        .route(
            "/api/v1/courses/{course_id}/files/{id}",
            ported(get(course_file_show)),
        )
        .route(
            "/api/v1/groups/{group_id}/files/{id}",
            ported(get(group_file_show)),
        )
        .route(
            "/api/v1/users/{user_id}/files/{id}",
            ported(get(user_file_show)),
        )
        .route(
            "/api/v1/courses/{course_id}/files",
            ported(get(course_files_index).post(course_create_file)),
        )
        .route(
            "/api/v1/groups/{group_id}/files",
            ported(get(group_files_index).post(group_create_file)),
        )
        .route(
            "/api/v1/users/{user_id}/files",
            ported(get(user_files_index).post(user_create_file)),
        )
        .route(
            "/api/v1/files/capture",
            ported(post(files_api_capture)),
        )
        .route(
            "/api/v1/files/update_word_count",
            ported(post(w16_routes::update_word_count)),
        )
        .route(
            "/api/v1/files/{id}/create_success",
            ported(
                get(files_create_success)
                    .post(files_create_success)
                    .options(w16_routes::api_create_success_cors),
            ),
        )
        .route(
            "/api/v1/files/{id}/public_url",
            ported(get(files_public_url)),
        )
        .route(
            "/api/v1/files/{id}/public_url.json",
            ported(get(files_public_url)),
        )
        .route(
            "/api/v1/files/{id}/reset_verifier",
            ported(post(files_reset_verifier)),
        )
        .route(
            "/api/v1/files/{id}/icon_metadata",
            ported(get(files_icon_metadata)),
        )
        .route(
            "/api/v1/files/{id}",
            ported(
                get(files_api_show)
                    .put(files_api_update)
                    .delete(files_destroy)
                    .post(files_api_method_override),
            ),
        )
        // ---- Course Files HTML (files#index / files#react_files) ----
        .route("/courses/{course_id}/files", ported(get(course_files_html)))
        .route(
            "/courses/{course_id}/files/folder",
            ported(get(course_files_html)),
        )
        .route(
            "/courses/{course_id}/files/folder/{*full_path}",
            ported(get(course_files_html_path)),
        )
        .route(
            "/courses/{course_id}/files/search",
            ported(get(course_files_html)),
        )
        // ---- Group Files HTML (files#index / files#react_files) ----
        .route("/groups/{group_id}/files", ported(get(group_files_html)))
        .route(
            "/groups/{group_id}/files/folder",
            ported(get(group_files_html)),
        )
        .route(
            "/groups/{group_id}/files/folder/{*full_path}",
            ported(get(group_files_html_path)),
        )
        .route(
            "/groups/{group_id}/files/search",
            ported(get(group_files_html)),
        )
        // ---- Local Upload & Downloads ----
        // ---- Services API (RCE config, Kaltura session refusal) ----
        .route("/api/v1/services/rce_config", ported(get(services_api::rce_config)))
        .route(
            "/api/v1/services/kaltura_session",
            ported(post(services_api::start_kaltura_session)),
        )
        .route("/dashboard/comment_session", ported(post(services_api::comment_session)))
        .route("/files_api", ported(post(files_api_upload)))
        .route("/files/pending", ported(post(files_create_pending)))
        .route("/files", ported(get(user_files_html::user_files_html)))
        .route("/files/", ported(get(user_files_html::user_files_html)))
        .route("/file_session/clear", ported(get(file_session::clear_file_session)))
        .route("/files/folder", ported(get(user_files_html::user_files_html)))
        .route("/files/folder/{*full_path}", ported(get(user_files_html::user_files_html)))
        .route("/files/search", ported(get(user_files_html::user_files_html)))
        .route("/courses/{course_id}/search", ported(get(smart_search::show)))
        .route(
            "/courses/{course_id}/files/{file_id}",
            ported(get(show_html::course_file_show_html).put(web_course_file_update).patch(web_course_file_update).delete(web_course_file_destroy)),
        )
        .route(
            "/api/v1/rce_linked_file_instfs_ids",
            ported(post(rce_linked::rce_linked_file_instfs_ids)),
        )
        .route("/files/{file_id}/download", ported(get(file_download)))
        .route("/files/{id}/public_url", ported(get(web_files_public_url)))
        .route("/courses/{course_id}/files/reorder", ported(post(course_files_reorder)))
        .route("/groups/{group_id}/files/reorder", ported(post(group_files_reorder)))
        .route("/users/{user_id}/files/reorder", ported(post(user_files_reorder)))
        .route("/accounts/{account_id}/files", ported(get(account_files::account_files_html)))
        .route("/accounts/{account_id}/files/reorder", ported(post(account_files_reorder)))
        .route("/files/{file_id}", ported(get(bare_file_show).put(web_bare_file_update).patch(web_bare_file_update).delete(web_bare_file_destroy)))
        .route("/groups/{group_id}/files/{file_id}", ported(get(show_html::group_file_show).put(web_group_file_update).patch(web_group_file_update).delete(web_group_file_destroy)))
        .route("/accounts/{account_id}/files/{file_id}", ported(put(web_account_file_update).patch(web_account_file_update).delete(web_account_file_destroy)))
        .route("/images/thumbnails/{id}", ported(get(w16_b2::image_thumbnail)))
        .route("/images/thumbnails/{id}/{uuid}", ported(get(w16_b2::image_thumbnail_uuid)))
        .route("/images/thumbnails/show/{id}", ported(get(w16_b2::show_thumbnail)))
        .route("/images/thumbnails/show/{id}/{uuid}", ported(get(w16_b2::show_thumbnail_uuid)))
        .route("/courses/{course_id}/files/{file_id}/inline_view", ported(post(|s, p, req| inline_view::show(s, p, req, Some("Course")))))
        .route("/groups/{group_id}/files/{file_id}/inline_view", ported(post(|s, p, req| inline_view::show(s, p, req, Some("Group")))))
        .route("/users/{user_id}/files/{file_id}/inline_view", ported(post(|s, p, req| inline_view::show(s, p, req, Some("User")))))
        .route("/accounts/{account_id}/files/{file_id}/inline_view", ported(post(|s, p, req| inline_view::show(s, p, req, Some("Account")))))
        .route("/courses/{course_id}/files/{file_id}/preview", ported(get(course_file_download)))
        .route("/groups/{group_id}/files/{file_id}/preview", ported(get(group_file_download)))
        .route("/users/{user_id}/files/{file_id}/preview", ported(get(user_file_download)))
        .route("/accounts/{account_id}/files/{file_id}/preview", ported(get(account_file_download)))
        .route("/courses/{course_id}/images", ported(get(web_course_images)))
        .route("/groups/{group_id}/images", ported(get(web_group_images)))
        .route("/users/{user_id}/images", ported(get(web_user_images)))
        .route("/accounts/{account_id}/images", ported(get(web_account_images)))
        .route("/courses/{course_id}/folders", ported(get(web_course_folders_index).post(web_course_folders_create)))
        .route("/groups/{group_id}/folders", ported(get(web_group_folders_index).post(web_group_folders_create)))
        .route("/users/{user_id}/folders", ported(get(web_user_folders_index).post(web_user_folders_create)))
        .route("/accounts/{account_id}/folders", ported(get(web_account_folders_index).post(web_account_folders_create)))
        .route("/courses/{course_id}/folders/{id}", ported(get(web_course_folder_show).put(web_course_folder_update).patch(web_course_folder_update).delete(web_course_folder_destroy)))
        .route("/groups/{group_id}/folders/{id}", ported(get(web_group_folder_show).put(web_group_folder_update).patch(web_group_folder_update).delete(web_group_folder_destroy)))
        .route("/users/{user_id}/folders/{id}", ported(get(web_user_folder_show).put(web_user_folder_update).patch(web_user_folder_update).delete(web_user_folder_destroy)))
        .route("/accounts/{account_id}/folders/{id}", ported(get(web_account_folder_show).put(web_account_folder_update).patch(web_account_folder_update).delete(web_account_folder_destroy)))
        .route(
            "/courses/{course_id}/files/quota",
            ported(get(web_course_files_quota)),
        )
        .route(
            "/groups/{group_id}/files/quota",
            ported(get(web_group_files_quota)),
        )
        .route(
            "/users/{user_id}/files/quota",
            ported(get(web_user_files_quota)),
        )
        .route(
            "/accounts/{account_id}/files/quota",
            ported(get(web_account_files_quota)),
        )
        .route("/users/{user_id}/files", ported(get(user_files_html::user_files_by_id)))
        .route(
            "/users/{user_id}/files/folder",
            ported(get(user_files_html::user_files_by_id)),
        )
        .route(
            "/users/{user_id}/files/folder/{*full_path}",
            ported(get(user_files_html::user_files_by_id_path)),
        )
        .route(
            "/users/{user_id}/files/search",
            ported(get(user_files_html::user_files_by_id)),
        )
        .route(
            "/courses/{course_id}/files/{file_id}/download",
            ported(get(course_file_download)),
        )
        .route(
            "/groups/{group_id}/files/{file_id}/download",
            ported(get(group_file_download)),
        )
        .route(
            "/accounts/{account_id}/files/{file_id}/download",
            ported(get(account_file_download)),
        )
        .route(
            "/users/{user_id}/files/{file_id}",
            ported(get(show_html::user_file_show_html).put(web_user_file_update).patch(web_user_file_update).delete(web_user_file_destroy)),
        )
        .route(
            "/users/{user_id}/files/{file_id}/download",
            ported(get(user_file_download)),
        )
        .route(
            "/courses/{course_id}/files/{file_id}/{*file_path}",
            ported(get(course_file_show_relative)),
        )
        .route(
            "/courses/{course_id}/file_contents/{*file_path}",
            ported(get(course_file_contents)),
        )
        .route(
            "/groups/{group_id}/files/{file_id}/{*file_path}",
            ported(get(group_file_show_relative)),
        )
        .route(
            "/groups/{group_id}/file_contents/{*file_path}",
            ported(get(group_file_contents)),
        )
        .route(
            "/accounts/{account_id}/files/{file_id}/{*file_path}",
            ported(get(account_file_show_relative)),
        )
        .route(
            "/accounts/{account_id}/file_contents/{*file_path}",
            ported(get(account_file_contents)),
        )
        .route(
            "/courses/{course_id}/files/{file_id}/file_preview",
            ported(get(course_file_preview)),
        )
        .route(
            "/users/{user_id}/files/{file_id}/{*file_path}",
            ported(get(user_file_show_relative)),
        )
        .route(
            "/users/{user_id}/files/{file_id}/file_preview",
            ported(get(user_file_preview)),
        )
        // ---- Usage Rights ----
        .route(
            "/api/v1/courses/{course_id}/content_licenses",
            ported(get(course_licenses)),
        )
        .route(
            "/api/v1/groups/{group_id}/content_licenses",
            ported(get(group_licenses)),
        )
        .route(
            "/api/v1/users/{user_id}/content_licenses",
            ported(get(user_licenses)),
        )
        .route(
            "/api/v1/courses/{course_id}/usage_rights",
            ported(put(course_set_usage_rights).delete(course_remove_usage_rights)),
        )
        .route(
            "/api/v1/groups/{group_id}/usage_rights",
            ported(put(group_set_usage_rights).delete(group_remove_usage_rights)),
        )
        .route(
            "/api/v1/users/{user_id}/usage_rights",
            ported(put(user_set_usage_rights).delete(user_remove_usage_rights)),
        )
}

async fn files_api_upload(State(app): State<AppState>, req: Request) -> Response {
    file_store::receive_upload(app, req).await
}

// ===========================================================================
// Shared helpers: Context resolution, Policy runner, Serializers
// ===========================================================================

type Outcome = Result<Response, Fallback>;

#[derive(Clone, Debug)]
struct ResolvedContext {
    context_type: &'static str,
    context_id: i64,
    root_account_id: i64,
    usage_rights_required: bool,
}

impl ResolvedContext {
    fn file_context(&self) -> FileContext {
        FileContext::parse(Some(self.context_type), Some(self.context_id))
    }

    fn url_segment(&self) -> &'static str {
        match self.context_type {
            "Course" => "courses",
            "Group" => "groups",
            "User" => "users",
            "Account" => "accounts",
            _ => "courses",
        }
    }
}

struct FilePerm<'a> {
    call: &'a Call,
    facts: Facts,
    flags: PolicyFlags<'a>,
    env: Env<'a>,
    now: NaiveDateTime,
}

impl<'a> FilePerm<'a> {
    async fn load(call: &'a Call, mut scope: FilesScope) -> Result<FilePerm<'a>, Fallback> {
        let app = &call.ctx.app;
        let pool = app.db.default_pool();
        let site_admin = crate::site_admin::id(&call.ctx).await?;
        if let Some(l) = &call.ctx.login {
            scope.users.push(UserId(l.user.id));
        }
        scope
            .accounts
            .extend([AccountId(site_admin), AccountId(call.ctx.domain_root_account.id)]);
        let facts = load_files(pool, &scope).await?;
        Ok(FilePerm {
            call,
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

    async fn ask<T>(&mut self, mut f: impl FnMut(&Policy) -> T) -> Result<T, Fallback> {
        let (facts, now) = (&self.facts, self.now);
        self.flags
            .settle(&self.env, |features| f(&Policy::new(facts, features, now)))
            .await
            .map_err(crate::api::raised::db_err)
    }


}

fn require_user(call: &Call) -> Result<Option<Response>, Fallback> {
    match &call.ctx.login {
        None => Ok(Some(call.error(ApiError::Unauthenticated))),
        Some(l) if l.pseudonym.is_none() => Err(Fallback::LOGIN_REQUIRED),
        Some(_) => Ok(None),
    }
}

fn unauthorized(call: &Call) -> Response {
    let mut res = call.error(if call.ctx.login.is_some() {
        ApiError::Unauthorized
    } else {
        ApiError::Unauthenticated
    });
    // `render_unauthorized_action` calls `set_no_cache_headers` for both 401 and 403.
    let h = res.headers_mut();
    h.insert(header::PRAGMA, HeaderValue::from_static("no-cache"));
    h.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    res
}

/// `render_unauthorized_action` (or `require_user`) for a non-API JSON
/// request: 401 with nobody logged in, 403 otherwise. HTML goes to Rails.
/// `render_unauthorized_action` on a non-API route: JSON's 401, else the
/// login redirect or the 401 page in `at`'s context (Rails' `@context`).
pub(crate) fn web_refuse(call: &Call, wants_json: bool, at: ErrorAt) -> Outcome {
    if !wants_json {
        return Err(Fallback::unauthorized_at(at));
    }
    if call.ctx.login.is_none() {
        let mut res = call.error(ApiError::Unauthenticated);
        let h = res.headers_mut();
        h.remove(header::WWW_AUTHENTICATE);
        h.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-cache"));
        return Ok(res);
    }
    crate::routes::modules::web_unauthorized(call, true)
}

/// `web_refuse`, but a logged-out refusal keeps `no-store` and `pragma`,
/// as Rails answers on `folders#index`, `files#inline_view` and
/// `files#public_url` (unlike its `no-cache` on most other routes).
pub(crate) fn web_refuse_no_store(call: &Call, wants_json: bool, at: ErrorAt) -> Outcome {
    let mut res = web_refuse(call, wants_json, at)?;
    if call.ctx.login.is_none() {
        let h = res.headers_mut();
        h.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
        h.insert(header::PRAGMA, HeaderValue::from_static("no-cache"));
    }
    Ok(res)
}

fn viewer_id(call: &Call) -> Option<i64> {
    call.ctx.login.as_ref().map(|l| l.user.id)
}

fn in_app(call: &Call) -> bool {
    call.ctx
        .login
        .as_ref()
        .is_some_and(|l| matches!(l.source, Source::Session))
}

fn parse_numeric_id(raw: &str) -> Result<i64, Fallback> {
    api::find::find_id(raw)?.ok_or(Fallback::NOT_FOUND)
}

fn verify_api_id(raw: &str) -> Result<Result<i64, Response>, Fallback> {
    if !raw.chars().all(|c| c.is_ascii_digit()) || raw.is_empty() {
        return Ok(Err(ApiError::NotFound.render(crate::api::Encoding::default())));
    }
    parse_numeric_id(raw).map(Ok)
}

async fn resolve_context(
    call: &Call,
    kind: &'static str,
    raw_id: &str,
) -> Result<Result<ResolvedContext, Response>, Fallback> {
    let pool = call.ctx.app.db.default_pool();
    match kind {
        "Course" => {
            let id = parse_numeric_id(raw_id)?;
            let Some(c) = fdb::find_course(pool, id).await? else {
                return Ok(Err(call.error(ApiError::NotFound)));
            };
            if c.workflow_state == "deleted" {
                return Ok(Err(call.error(ApiError::NotFound)));
            }
            let ur_req = course_usage_rights_required(pool, &c).await?;
            Ok(Ok(ResolvedContext {
                context_type: "Course",
                context_id: c.id,
                root_account_id: c.root_account_id,
                usage_rights_required: ur_req,
            }))
        }
        "Group" => {
            let id = parse_numeric_id(raw_id)?;
            let Some(g) = fdb::find_group(pool, id).await? else {
                return Ok(Err(call.error(ApiError::NotFound)));
            };
            if g.workflow_state == "deleted" {
                return Ok(Err(call.error(ApiError::NotFound)));
            }
            let ur_req = if g.context_type == "Course" {
                if let Some(c) = fdb::find_course(pool, g.context_id).await? {
                    course_usage_rights_required(pool, &c).await?
                } else {
                    false
                }
            } else {
                false
            };
            Ok(Ok(ResolvedContext {
                context_type: "Group",
                context_id: g.id,
                root_account_id: g.root_account_id,
                usage_rights_required: ur_req,
            }))
        }
        "User" => {
            let id = if raw_id == "self" {
                match viewer_id(call) {
                    Some(uid) => uid,
                    None => return Ok(Err(call.error(ApiError::NotFound))),
                }
            } else {
                parse_numeric_id(raw_id)?
            };
            let Some(u) = fdb::find_user(pool, id).await? else {
                return Ok(Err(call.error(ApiError::NotFound)));
            };
            if u.workflow_state == "deleted" {
                return Ok(Err(call.error(ApiError::NotFound)));
            }
            Ok(Ok(ResolvedContext {
                context_type: "User",
                context_id: u.id,
                root_account_id: 0,
                usage_rights_required: false,
            }))
        }
        "Account" => {
            let id = if raw_id == "self" {
                call.ctx.domain_root_account.id
            } else {
                parse_numeric_id(raw_id)?
            };
            let Some(a) = fdb::find_account(pool, id).await? else {
                return Ok(Err(call.error(ApiError::NotFound)));
            };
            if a.workflow_state == "deleted" {
                return Ok(Err(call.error(ApiError::NotFound)));
            }
            let root = a.root_account_id.unwrap_or(a.id);
            let ur_req = account_usage_rights_required(pool, a.id).await?;
            Ok(Ok(ResolvedContext {
                context_type: "Account",
                context_id: a.id,
                root_account_id: root,
                usage_rights_required: ur_req,
            }))
        }
        _ => Ok(Err(call.error(ApiError::NotFound))),
    }
}

async fn course_usage_rights_required(
    pool: &canvas_db::PgPool,
    c: &fdb::FileCourseRow,
) -> Result<bool, canvas_db::Error> {
    let cs = Settings::parse(c.settings.as_deref());
    if let Some((val, _)) = cs.inheritable("usage_rights_required") {
        // Check if account chain locks it
        let chain = fdb::account_chain(pool, c.account_id).await?;
        for acc in chain.iter().rev() {
            let s = Settings::parse(acc.settings.as_deref());
            if let Some((aval, locked)) = s.inheritable("usage_rights_required") {
                if locked {
                    return Ok(aval);
                }
            }
        }
        return Ok(val);
    }
    account_usage_rights_required(pool, c.account_id).await
}

async fn account_usage_rights_required(
    pool: &canvas_db::PgPool,
    account_id: i64,
) -> Result<bool, canvas_db::Error> {
    let chain = fdb::account_chain(pool, account_id).await?;
    let mut found = false;
    for acc in chain.iter().rev() {
        let s = Settings::parse(acc.settings.as_deref());
        if let Some((val, locked)) = s.inheritable("usage_rights_required") {
            if locked {
                return Ok(val);
            }
            found = val;
        }
    }
    Ok(found)
}

async fn render_single_folder(
    call: &Call,
    folder_id: i64,
    can_view_hidden: Option<bool>,
) -> Outcome {
    let pool = call.ctx.app.db.default_pool();
    let domain_root = call.ctx.domain_root_account.id;
    let viewer = viewer_id(call);
    let now = call.ctx.clock.now_naive();
    let need = AttachmentNeed {
        folders: vec![folder_id],
        can_view_hidden,
        now: Some(now),
        ..AttachmentNeed::default()
    };
    let arows = AttachmentRows::load(pool, &need, domain_root).await?;
    let mut perm = FilePerm::load(call, arows.policy_scope(viewer, domain_root)).await?;
    let obj = perm
        .ask(|p| folder_json(p, &arows, viewer, &call.origin, folder_id, can_view_hidden))
        .await?;
    Ok(call.json(Value::Object(obj)))
}

async fn render_folder_list(
    call: &Call,
    folders: &[FolderRow],
    can_view_hidden: Option<bool>,
) -> Result<Value, Fallback> {
    render_folder_list_locked(call, folders, can_view_hidden, None).await
}

/// `MasterCourses::FolderHelper.locked_folder_ids_for_course` (the test cache
/// is a null store, so it is computed every time).
async fn locked_folder_ids_for_course(pool: &canvas_db::PgPool, course_id: i64) -> Result<std::collections::HashSet<i64>, Fallback> {
    Ok(canvas_db::master_courses::locked_folder_ids_for_course(pool, course_id).await?)
}

async fn render_folder_list_locked(
    call: &Call,
    folders: &[FolderRow],
    can_view_hidden: Option<bool>,
    locked: Option<std::collections::HashSet<i64>>,
) -> Result<Value, Fallback> {
    if folders.is_empty() {
        return Ok(Value::Array(vec![]));
    }
    let pool = call.ctx.app.db.default_pool();
    let domain_root = call.ctx.domain_root_account.id;
    let viewer = viewer_id(call);
    let now = call.ctx.clock.now_naive();
    let ids: Vec<i64> = folders.iter().map(|f| f.id).collect();
    let need = AttachmentNeed {
        folders: ids.clone(),
        can_view_hidden,
        now: Some(now),
        ..AttachmentNeed::default()
    };
    let mut arows = AttachmentRows::load(pool, &need, domain_root).await?;
    arows.locked_folder_ids = locked;
    let mut perm = FilePerm::load(call, arows.policy_scope(viewer, domain_root)).await?;
    let mut out = Vec::with_capacity(ids.len());
    for fid in ids {
        let obj = perm
            .ask(|p| folder_json(p, &arows, viewer, &call.origin, fid, can_view_hidden))
            .await?;
        out.push(Value::Object(obj));
    }
    Ok(Value::Array(out))
}

async fn render_attachment_list(
    call: &Call,
    atts: &[AttachmentRow],
    can_view_hidden: Option<bool>,
    blueprint_course_id: Option<i64>,
    includes: &[String],
    only: &[String],
    omit_verifier_in_app: bool,
) -> Result<Value, Fallback> {
    let ids = atts.iter().map(|a| a.id).collect();
    let opts = AttachmentOpts {
        includes,
        only,
        can_view_hidden_files: can_view_hidden,
        omit_verifier_in_app,
        in_app: in_app(call),
        blueprint_course_id,
        encryption_key: call.ctx.app.encryption_keys.first().map(String::as_str),
        avatar_api_request: Some(call.ctx.api),
        ..AttachmentOpts::default()
    };
    Ok(Value::Array(render_attachment_ids(call, ids, viewer_id(call), &opts).await?))
}

/// Load a batch of attachments, preserving the caller's order and
/// evaluating attachment_json as the supplied viewer (the owner for avatars).
pub(super) async fn render_attachment_ids(
    call: &Call,
    ids: Vec<i64>,
    viewer: Option<i64>,
    opts: &AttachmentOpts<'_>,
) -> Result<Vec<Value>, Fallback> {
    if ids.is_empty() {
        return Ok(vec![]);
    }
    let pool = call.ctx.app.db.default_pool();
    let domain_root = call.ctx.domain_root_account.id;
    let now = call.ctx.clock.now_naive();
    let need = AttachmentNeed {
        attachments: ids.clone(),
        include_users: opts.includes.iter().any(|s| s == "user"),
        include_canvadoc_id: opts.includes.iter().any(|s| s == "canvadoc_document_id"),
        now: Some(now),
        ..AttachmentNeed::default()
    };
    let arows = AttachmentRows::load(pool, &need, domain_root).await?;
    let mut perm = FilePerm::load(call, arows.policy_scope(viewer, domain_root)).await?;
    let mut out = Vec::with_capacity(ids.len());
    for aid in ids {
        attachment_json_raises(&arows, aid, viewer, opts.includes)?;
        let mut retried = false;
        let obj = loop {
            let r = perm
                .ask(|p| {
                    attachment_json(
                        p,
                        &arows,
                        viewer,
                        domain_root,
                        &call.origin,
                        aid,
                        &AttachmentUrlOpts::default(),
                        opts,
                    )
                })
                .await?;
            match r {
                Err(u) if u.0 == MODULE_GATED_ATTACHMENT && !retried => {
                    retried = true;
                    let locks = module_gate_locks(&call.ctx, &perm.facts, aid, viewer).await?;
                    perm.facts.files.gated_tag_locks.extend(locks);
                }
                r => break r.map_err(attachment_json_unported)?,
            }
        };
        out.push(Value::Object(obj));
    }
    Ok(out)
}

#[allow(clippy::too_many_arguments)]
async fn render_single_attachment(
    call: &Call,
    att_id: i64,
    verifier: Option<&str>,
    location: Option<&str>,
    includes: &[String],
    omit_verifier_in_app: bool,
    with_doc_preview: bool,
    blueprint_course_id: Option<i64>,
) -> Outcome {
    let obj = single_attachment_obj(
        call,
        att_id,
        verifier,
        location,
        includes,
        omit_verifier_in_app,
        with_doc_preview,
        blueprint_course_id,
    )
    .await?;
    Ok(call.json(Value::Object(obj)))
}

/// [`render_single_attachment`]'s JSON object.
#[allow(clippy::too_many_arguments)]
async fn single_attachment_obj(
    call: &Call,
    att_id: i64,
    verifier: Option<&str>,
    location: Option<&str>,
    includes: &[String],
    omit_verifier_in_app: bool,
    with_doc_preview: bool,
    blueprint_course_id: Option<i64>,
) -> Result<Map<String, Value>, Fallback> {
    let pool = call.ctx.app.db.default_pool();
    let domain_root = call.ctx.domain_root_account.id;
    let viewer = viewer_id(call);
    let now = call.ctx.clock.now_naive();
    let need = AttachmentNeed {
        attachments: vec![att_id],
        include_users: includes.iter().any(|s| s == "user"),
        include_canvadoc_id: includes.iter().any(|s| s == "canvadoc_document_id"),
        now: Some(now),
        ..AttachmentNeed::default()
    };
    let arows = AttachmentRows::load(pool, &need, domain_root).await?;
    let mut perm = FilePerm::load(call, arows.policy_scope(viewer, domain_root)).await?;
    let in_app_flag = in_app(call);
    let enc_key = call.ctx.app.encryption_keys.first().map(String::as_str);
    attachment_json_raises(&arows, att_id, viewer, includes)?;
    let mut retried = false;
    let mut obj = loop {
        let r = perm
        .ask(|p| {
            attachment_json(
                p,
                &arows,
                viewer,
                domain_root,
                &call.origin,
                att_id,
                &AttachmentUrlOpts { verifier, location },
                &AttachmentOpts {
                    includes,
                    omit_verifier_in_app,
                    access_token: call.params.get("access_token"),
                    instfs_id: call.params.get("instfs_id"),
                    in_app: in_app_flag,
                    blueprint_course_id,
                    encryption_key: enc_key,
                    avatar_api_request: Some(call.ctx.api),
                    ..AttachmentOpts::default()
                },
            )
        })
        .await?;
        match r {
            Err(u) if u.0 == MODULE_GATED_ATTACHMENT && !retried => {
                retried = true;
                perm.facts.files.gated_tag_locks = module_gate_locks(&call.ctx, &perm.facts, att_id, viewer).await?;
            }
            r => break r.map_err(attachment_json_unported)?,
        }
    };
    if with_doc_preview && obj.get("locked_for_user") != Some(&Value::Bool(true)) {
        obj.insert("canvadoc_session_url".into(), Value::Null);
    }
    Ok(obj)
}

/// The serializer reason [`attachment_gated_tag_locks`] resolves.
pub(crate) const MODULE_GATED_ATTACHMENT: &str = "attachment locked by module prerequisites";

/// What `attachment_json` raises in a FilesController action before the
/// serializer runs: `include[]=avatar` with no user (`construct_token`'s
/// `user.id`), and `include[]=enhanced_preview_url` on a file whose context
/// has no `*_file_file_preview_url` route.
pub(crate) fn attachment_json_raises(
    arows: &AttachmentRows,
    att_id: i64,
    viewer: Option<i64>,
    includes: &[String],
) -> Result<(), Fallback> {
    let Some(a) = arows.attachments.get(&att_id) else { return Ok(()) };
    if includes.iter().any(|i| i == "enhanced_preview_url") {
        match (a.context_type.as_deref(), a.context_id) {
            (Some("Course" | "Group" | "User" | "Account" | "AssessmentQuestion"), Some(_)) => {}
            // `context_url(nil, ...)`: `context.id`
            (None, _) | (_, None) => {
                return Err(Fallback::raised("NoMethodError", "undefined method 'id' for nil".into()));
            }
            (Some(kind), Some(_)) => {
                let name = format!("{}_file_file_preview_url", ruby_underscore(kind));
                return Err(Fallback::raised(
                    "NoMethodError",
                    format!("undefined method '{name}' for an instance of FilesController"),
                ));
            }
        }
    }
    if viewer.is_none() && includes.iter().any(|i| i == "avatar") {
        return Err(Fallback::raised("NoMethodError", "undefined method 'id' for nil".into()));
    }
    Ok(())
}

/// `String#underscore` for a class name.
fn ruby_underscore(class: &str) -> String {
    let mut out = String::new();
    let chars: Vec<char> = class.replace("::", "/").chars().collect();
    for (i, c) in chars.iter().enumerate() {
        if c.is_ascii_uppercase() {
            let prev = i.checked_sub(1).map(|j| chars[j]);
            let next = chars.get(i + 1);
            if prev.is_some_and(|p| p.is_ascii_lowercase() || p.is_ascii_digit())
                || (prev.is_some_and(|p| p.is_ascii_uppercase()) && next.is_some_and(|n| n.is_ascii_lowercase()))
            {
                out.push('_');
            }
            out.push(c.to_ascii_lowercase());
        } else {
            out.push(*c);
        }
    }
    out
}

/// File actions load the user, encryption key and Canvadocs status, check
/// preview URL contexts and retry module locks above. A non-Hash stored
/// in MasterContentTag#restrictions fails Rails' typed deserialization.
pub(crate) fn attachment_json_unported(u: canvas_serializers::Unported) -> Fallback {
    match u.0 {
        "attachment blueprint course restrictions" => Fallback::raised(
            "ActiveRecord::SerializationTypeMismatch",
            "can't load `restrictions`: was supposed to be a Hash".into(),
        ),
        reason => Fallback::raised("RuntimeError", format!("attachment serialization failed: {reason}")),
    }
}

/// [`attachment_gated_tag_locks`] for any viewer: with no user each gated
/// tag is locked (`find_or_create_progression(nil)` is nil).
pub(crate) async fn module_gate_locks(
    ctx: &crate::ctx::Ctx,
    facts: &Facts,
    att_id: i64,
    viewer: Option<i64>,
) -> Result<std::collections::HashMap<i64, bool>, Fallback> {
    match viewer {
        Some(uid) => attachment_gated_tag_locks(ctx, facts, att_id, uid).await,
        None => Ok(facts
            .files
            .attachment_module_tags
            .get(&att_id)
            .map(|tags| tags.iter().map(|t| (t.tag_id, true)).collect())
            .unwrap_or_default()),
    }
}

/// `Attachment#locked_by_module_item?`: each module tag's `locked_for?(user)` from the
/// user's progression (created as Rails does; no `deep_check_if_needed`).
async fn attachment_gated_tag_locks(
    ctx: &crate::ctx::Ctx,
    facts: &Facts,
    att_id: i64,
    user_id: i64,
) -> Result<std::collections::HashMap<i64, bool>, Fallback> {
    let tags = facts.files.attachment_module_tags.get(&att_id).map(Vec::as_slice).unwrap_or(&[]);
    // each tag reads its own course's progression
    let mut by_course: Vec<(i64, Vec<crate::routes::modules::progression::ItemTag>)> = Vec::new();
    for t in tags {
        let item = crate::routes::modules::progression::ItemTag {
            tag_id: t.tag_id,
            context_module_id: t.module_id,
            position: t.position,
        };
        match by_course.iter_mut().find(|(c, _)| *c == t.course_id.0) {
            Some((_, list)) => list.push(item),
            None => by_course.push((t.course_id.0, vec![item])),
        }
    }
    let mut locks = std::collections::HashMap::new();
    for (course_id, items) in &by_course {
        locks.extend(
            crate::routes::modules::progression::gated_tag_locks_including_pending(ctx, *course_id, user_id, items, false)
                .await?,
        );
    }
    Ok(locks)
}

/// `lock_at=`/`unlock_at=` with a param: the attribute cast in `Time.zone`.
async fn parse_optional_datetime(call: &Call, raw: Option<&str>) -> Result<Option<NaiveDateTime>, Fallback> {
    let Some(s) = raw else { return Ok(None) };
    let zone = crate::time_parse::request_zone(&call.ctx).await?;
    Ok(crate::time_parse::ar_cast(&zone, s, call.ctx.clock.now_naive()))
}

// ===========================================================================
// 1. Folders handlers
// ===========================================================================

async fn course_folder_show(
    State(app): State<AppState>,
    Path((cid, id)): Path<(String, String)>,
    req: Request,
) -> Response {
    api::serve(app, req, |call| folder_show_ctx(call, Some(("Course", cid)), id)).await
}

async fn group_folder_show(
    State(app): State<AppState>,
    Path((gid, id)): Path<(String, String)>,
    req: Request,
) -> Response {
    api::serve(app, req, |call| folder_show_ctx(call, Some(("Group", gid)), id)).await
}

async fn user_folder_show(
    State(app): State<AppState>,
    Path((uid, id)): Path<(String, String)>,
    req: Request,
) -> Response {
    api::serve(app, req, |call| folder_show_ctx(call, Some(("User", uid)), id)).await
}

async fn account_folder_show(
    State(app): State<AppState>,
    Path((aid, id)): Path<(String, String)>,
    req: Request,
) -> Response {
    api::serve(app, req, |call| folder_show_ctx(call, Some(("Account", aid)), id)).await
}

async fn folder_show(
    State(app): State<AppState>,
    Path(id): Path<String>,
    req: Request,
) -> Response {
    api::serve(app, req, |call| folder_show_ctx(call, None, id)).await
}

async fn folder_show_ctx(
    call: Call,
    ctx_spec: Option<(&'static str, String)>,
    raw_id: String,
) -> Outcome {
    let pool = call.ctx.app.db.default_pool();
    let now = call.ctx.clock.now_naive();

    let folder = if raw_id == "root" {
        let Some((kind, cid)) = ctx_spec else {
            return Ok(call.error(ApiError::NotFound));
        };
        let rctx = match resolve_context(&call, kind, &cid).await? {
            Ok(c) => c,
            Err(r) => return Ok(r),
        };
        fdb::get_or_create_root_folder(
            pool,
            rctx.context_type,
            rctx.context_id,
            rctx.root_account_id,
            now,
        )
        .await?
    } else {
        let fid = parse_numeric_id(&raw_id)?;
        if let Some((kind, cid)) = ctx_spec {
            let rctx = match resolve_context(&call, kind, &cid).await? {
                Ok(c) => c,
                Err(r) => return Ok(r),
            };
            match fdb::active_folder_in_context(pool, rctx.context_type, rctx.context_id, fid)
                .await?
            {
                Some(f) => f,
                None => return Ok(call.error(ApiError::NotFound)),
            }
        } else {
            match fdb::folder_by_id(pool, fid).await? {
                Some(f) if f.workflow_state != "deleted" => f,
                _ => return Ok(call.error(ApiError::NotFound)),
            }
        }
    };

    let viewer = viewer_id(&call);
    let mut perm = FilePerm::load(
        &call,
        FilesScope {
            folders: vec![folder.id],
            ..FilesScope::default()
        },
    )
    .await?;
    let allowed = perm
        .ask(|p| p.grants(&p.facts.files.folders[&folder.id], viewer.map(UserId), "read_contents"))
        .await?;
    if !allowed {
        return Ok(unauthorized(&call));
    }
    render_single_folder(&call, folder.id, None).await
}

async fn folder_api_index(
    State(app): State<AppState>,
    Path(raw_id): Path<String>,
    req: Request,
) -> Response {
    api::serve(app, req, |call| async move {
        let pool = call.ctx.app.db.default_pool();
        let fid = parse_numeric_id(&raw_id)?;
        let Some(folder) = fdb::folder_by_id(pool, fid).await? else {
            return Ok(call.error(ApiError::NotFound));
        };
        if folder.workflow_state == "deleted" {
            return Ok(call.error(ApiError::NotFound));
        }
        let viewer = viewer_id(&call);
        let mut perm = FilePerm::load(
            &call,
            FilesScope {
                folders: vec![folder.id],
                ..FilesScope::default()
            },
        )
        .await?;
        let allowed = perm
            .ask(|p| {
                p.grants(
                    &p.facts.files.folders[&folder.id],
                    viewer.map(UserId),
                    "read_contents",
                )
            })
            .await?;
        if !allowed {
            return Ok(unauthorized(&call));
        }
        let ctx = FileContext::parse(Some(&folder.context_type), Some(folder.context_id));
        let can_view_hidden = perm
            .ask(|p| p.can_view_hidden_files(ctx, viewer.map(UserId)))
            .await?;
        // `lock_options`: a blueprint child course marks its locked folders
        let locked = if can_view_hidden
            && folder.context_type == "Course"
            && fdb::course_blueprint_status(pool, folder.context_id).await? == fdb::BlueprintStatus::Child
        {
            Some(locked_folder_ids_for_course(pool, folder.context_id).await?)
        } else {
            None
        };
        let sort = if call.params.get("sort_by") == Some("position") {
            "position"
        } else {
            "name"
        };
        let search = call.params.get("search_term");
        let now = call.ctx.clock.now_naive();
        let all = fdb::list_folders(
            pool,
            Some(folder.id),
            None,
            can_view_hidden,
            search,
            sort,
            false,
            now,
        )
        .await?;
        let Some(page) = Page::from_params(&call.params, all.len()) else {
            return Ok(call.error(ApiError::NotFound));
        };
        let slice = page.slice(&all);
        let json = render_folder_list_locked(&call, slice, Some(can_view_hidden), locked).await?;
        let base_url = format!("{}/api/v1/folders/{}/folders", call.origin, folder.id);
        let link = page.link_header(&base_url, &call.params);
        Ok(api::with_link(call.json(json), &link))
    })
    .await
}

async fn folder_list_folders_and_files(
    State(app): State<AppState>,
    Path(raw_id): Path<String>,
    req: Request,
) -> Response {
    api::serve(app, req, |call| async move {
        let pool = call.ctx.app.db.default_pool();
        let fid = parse_numeric_id(&raw_id)?;
        let mut perm = FilePerm::load(&call, FilesScope::default()).await?;
        if !perm
            .ask(|p| p.feature_enabled(p.site_admin(), "files_a11y_rewrite"))
            .await?
        {
            return Ok(unauthorized(&call));
        }
        let Some(folder) = fdb::folder_by_id(pool, fid).await? else {
            return Ok(call.error(ApiError::NotFound));
        };
        if folder.workflow_state == "deleted" {
            return Ok(call.error(ApiError::NotFound));
        }
        let viewer = viewer_id(&call);
        let mut perm = FilePerm::load(
            &call,
            FilesScope {
                folders: vec![folder.id],
                ..FilesScope::default()
            },
        )
        .await?;
        if !perm
            .ask(|p| {
                p.grants(
                    &p.facts.files.folders[&folder.id],
                    viewer.map(UserId),
                    "read_contents",
                )
            })
            .await?
        {
            return Ok(unauthorized(&call));
        }
        let ctx = FileContext::parse(Some(&folder.context_type), Some(folder.context_id));
        let can_view_hidden = perm
            .ask(|p| p.can_view_hidden_files(ctx, viewer.map(UserId)))
            .await?;
        let bp_course = (can_view_hidden && folder.context_type == "Course").then_some(folder.context_id);
        let base_url = format!("{}/api/v1/folders/{}/all", call.origin, folder.id);
        render_combined_folders_and_files(
            &call,
            Some(folder.id),
            None,
            can_view_hidden,
            bp_course,
            &base_url,
        )
        .await
    })
    .await
}

async fn course_list_all_folders_and_files(
    State(app): State<AppState>,
    Path(cid): Path<String>,
    req: Request,
) -> Response {
    api::serve(app, req, |call| list_all_folders_and_files_ctx(call, "Course", cid)).await
}

async fn group_list_all_folders_and_files(
    State(app): State<AppState>,
    Path(gid): Path<String>,
    req: Request,
) -> Response {
    api::serve(app, req, |call| list_all_folders_and_files_ctx(call, "Group", gid)).await
}

async fn user_list_all_folders_and_files(
    State(app): State<AppState>,
    Path(uid): Path<String>,
    req: Request,
) -> Response {
    api::serve(app, req, |call| list_all_folders_and_files_ctx(call, "User", uid)).await
}

async fn list_all_folders_and_files_ctx(
    call: Call,
    kind: &'static str,
    raw_cid: String,
) -> Outcome {
    let rctx = match resolve_context(&call, kind, &raw_cid).await? {
        Ok(c) => c,
        Err(r) => return Ok(r),
    };
    let viewer = viewer_id(&call);
    let mut perm = FilePerm::load(&call, scope_for_ctx(&rctx)).await?;
    if !perm
        .ask(|p| p.feature_enabled(p.site_admin(), "files_a11y_rewrite"))
        .await?
    {
        return Ok(unauthorized(&call));
    }
    if !perm
        .ask(|p| p.file_context_grants(rctx.file_context(), viewer.map(UserId), "read_files"))
        .await?
    {
        return Ok(unauthorized(&call));
    }
    let can_view_hidden = perm
        .ask(|p| p.can_view_hidden_files(rctx.file_context(), viewer.map(UserId)))
        .await?;
    let bp_course = (can_view_hidden && rctx.context_type == "Course").then_some(rctx.context_id);
    let base_url = format!(
        "{}/api/v1/{}/{}/folders_and_files",
        call.origin,
        rctx.url_segment(),
        rctx.context_id
    );
    render_combined_folders_and_files(
        &call,
        None,
        Some(&rctx),
        can_view_hidden,
        bp_course,
        &base_url,
    )
    .await
}

async fn render_combined_folders_and_files(
    call: &Call,
    folder_id: Option<i64>,
    rctx: Option<&ResolvedContext>,
    can_view_hidden: bool,
    bp_course: Option<i64>,
    base_url: &str,
) -> Outcome {
    let pool = call.ctx.app.db.default_pool();
    let now = call.ctx.clock.now_naive();
    let sort = call
        .params
        .get("sort")
        .or_else(|| call.params.get("sort_by"))
        .unwrap_or("name");
    let desc = call.params.get("order") == Some("desc");
    let folder_sort_known = matches!(sort, "name" | "updated_at" | "created_at");
    let folder_desc = desc && folder_sort_known;
    let search = call.params.get("search_term");
    let ct_filter = call.params.array("content_types");
    let ex_ct_filter = call.params.array("exclude_content_types");
    let category = call.params.get("category");
    let mut includes = call.params.array("include");
    if sort == "user" && !includes.iter().any(|s| s == "user") {
        includes.push("user".into());
    }

    let ctx_pair = rctx.map(|c| (c.context_type, c.context_id));
    let folders = fdb::list_folders(
        pool,
        folder_id,
        ctx_pair,
        can_view_hidden,
        search,
        if folder_sort_known { sort } else { "name" },
        folder_desc,
        now,
    )
    .await?;

    let visible_folder_ids = if folder_id.is_none() && !can_view_hidden {
        if let Some(c) = rctx {
            Some(
                fdb::all_visible_folder_ids(
                    pool,
                    c.context_type,
                    c.context_id,
                    c.root_account_id,
                    now,
                )
                .await?,
            )
        } else {
            None
        }
    } else {
        None
    };

    let files = fdb::list_files(
        pool,
        folder_id,
        ctx_pair,
        visible_folder_ids.as_deref(),
        can_view_hidden,
        search,
        &ct_filter,
        &ex_ct_filter,
        category,
        sort,
        desc,
        now,
    )
    .await?;

    let total = folders.len() + files.len();
    let per_page = call
        .params
        .get("per_page")
        .map_or(25i64, crate::api::paginate::ruby_to_i)
        .clamp(1, 100) as usize;

    // Decode `BookmarkedCollection::ConcatCollection` page param (`["folders", [val, id]]` or `["files", [val, id]]`).
    enum CombinedPage {
        First,
        AfterFolder(Value, i64, String),
        AfterFile(Value, i64, String),
    }
    let parsed_page = match call.params.get("page").filter(|s| !s.is_empty()) {
        None | Some("first") | Some("1") => CombinedPage::First,
        Some(raw) if raw.starts_with("bookmark:") => {
            let tok = &raw["bookmark:".len()..];
            let decoded = URL_SAFE_NO_PAD
                .decode(tok.trim_end_matches('='))
                .ok()
                .and_then(|b| serde_json::from_slice::<Value>(&b).ok());
            match decoded.as_ref().and_then(|v| v.as_array()) {
                Some(arr) if arr.len() == 2 => {
                    let label = arr[0].as_str();
                    let sub = arr[1].as_array();
                    match (label, sub) {
                        (Some("folders"), Some(pair)) if pair.len() == 2 => {
                            if let Some(id) = pair[1].as_i64() {
                                CombinedPage::AfterFolder(pair[0].clone(), id, raw.to_string())
                            } else {
                                CombinedPage::First
                            }
                        }
                        (Some("files"), Some(pair)) if pair.len() == 2 => {
                            if let Some(id) = pair[1].as_i64() {
                                CombinedPage::AfterFile(pair[0].clone(), id, raw.to_string())
                            } else {
                                CombinedPage::First
                            }
                        }
                        _ => CombinedPage::First,
                    }
                }
                _ => CombinedPage::First,
            }
        }
        Some(raw)
            if raw.chars().all(|c| c.is_ascii_digit())
                && crate::api::paginate::ruby_to_i(raw) > 1 =>
        {
            return Ok(call.error(ApiError::Json(
                StatusCode::BAD_REQUEST,
                json!({
                    "status": "bad_request",
                    "errors": [{ "page": "Invalid page; please restart iteration and follow `next` links" }]
                }),
            )));
        }
        Some(_) => CombinedPage::First,
    };

    let (folder_start, file_start, current_page_tok) = match &parsed_page {
        CombinedPage::First => (0usize, 0usize, "first".to_string()),
        CombinedPage::AfterFolder(value, bm_id, raw) => {
            let start = folders.iter().position(|f| {
                after_bookmark(folder_bookmark_sort_value(f, sort), f.id, value, *bm_id, folder_desc)
            }).unwrap_or(folders.len());
            (start, 0usize, raw.clone())
        }
        CombinedPage::AfterFile(value, bm_id, raw) => {
            let mut start = files.len();
            for (i, file) in files.iter().enumerate() {
                if after_bookmark(file_bookmark_sort_value(pool, file, sort).await?, file.id, value, *bm_id, desc) {
                    start = i;
                    break;
                }
            }
            (folders.len(), start, raw.clone())
        }
    };

    let rem_folders = &folders[folder_start..];
    let take_folders = rem_folders.len().min(per_page);
    let page_folders = &rem_folders[..take_folders];
    let rem_slots = per_page - take_folders;
    let rem_files = &files[file_start..];
    let take_files = rem_files.len().min(rem_slots);
    let page_files = &rem_files[..take_files];

    let has_more = (rem_folders.len() - take_folders) + (rem_files.len() - take_files) > 0;
    let next_page_tok: Option<String> = if has_more {
        if let Some(last_file) = page_files.last() {
            let sort_val = file_bookmark_sort_value(pool, last_file, sort).await?;
            let bm = json!(["files", [sort_val, last_file.id]]);
            let raw_json = serde_json::to_string(&bm).expect("bookmark json");
            Some(format!("bookmark:{}", URL_SAFE_NO_PAD.encode(raw_json.as_bytes())))
        } else if let Some(last_folder) = page_folders.last() {
            let sort_val = folder_bookmark_sort_value(last_folder, sort);
            let bm = json!(["folders", [sort_val, last_folder.id]]);
            let raw_json = serde_json::to_string(&bm).expect("bookmark json");
            Some(format!("bookmark:{}", URL_SAFE_NO_PAD.encode(raw_json.as_bytes())))
        } else {
            None
        }
    } else {
        None
    };

    let mut items = Vec::with_capacity(page_folders.len() + page_files.len());
    if !page_folders.is_empty() {
        let locked = match bp_course {
            Some(cid)
                if canvas_db::master_courses::course_blueprint_status(pool, cid).await?
                    == canvas_db::master_courses::BlueprintStatus::Child =>
            {
                Some(locked_folder_ids_for_course(pool, cid).await?)
            }
            _ => None,
        };
        if let Value::Array(arr) =
            render_folder_list_locked(call, page_folders, Some(can_view_hidden), locked).await?
        {
            items.extend(arr);
        }
    }
    if !page_files.is_empty() {
        if let Value::Array(arr) = render_attachment_list(
            call,
            page_files,
            Some(can_view_hidden),
            bp_course,
            &includes,
            &[],
            false,
        )
        .await?
        {
            items.extend(arr);
        }
    }

    let mut resp = call.json(Value::Array(items));
    if let Ok(hv) = HeaderValue::from_str(&total.to_string()) {
        resp.headers_mut()
            .insert(header::HeaderName::from_static("x-total-items"), hv);
    }
    let link = files_bookmark_link_header(
        call,
        base_url,
        per_page as i64,
        &current_page_tok,
        next_page_tok.as_deref(),
    );
    Ok(api::with_link(resp, &link))
}

/// Plannable::Bookmarker compares the sort column and id even when
/// the row which supplied the bookmark has since been removed.
fn after_bookmark(value: Value, id: i64, anchor: &Value, anchor_id: i64, desc: bool) -> bool {
    use canvas_core::icu_collation::sort_key;
    let cmp = match (&value, anchor) {
        (Value::Null, Value::Null) => id.cmp(&anchor_id),
        (Value::Null, _) => return true,
        (_, Value::Null) => return false,
        (Value::String(a), Value::String(b)) => sort_key(a).cmp(&sort_key(b)),
        _ => value.as_i64().cmp(&anchor.as_i64()),
    }.then_with(|| id.cmp(&anchor_id));
    if desc { cmp.is_lt() } else { cmp.is_gt() }
}

fn format_bookmark_ts(ts: Option<NaiveDateTime>) -> Value {
    match ts {
        Some(t) => Value::String(t.format("%Y-%m-%d %H:%M:%S.%6f").to_string()),
        None => Value::Null,
    }
}

fn folder_bookmark_sort_value(f: &FolderRow, sort: &str) -> Value {
    match sort {
        "updated_at" => format_bookmark_ts(f.updated_at),
        "created_at" => format_bookmark_ts(f.created_at),
        _ => f.name.clone().map(Value::String).unwrap_or(Value::Null),
    }
}

async fn file_bookmark_sort_value(
    pool: &canvas_db::PgPool,
    a: &AttachmentRow,
    sort: &str,
) -> Result<Value, Fallback> {
    let v = match sort {
        "updated_at" => format_bookmark_ts(a.updated_at),
        "created_at" => format_bookmark_ts(a.created_at),
        "size" => a.size.map(Value::from).unwrap_or(Value::Null),
        "modified_by" => match a.user_id {
            Some(uid) => fdb::user_sortable_name(pool, uid)
                .await?
                .map(Value::String)
                .unwrap_or(Value::Null),
            None => Value::Null,
        },
        "rights" => match a.usage_rights_id {
            Some(urid) => fdb::usage_rights_justification(pool, urid)
                .await?
                .map(Value::String)
                .unwrap_or(Value::Null),
            None => Value::Null,
        },
        _ => a
            .display_name
            .clone()
            .map(Value::String)
            .unwrap_or(Value::Null),
    };
    Ok(v)
}

fn files_bookmark_link_header(
    call: &Call,
    base_url: &str,
    per_page: i64,
    current_page: &str,
    next_page: Option<&str>,
) -> String {
    let mut base = format!("{base_url}?");
    let query = call
        .params
        .to_query(&["page", "per_page", "access_token", "api_key"]);
    if !query.is_empty() {
        base.push_str(&query);
        base.push('&');
    }
    let rels: [(&str, Option<&str>); 4] = [
        ("next", next_page),
        ("last", next_page.is_none().then_some(current_page)),
        ("current", Some(current_page)),
        ("first", Some("first")),
    ];
    let mut kept = Vec::new();
    let mut size = 0;
    for (rel, page_tok) in rels {
        let Some(tok) = page_tok else { continue };
        let link = format!("{base}page={tok}&per_page={per_page}");
        if size + link.len() > 6 * 1024 {
            break;
        }
        size += link.len();
        kept.push((rel, link));
    }
    let order = ["current", "next", "first", "last"];
    let mut parts = Vec::new();
    for rel in order {
        if let Some((_, url)) = kept.iter().find(|(r, _)| *r == rel) {
            parts.push(format!("<{url}>; rel=\"{rel}\""));
        }
    }
    parts.join(",")
}

async fn course_folder_duplicates(
    State(app): State<AppState>,
    Path((cid, id)): Path<(String, String)>,
    req: Request,
) -> Response {
    api::serve(app, req, |call| folder_duplicates_ctx(call, "Course", cid, id)).await
}

async fn group_folder_duplicates(
    State(app): State<AppState>,
    Path((gid, id)): Path<(String, String)>,
    req: Request,
) -> Response {
    api::serve(app, req, |call| folder_duplicates_ctx(call, "Group", gid, id)).await
}

async fn user_folder_duplicates(
    State(app): State<AppState>,
    Path((uid, id)): Path<(String, String)>,
    req: Request,
) -> Response {
    api::serve(app, req, |call| folder_duplicates_ctx(call, "User", uid, id)).await
}

async fn folder_duplicates_ctx(
    call: Call,
    kind: &'static str,
    raw_cid: String,
    raw_id: String,
) -> Outcome {
    if let Some(r) = require_user(&call)? {
        return Ok(r);
    }
    let rctx = match resolve_context(&call, kind, &raw_cid).await? {
        Ok(c) => c,
        Err(r) => return Ok(r),
    };
    let mut perm = FilePerm::load(&call, FilesScope::default()).await?;
    let flags_ok = perm
        .ask(|p| {
            p.feature_enabled(p.site_admin(), "files_a11y_rewrite")
                && p.feature_enabled(p.site_admin(), "files_a11y_folder_duplicates")
        })
        .await?;
    if !flags_ok {
        return Ok(unauthorized(&call));
    }
    let pool = call.ctx.app.db.default_pool();
    let fid = parse_numeric_id(&raw_id)?;
    let Some(folder) = fdb::folder_by_id(pool, fid).await? else {
        return Ok(call.error(ApiError::NotFound));
    };
    if folder.context_type != rctx.context_type || folder.context_id != rctx.context_id {
        return Ok(unauthorized(&call));
    }
    let viewer = viewer_id(&call);
    let mut perm = FilePerm::load(
        &call,
        FilesScope {
            folders: vec![folder.id],
            ..FilesScope::default()
        },
    )
    .await?;
    if !perm
        .ask(|p| {
            p.grants(
                &p.facts.files.folders[&folder.id],
                viewer.map(UserId),
                "read_contents",
            )
        })
        .await?
    {
        return Ok(unauthorized(&call));
    }
    let dups = fdb::duplicate_folders(pool, &folder).await?;
    let json = render_folder_list(&call, &dups, None).await?;
    Ok(call.json(json!({ "duplicates": json })))
}

async fn course_resolve_path_root(
    State(app): State<AppState>,
    Path(cid): Path<String>,
    req: Request,
) -> Response {
    api::serve(app, req, |call| resolve_path_ctx(call, "Course", cid, None)).await
}

async fn course_resolve_path(
    State(app): State<AppState>,
    Path((cid, full_path)): Path<(String, String)>,
    req: Request,
) -> Response {
    api::serve(app, req, |call| resolve_path_ctx(call, "Course", cid, Some(full_path))).await
}

async fn group_resolve_path_root(
    State(app): State<AppState>,
    Path(gid): Path<String>,
    req: Request,
) -> Response {
    api::serve(app, req, |call| resolve_path_ctx(call, "Group", gid, None)).await
}

async fn group_resolve_path(
    State(app): State<AppState>,
    Path((gid, full_path)): Path<(String, String)>,
    req: Request,
) -> Response {
    api::serve(app, req, |call| resolve_path_ctx(call, "Group", gid, Some(full_path))).await
}

async fn user_resolve_path_root(
    State(app): State<AppState>,
    Path(uid): Path<String>,
    req: Request,
) -> Response {
    api::serve(app, req, |call| resolve_path_ctx(call, "User", uid, None)).await
}

async fn user_resolve_path(
    State(app): State<AppState>,
    Path((uid, full_path)): Path<(String, String)>,
    req: Request,
) -> Response {
    api::serve(app, req, |call| resolve_path_ctx(call, "User", uid, Some(full_path))).await
}

async fn resolve_path_ctx(
    call: Call,
    kind: &'static str,
    raw_cid: String,
    full_path: Option<String>,
) -> Outcome {
    let rctx = match resolve_context(&call, kind, &raw_cid).await? {
        Ok(c) => c,
        Err(r) => return Ok(r),
    };
    let viewer = viewer_id(&call);
    let mut perm = FilePerm::load(&call, scope_for_ctx(&rctx)).await?;
    let allowed = perm
        .ask(|p| {
            p.file_context_grants_any(
                rctx.file_context(),
                viewer.map(UserId),
                &[
                    "read_files",
                    "manage_files_add",
                    "manage_files_edit",
                    "manage_files_delete",
                ],
            )
        })
        .await?;
    if !allowed {
        return Ok(unauthorized(&call));
    }
    let can_view_hidden = perm
        .ask(|p| p.can_view_hidden_files(rctx.file_context(), viewer.map(UserId)))
        .await?;
    let components: Vec<String> = match full_path {
        Some(p) if !p.is_empty() => p
            .split('/')
            .filter(|s| !s.is_empty())
            .map(percent_decode)
            .collect(),
        _ => vec![],
    };
    let pool = call.ctx.app.db.default_pool();
    let now = call.ctx.clock.now_naive();
    let Some(folders) = fdb::resolve_folder_path(
        pool,
        rctx.context_type,
        rctx.context_id,
        rctx.root_account_id,
        &components,
        can_view_hidden,
        now,
    )
    .await?
    else {
        return Ok(call.error(ApiError::NotFound));
    };
    let json = render_folder_list(&call, &folders, Some(can_view_hidden)).await?;
    Ok(call.json(json))
}

async fn course_list_all_folders(
    State(app): State<AppState>,
    Path(cid): Path<String>,
    req: Request,
) -> Response {
    api::serve(app, req, |call| list_all_folders_ctx(call, "Course", cid)).await
}

async fn group_list_all_folders(
    State(app): State<AppState>,
    Path(gid): Path<String>,
    req: Request,
) -> Response {
    api::serve(app, req, |call| list_all_folders_ctx(call, "Group", gid)).await
}

async fn user_list_all_folders(
    State(app): State<AppState>,
    Path(uid): Path<String>,
    req: Request,
) -> Response {
    api::serve(app, req, |call| list_all_folders_ctx(call, "User", uid)).await
}

async fn list_all_folders_ctx(call: Call, kind: &'static str, raw_cid: String) -> Outcome {
    if let Some(r) = require_user(&call)? {
        return Ok(r);
    }
    let rctx = match resolve_context(&call, kind, &raw_cid).await? {
        Ok(c) => c,
        Err(r) => return Ok(r),
    };
    let viewer = viewer_id(&call);
    let mut perm = FilePerm::load(&call, scope_for_ctx(&rctx)).await?;
    if !perm
        .ask(|p| p.file_context_grants(rctx.file_context(), viewer.map(UserId), "read_files"))
        .await?
    {
        return Ok(unauthorized(&call));
    }
    let can_view_hidden = perm
        .ask(|p| p.can_view_hidden_files(rctx.file_context(), viewer.map(UserId)))
        .await?;
    let sort = if call.params.get("sort_by") == Some("position") {
        "position"
    } else {
        "name"
    };
    let pool = call.ctx.app.db.default_pool();
    let now = call.ctx.clock.now_naive();
    let all = fdb::list_folders(
        pool,
        None,
        Some((rctx.context_type, rctx.context_id)),
        can_view_hidden,
        call.params.get("search_term"),
        sort,
        false,
        now,
    )
    .await?;
    let Some(page) = Page::from_params(&call.params, all.len()) else {
        return Ok(call.error(ApiError::NotFound));
    };
    let slice = page.slice(&all);
    let json = render_folder_list(&call, slice, Some(can_view_hidden)).await?;
    let base_url = format!(
        "{}/api/v1/{}/{}/folders",
        call.origin,
        rctx.url_segment(),
        rctx.context_id
    );
    let link = page.link_header(&base_url, &call.params);
    Ok(api::with_link(call.json(json), &link))
}

async fn subfolder_create(
    State(app): State<AppState>,
    Path(folder_id): Path<String>,
    req: Request,
) -> Response {
    api::serve_json(app, req, |call| folder_create_action(call, Some(folder_id), None)).await
}

async fn course_folder_create(
    State(app): State<AppState>,
    Path(cid): Path<String>,
    req: Request,
) -> Response {
    api::serve_json(app, req, |call| folder_create_action(call, None, Some(("Course", cid)))).await
}

async fn group_folder_create(
    State(app): State<AppState>,
    Path(gid): Path<String>,
    req: Request,
) -> Response {
    api::serve_json(app, req, |call| folder_create_action(call, None, Some(("Group", gid)))).await
}

async fn user_folder_create(
    State(app): State<AppState>,
    Path(uid): Path<String>,
    req: Request,
) -> Response {
    api::serve_json(app, req, |call| folder_create_action(call, None, Some(("User", uid)))).await
}

async fn account_folder_create(
    State(app): State<AppState>,
    Path(aid): Path<String>,
    req: Request,
) -> Response {
    api::serve_json(app, req, |call| folder_create_action(call, None, Some(("Account", aid)))).await
}

/// FoldersController#create silently ignores missing and unreadable sources.
async fn clone_source_folder(call: &Call, source: Option<&str>, parent: &FolderRow) -> Result<Option<FolderRow>, Fallback> {
    let Some(id) = source.and_then(api::find::where_id) else { return Ok(None) };
    let pool = call.ctx.app.db.default_pool();
    let Some(folder) = fdb::folder_by_id(pool, id).await? else { return Ok(None) };
    let mut perm = FilePerm::load(call, FilesScope { folders: vec![id], ..Default::default() }).await?;
    if !perm.ask(|p| p.grants(&p.facts.files.folders[&id], viewer_id(call).map(UserId), "read")).await? {
        return Ok(None);
    }
    let now = call.ctx.clock.now_naive();
    let touch_source = !perm.ask(|p| p.feature_enabled(p.site_admin(), "fix_bp_folder_unsynced_issue")).await?;
    let cloned = fdb::clone_folder(pool, &folder, parent, now, false, touch_source).await.map_err(Fallback::after_write)?;
    if cloned.id != folder.id || touch_source && cloned.updated_at == Some(now) {
        fdb::touch_context(pool, &parent.context_type, parent.context_id, now).await.map_err(Fallback::after_write)?;
    }
    Ok(Some(cloned))
}

async fn folder_create_action(
    call: Call,
    route_folder_id: Option<String>,
    ctx_spec: Option<(&'static str, String)>,
) -> Outcome {
    if let Some(r) = require_user(&call)? {
        return Ok(r);
    }
    let pool = call.ctx.app.db.default_pool();
    let now = call.ctx.clock.now_naive();
    let viewer = viewer_id(&call);

    let (rctx, mut parent_folder) = if let Some(ref fid_raw) = route_folder_id {
        let fid = parse_numeric_id(fid_raw)?;
        let Some(pf) = fdb::folder_by_id(pool, fid).await? else {
            return Ok(call.error(ApiError::NotFound));
        };
        let kind: &'static str = match pf.context_type.as_str() {
            "Course" => "Course",
            "Group" => "Group",
            "User" => "User",
            "Account" => "Account",
            _ => return Ok(call.error(ApiError::NotFound)),
        };
        let rctx = match resolve_context(&call, kind, &pf.context_id.to_string()).await? {
            Ok(c) => c,
            Err(r) => return Ok(r),
        };
        (rctx, Some(pf))
    } else if let Some((kind, cid)) = ctx_spec {
        let rctx = match resolve_context(&call, kind, &cid).await? {
            Ok(c) => c,
            Err(r) => return Ok(r),
        };
        (rctx, None)
    } else {
        return Ok(call.error(ApiError::NotFound));
    };

    let pfp = call.params.get("parent_folder_path");
    let pfid = call.params.get("parent_folder_id");
    if (route_folder_id.is_some() && (pfp.is_some() || pfid.is_some()))
        || (pfp.is_some() && pfid.is_some())
    {
        return Ok(call.error(ApiError::Json(
            StatusCode::BAD_REQUEST,
            json!({ "message": "Can't set folder path and folder id" }),
        )));
    }

    if route_folder_id.is_none() {
        if let Some(pid_raw) = pfid {
            let pid = parse_numeric_id(pid_raw)?;
            let Some(pf) = fdb::active_folder_in_context(
                pool,
                rctx.context_type,
                rctx.context_id,
                pid,
            )
            .await?
            else {
                return Ok(call.error(ApiError::NotFound));
            };
            parent_folder = Some(pf);
        } else if let Some(path) = pfp {
            let root = fdb::get_or_create_root_folder(
                pool,
                rctx.context_type,
                rctx.context_id,
                rctx.root_account_id,
                now,
            )
            .await?;
            let mut perm = FilePerm::load(
                &call,
                FilesScope {
                    folders: vec![root.id],
                    ..FilesScope::default()
                },
            )
            .await?;
            if !perm
                .ask(|p| p.grants(&p.facts.files.folders[&root.id], viewer.map(UserId), "create"))
                .await?
            {
                return Ok(unauthorized(&call));
            }
            parent_folder = Some(
                fdb::assert_folder_path(
                    pool,
                    rctx.context_type,
                    rctx.context_id,
                    rctx.root_account_id,
                    path,
                    now,
                )
                .await?,
            );
        }
    }

    if let Some(ref pf) = parent_folder {
        let mut perm = FilePerm::load(
            &call,
            FilesScope {
                folders: vec![pf.id],
                ..FilesScope::default()
            },
        )
        .await?;
        if !perm
            .ask(|p| {
                p.grants(
                    &p.facts.files.folders[&pf.id],
                    viewer.map(UserId),
                    "manage_contents",
                )
            })
            .await?
        {
            return Ok(unauthorized(&call));
        }
    }

    // Authorize `:create` on context (`Folder#set_policy`: `!for_submissions? && context.grants_right?(:manage_files_add)`).
    let mut perm = FilePerm::load(&call, scope_for_ctx(&rctx)).await?;
    if !perm
        .ask(|p| p.file_context_grants(rctx.file_context(), viewer.map(UserId), "manage_files_add"))
        .await?
    {
        return Ok(unauthorized(&call));
    }

    let parent = match parent_folder {
        Some(pf) if pf.context_type == rctx.context_type && pf.context_id == rctx.context_id => pf,
        _ => {
            fdb::get_or_create_unfiled_folder(
                pool,
                rctx.context_type,
                rctx.context_id,
                rctx.root_account_id,
                now,
            )
            .await?
        }
    };

    if let Some(folder) = clone_source_folder(&call, call.params.get("source_folder_id"), &parent).await? {
        return render_single_folder(&call, folder.id, None).await.map_err(Fallback::after_write);
    }
    let raw_name = call.params.get("name").unwrap_or("").trim();
    if raw_name.chars().count() > 255 {
        return Ok(call.error(ApiError::Json(
            StatusCode::BAD_REQUEST,
            json!({ "name": ["is too long (maximum is 255 characters)"] }),
        )));
    }
    let clean_name = if raw_name.is_empty() {
        "New Folder".to_string()
    } else {
        raw_name.replace('/', "_")
    };
    let final_name = fdb::deduplicate_folder_name(pool, parent.id, &clean_name, None).await?;
    let full_name = format!(
        "{}/{final_name}",
        parent.full_name.as_deref().unwrap_or("")
    );

    let mut locked = call.params.boolean("locked");
    let ws = if call.params.get("just_hide") == Some("1") {
        locked = false;
        "hidden"
    } else if call.params.has("hidden") {
        if call.params.boolean("hidden") {
            "hidden"
        } else {
            "visible"
        }
    } else if parent.workflow_state == "hidden" {
        "hidden"
    } else {
        "visible"
    };

    let lock_at = parse_optional_datetime(&call, call.params.get("lock_at")).await?;
    let unlock_at = parse_optional_datetime(&call, call.params.get("unlock_at")).await?;
    let position = match call.params.get("position").and_then(|s| s.parse::<i32>().ok()) {
        Some(p) => p,
        None => fdb::next_folder_position(pool, parent.id).await?,
    };

    let created_id = fdb::insert_folder(
        pool,
        &final_name,
        &full_name,
        rctx.context_type,
        rctx.context_id,
        parent.id,
        ws,
        locked,
        lock_at,
        unlock_at,
        position,
        rctx.root_account_id,
        now,
    )
    .await?;

    render_single_folder(&call, created_id, None).await.map_err(Fallback::after_write)
}

async fn folder_method_override(
    State(app): State<AppState>,
    Path(raw_id): Path<String>,
    req: Request,
) -> Response {
    // Rack::MethodOverride: the form's `_method`, else the header
    let header = crate::routes::gradebook::header_method_override(&req);
    api::serve_json(app, req, |call| async move {
        let method = call.params.get("_method").map(str::to_ascii_lowercase).or(header);
        match method.as_deref() {
            Some("put") | Some("patch") => folder_update_inner(call, raw_id).await,
            Some("delete") => folder_api_destroy_inner(call, raw_id).await,
            _ => Err(Fallback::method_override_or_no_route(method.as_deref())),
        }
    })
    .await
}

async fn folder_update(
    State(app): State<AppState>,
    Path(raw_id): Path<String>,
    req: Request,
) -> Response {
    api::serve_json(app, req, |call| folder_update_inner(call, raw_id)).await
}

async fn folder_update_inner(call: Call, raw_id: String) -> Outcome {
        if let Some(r) = require_user(&call)? {
            return Ok(r);
        }
        let pool = call.ctx.app.db.default_pool();
        let fid = parse_numeric_id(&raw_id)?;
        let Some(folder) = fdb::folder_by_id(pool, fid).await? else {
            return Ok(call.error(ApiError::NotFound));
        };
        let viewer = viewer_id(&call);
        let mut perm = FilePerm::load(
            &call,
            FilesScope {
                folders: vec![folder.id],
                ..FilesScope::default()
            },
        )
        .await?;
        if !perm
            .ask(|p| p.grants(&p.facts.files.folders[&folder.id], viewer.map(UserId), "update"))
            .await?
        {
            return Ok(unauthorized(&call));
        }

        let mut new_parent_id = folder.parent_folder_id;
        if let Some(pid_raw) = call.params.get("parent_folder_id").filter(|s| !s.is_empty()) {
            let pid = parse_numeric_id(pid_raw)?;
            let Some(pf) = fdb::active_folder_in_context(
                pool,
                &folder.context_type,
                folder.context_id,
                pid,
            )
            .await?
            else {
                return Ok(call.error(ApiError::NotFound));
            };
            let mut pperm = FilePerm::load(
                &call,
                FilesScope {
                    folders: vec![pf.id],
                    ..FilesScope::default()
                },
            )
            .await?;
            if !pperm
                .ask(|p| {
                    p.grants(
                        &p.facts.files.folders[&pf.id],
                        viewer.map(UserId),
                        "manage_contents",
                    )
                })
                .await?
            {
                return Ok(unauthorized(&call));
            }
            if fdb::would_recurse_folder(pool, folder.id, pf.id).await? {
                return Ok(call.error(ApiError::Json(
                    StatusCode::BAD_REQUEST,
                    json!({ "parent_folder_id": ["A folder cannot be the parent of itself"] }),
                )));
            }
            new_parent_id = Some(pf.id);
        }

        let mut new_name = folder.name.clone().unwrap_or_default();
        if let Some(n) = call.params.get("name") {
            let trimmed = n.trim();
            if trimmed.chars().count() > 255 {
                return Ok(call.error(ApiError::Json(
                    StatusCode::BAD_REQUEST,
                    json!({ "name": ["is too long (maximum is 255 characters)"] }),
                )));
            }
            if new_parent_id.is_none() && trimmed != fdb::root_folder_name(&folder.context_type) {
                return Ok(call.error(ApiError::Json(
                    StatusCode::BAD_REQUEST,
                    json!({ "name": ["Root folder name cannot be changed"] }),
                )));
            }
            new_name = if trimmed.is_empty() {
                "New Folder".into()
            } else {
                trimmed.replace('/', "_")
            };
        }

        let mut locked = folder.locked.unwrap_or(false);
        let mut ws = folder.workflow_state.clone();
        if call.params.get("just_hide") == Some("1") {
            locked = false;
            ws = "hidden".into();
        } else {
            if call.params.has("locked") {
                locked = call.params.boolean("locked");
            }
            if call.params.has("hidden") {
                ws = if call.params.boolean("hidden") {
                    "hidden".into()
                } else {
                    "visible".into()
                };
            }
        }
        let lock_at = if call.params.has("lock_at") {
            parse_optional_datetime(&call, call.params.get("lock_at")).await?
        } else {
            folder.lock_at
        };
        let unlock_at = if call.params.has("unlock_at") {
            parse_optional_datetime(&call, call.params.get("unlock_at")).await?
        } else {
            folder.unlock_at
        };
        let position = if let Some(p) = call.params.get("position").and_then(|s| s.parse::<i32>().ok()) {
            Some(p)
        } else {
            folder.position
        };

        let (final_name, full_name) = if let Some(pid) = new_parent_id {
            let dedup = fdb::deduplicate_folder_name(pool, pid, &new_name, Some(folder.id)).await?;
            let p_full = fdb::folder_by_id(pool, pid)
                .await?
                .and_then(|f| f.full_name)
                .unwrap_or_default();
            let fn_str = format!("{p_full}/{dedup}");
            (dedup, fn_str)
        } else {
            (new_name.clone(), new_name)
        };

        let now = call.ctx.clock.now_naive();
        fdb::update_folder(
            pool,
            folder.id,
            &final_name,
            &full_name,
            new_parent_id,
            &ws,
            locked,
            lock_at,
            unlock_at,
            position,
            now,
        )
        .await?;

        if folder.full_name.as_deref() != Some(full_name.as_str()) {
            fdb::update_subfolder_full_names(pool, folder.id, &full_name, now).await?;
        }
        render_single_folder(&call, folder.id, None).await.map_err(Fallback::after_write)
}

async fn folder_api_destroy(
    State(app): State<AppState>,
    Path(raw_id): Path<String>,
    req: Request,
) -> Response {
    api::serve(app, req, |call| folder_api_destroy_inner(call, raw_id)).await
}

async fn folder_api_destroy_inner(call: Call, raw_id: String) -> Outcome {
        if let Some(r) = require_user(&call)? {
            return Ok(r);
        }
        let pool = call.ctx.app.db.default_pool();
        let fid = parse_numeric_id(&raw_id)?;
        let Some(folder) = fdb::folder_by_id(pool, fid).await? else {
            return Ok(call.error(ApiError::NotFound));
        };
        let viewer = viewer_id(&call);
        let mut perm = FilePerm::load(
            &call,
            FilesScope {
                folders: vec![folder.id],
                ..FilesScope::default()
            },
        )
        .await?;
        if !perm
            .ask(|p| p.grants(&p.facts.files.folders[&folder.id], viewer.map(UserId), "delete"))
            .await?
        {
            return Ok(unauthorized(&call));
        }
        if folder.parent_folder_id.is_none() {
            return Ok(call.error(ApiError::Json(
                StatusCode::BAD_REQUEST,
                json!({ "message": "Can't delete the root folder" }),
            )));
        }
        let is_bp_child = folder.context_type == "Course"
            && canvas_db::master_courses::course_blueprint_status(pool, folder.context_id).await?
                == canvas_db::master_courses::BlueprintStatus::Child;
        if is_bp_child
            && locked_folder_ids_for_course(pool, folder.context_id).await?.contains(&folder.id)
        {
            return Ok(call.error(ApiError::Json(
                StatusCode::BAD_REQUEST,
                json!({ "message": "Can't delete folder containing files locked by Blueprint Course" }),
            )));
        }
        if fdb::folder_has_contents(pool, folder.id).await?
            && call.params.get("force") != Some("true")
        {
            return Ok(call.error(ApiError::Json(
                StatusCode::BAD_REQUEST,
                json!({ "message": "Can't delete a folder with content" }),
            )));
        }
        let child_att_ids = if is_bp_child {
            canvas_db::master_courses::folder_tree_child_attachment_ids(pool, folder.id).await?
        } else {
            Vec::new()
        };
        let now = call.ctx.clock.now_naive();
        fdb::soft_delete_folder_tree(pool, folder.id, now).await?;
        if !child_att_ids.is_empty() {
            canvas_db::master_courses::mark_downstream_raw_batch(
                pool,
                "Attachment",
                &child_att_ids,
                &["manually_deleted", "deleted_at", "updated_at", "modified_at"],
                now,
            )
            .await?;
        }
        render_single_folder(&call, folder.id, None).await.map_err(Fallback::after_write)
}

async fn folder_create_file(
    State(app): State<AppState>,
    Path(raw_fid): Path<String>,
    req: Request,
) -> Response {
    api::serve_json(app, req, |call| async move {
        if let Some(r) = require_user(&call)? {
            return Ok(r);
        }
        let store = LocalStore::from_env(call.ctx.app.test_mode)?;
        let pool = call.ctx.app.db.default_pool();
        let fid = parse_numeric_id(&raw_fid)?;
        let Some(folder) = fdb::folder_by_id(pool, fid).await? else {
            return Ok(call.error(ApiError::NotFound));
        };
        let kind: &'static str = match folder.context_type.as_str() {
            "Course" => "Course",
            "Group" => "Group",
            "User" => "User",
            "Account" => "Account",
            _ => return Ok(call.error(ApiError::NotFound)),
        };
        let rctx = match resolve_context(&call, kind, &folder.context_id.to_string()).await? {
            Ok(c) => c,
            Err(r) => return Ok(r),
        };
        let viewer = viewer_id(&call);
        let mut perm = FilePerm::load(&call, scope_for_ctx(&rctx)).await?;
        // `Attachment#set_policy`: `:create` is `context.grants_right?(:manage_files_add)`
        if !perm
            .ask(|p| p.file_context_grants(rctx.file_context(), viewer.map(UserId), "manage_files_add"))
            .await?
        {
            return Ok(unauthorized(&call));
        }

        // Inject `parent_folder_id = folder.id` just as `FoldersController#create_file` does.
        let mut qs = format!("parent_folder_id={}", folder.id);
        let existing = call.params.to_query(&["parent_folder_id"]);
        if !existing.is_empty() {
            qs.push('&');
            qs.push_str(&existing);
        }
        // Build merged params preserving all body/query keys plus parent_folder_id
        let mut merged = call.params.clone();
        merged = merged.with_form(format!("parent_folder_id={}", folder.id).as_bytes());
        let outcome = file_store::preflight(
            &call,
            &store,
            &PreflightOpts {
                context_type: rctx.context_type,
                context_id: rctx.context_id,
                root_account_id: rctx.root_account_id,
                user_id: viewer,
                default_folder_id: Some(folder.id),
                check_quota: true,
                temporary: false,
                file_param: None,
                usage_rights_required: rctx.usage_rights_required,
            },
            Some(&merged),
        )
        .await?;
        Ok(outcome.response)
    })
    .await
}

async fn folder_copy_file(
    State(app): State<AppState>,
    Path(raw_dest): Path<String>,
    req: Request,
) -> Response {
    api::serve_json(app, req, |call| async move {
        if let Some(r) = require_user(&call)? {
            return Ok(r);
        }
        let Some(src_raw) = call.params.get("source_file_id").filter(|s| !s.is_empty()) else {
            return Ok(call.error(ApiError::Json(
                StatusCode::BAD_REQUEST,
                json!({ "message": "source_file_id must be provided" }),
            )));
        };
        let dest_id = parse_numeric_id(&raw_dest)?;
        let src_id = parse_numeric_id(src_raw)?;
        let pool = call.ctx.app.db.default_pool();
        let Some(dest_folder) = fdb::folder_by_id(pool, dest_id).await? else {
            return Ok(call.error(ApiError::NotFound));
        };
        let viewer = viewer_id(&call);
        let mut perm = FilePerm::load(
            &call,
            FilesScope {
                folders: vec![dest_folder.id],
                attachments: vec![src_id],
                ..FilesScope::default()
            },
        )
        .await?;
        if !perm
            .ask(|p| {
                p.grants(
                    &p.facts.files.folders[&dest_folder.id],
                    viewer.map(UserId),
                    "manage_contents",
                )
            })
            .await?
        {
            return Ok(unauthorized(&call));
        }
        let Some(src) = fdb::attachment_by_id(pool, src_id).await? else {
            return Ok(call.error(ApiError::NotFound));
        };
        if !perm
            .ask(|p| {
                p.grants(
                    &p.facts.files.attachments[&src.id],
                    viewer.map(UserId),
                    "download",
                )
            })
            .await?
        {
            return Ok(unauthorized(&call));
        }
        let dest_ctx = FileContext::parse(Some(&dest_folder.context_type), Some(dest_folder.context_id));
        if !perm
            .ask(|p| p.file_context_grants(dest_ctx, viewer.map(UserId), "manage_files_add"))
            .await?
        {
            return Ok(unauthorized(&call));
        }
        let on_dup = call.params.get("on_duplicate").filter(|s| !s.is_empty());
        if let Some(od) = on_dup {
            if !matches!(od, "overwrite" | "rename") {
                return Ok(call.error(ApiError::Json(
                    StatusCode::BAD_REQUEST,
                    json!({ "message": "on_duplicate must be 'overwrite' or 'rename'" }),
                )));
            }
        }
        let dname = src
            .display_name
            .as_deref()
            .or(src.filename.as_deref())
            .unwrap_or("File");
        if on_dup.is_none()
            && fdb::active_display_name_exists(pool, dest_folder.id, dname, None).await?
        {
            return Ok(call.error(ApiError::Json(
                StatusCode::CONFLICT,
                json!({ "message": "file already exists; set on_duplicate to 'rename' or 'overwrite'" }),
            )));
        }
        let now = call.ctx.clock.now_naive();
        let new_uuid = file_store::generate_uuid();
        let pos = fdb::next_attachment_position(pool, dest_folder.id).await?;
        let new_att = fdb::copy_attachment_row(
            pool,
            &dest_folder,
            &src,
            viewer,
            dname,
            &new_uuid,
            pos,
            now,
        )
        .await?;

        let custom_name = if on_dup == Some("rename") {
            call.params.get("name").filter(|s| !s.is_empty())
        } else {
            None
        };
        let final_att = file_store::handle_duplicates(
            pool,
            &new_att,
            if on_dup == Some("overwrite") {
                "overwrite"
            } else {
                "rename"
            },
            custom_name,
            now,
        )
        .await?;
        render_single_attachment(&call, final_att.id, None, None, &[], true, false, None).await.map_err(Fallback::after_write)
    })
    .await
}

async fn folder_copy_folder(
    State(app): State<AppState>,
    Path(raw_dest): Path<String>,
    req: Request,
) -> Response {
    api::serve_json(app, req, |call| async move {
        if let Some(r) = require_user(&call)? {
            return Ok(r);
        }
        let Some(src_raw) = call.params.get("source_folder_id").filter(|s| !s.is_empty()) else {
            return Ok(call.error(ApiError::Json(
                StatusCode::BAD_REQUEST,
                json!({ "message": "source_folder_id must be provided" }),
            )));
        };
        let dest_id = parse_numeric_id(&raw_dest)?;
        let src_id = parse_numeric_id(src_raw)?;
        let pool = call.ctx.app.db.default_pool();
        let Some(dest_folder) = fdb::folder_by_id(pool, dest_id).await? else {
            return Ok(call.error(ApiError::NotFound));
        };
        let viewer = viewer_id(&call);
        let mut perm = FilePerm::load(
            &call,
            FilesScope {
                folders: vec![dest_folder.id, src_id],
                ..FilesScope::default()
            },
        )
        .await?;
        if !perm
            .ask(|p| {
                p.grants(
                    &p.facts.files.folders[&dest_folder.id],
                    viewer.map(UserId),
                    "manage_contents",
                )
            })
            .await?
        {
            return Ok(unauthorized(&call));
        }
        let Some(src_folder) = fdb::folder_by_id(pool, src_id).await? else {
            return Ok(call.error(ApiError::NotFound));
        };
        let dest_full = dest_folder.full_name.as_deref().unwrap_or("");
        let src_full = src_folder.full_name.as_deref().unwrap_or("");
        if src_folder.context_type == dest_folder.context_type
            && src_folder.context_id == dest_folder.context_id
            && format!("{dest_full}/").starts_with(&format!("{src_full}/"))
        {
            return Ok(call.error(ApiError::Json(
                StatusCode::BAD_REQUEST,
                json!({ "message": "source folder may not contain destination folder" }),
            )));
        }
        let src_ctx =
            FileContext::parse(Some(&src_folder.context_type), Some(src_folder.context_id));
        let dest_ctx =
            FileContext::parse(Some(&dest_folder.context_type), Some(dest_folder.context_id));
        if !perm
            .ask(|p| {
                p.file_context_grants_any(
                    src_ctx,
                    viewer.map(UserId),
                    &["manage_files_add", "manage_files_edit", "manage_files_delete"],
                )
            })
            .await?
        {
            return Ok(unauthorized(&call));
        }
        if !perm
            .ask(|p| p.file_context_grants(dest_ctx, viewer.map(UserId), "manage_files_add"))
            .await?
        {
            return Ok(unauthorized(&call));
        }
        let now = call.ctx.clock.now_naive();
        let cloned = fdb::clone_folder_recursive(pool, &src_folder, &dest_folder, now).await?;
        render_single_folder(&call, cloned.id, None).await.map_err(Fallback::after_write)
    })
    .await
}

async fn course_media_folder(
    State(app): State<AppState>,
    Path(cid): Path<String>,
    req: Request,
) -> Response {
    api::serve(app, req, |call| media_folder_ctx(call, "Course", cid)).await
}

async fn group_media_folder(
    State(app): State<AppState>,
    Path(gid): Path<String>,
    req: Request,
) -> Response {
    api::serve(app, req, |call| media_folder_ctx(call, "Group", gid)).await
}

async fn media_folder_ctx(call: Call, kind: &'static str, raw_cid: String) -> Outcome {
    if let Some(r) = require_user(&call)? {
        return Ok(r);
    }
    let rctx = match resolve_context(&call, kind, &raw_cid).await? {
        Ok(c) => c,
        Err(r) => return Ok(r),
    };
    let viewer = viewer_id(&call).unwrap();
    let mut perm = FilePerm::load(&call, scope_for_ctx(&rctx)).await?;
    if !perm
        .ask(|p| p.file_context_grants(rctx.file_context(), Some(UserId(viewer)), "read_files"))
        .await?
    {
        return Ok(unauthorized(&call));
    }
    let can_manage = perm
        .ask(|p| {
            p.file_context_grants_any(
                rctx.file_context(),
                Some(UserId(viewer)),
                &["manage_files_add", "manage_files_edit", "manage_files_delete"],
            )
        })
        .await?;
    let pool = call.ctx.app.db.default_pool();
    let now = call.ctx.clock.now_naive();
    let folder = if can_manage {
        fdb::get_or_create_unique_folder(
            pool,
            rctx.context_type,
            rctx.context_id,
            rctx.root_account_id,
            "media",
            "Uploaded Media",
            now,
        )
        .await?
    } else {
        fdb::get_or_create_unique_folder(pool, "User", viewer, 0, "media", "Uploaded Media", now)
            .await?
    };
    render_single_folder(&call, folder.id, None).await
}

async fn course_icon_maker_folder(
    State(app): State<AppState>,
    Path(cid): Path<String>,
    req: Request,
) -> Response {
    api::serve(app, req, |call| async move {
        if let Some(r) = require_user(&call)? {
            return Ok(r);
        }
        let rctx = match resolve_context(&call, "Course", &cid).await? {
            Ok(c) => c,
            Err(r) => return Ok(r),
        };
        let viewer = viewer_id(&call);
        let mut perm = FilePerm::load(&call, scope_for_ctx(&rctx)).await?;
        let can_manage = perm
            .ask(|p| {
                p.file_context_grants_any(
                    rctx.file_context(),
                    viewer.map(UserId),
                    &["manage_files_add", "manage_files_edit", "manage_files_delete"],
                )
            })
            .await?;
        if !can_manage {
            return Ok(StatusCode::NO_CONTENT.into_empty());
        }
        let pool = call.ctx.app.db.default_pool();
        let now = call.ctx.clock.now_naive();
        let folder = fdb::get_or_create_unique_folder(
            pool,
            "Course",
            rctx.context_id,
            rctx.root_account_id,
            "icon maker icons",
            "Icon Maker Icons",
            now,
        )
        .await?;
        render_single_folder(&call, folder.id, None).await
    })
    .await
}

// ===========================================================================
// 2. Files API handlers
// ===========================================================================

async fn folder_files_index(
    State(app): State<AppState>,
    Path(raw_fid): Path<String>,
    req: Request,
) -> Response {
    api::serve(app, req, |call| files_api_index(call, Some(raw_fid), None)).await
}

async fn course_files_index(
    State(app): State<AppState>,
    Path(cid): Path<String>,
    req: Request,
) -> Response {
    api::serve(app, req, |call| files_api_index(call, None, Some(("Course", cid)))).await
}

async fn group_files_index(
    State(app): State<AppState>,
    Path(gid): Path<String>,
    req: Request,
) -> Response {
    api::serve(app, req, |call| files_api_index(call, None, Some(("Group", gid)))).await
}

async fn user_files_index(
    State(app): State<AppState>,
    Path(uid): Path<String>,
    req: Request,
) -> Response {
    api::serve(app, req, |call| files_api_index(call, None, Some(("User", uid)))).await
}

async fn files_api_index(
    call: Call,
    raw_fid: Option<String>,
    ctx_spec: Option<(&'static str, String)>,
) -> Outcome {
    let pool = call.ctx.app.db.default_pool();
    let now = call.ctx.clock.now_naive();
    let viewer = viewer_id(&call);

    let (folder, rctx) = if let Some((kind, cid)) = ctx_spec {
        let rctx = match resolve_context(&call, kind, &cid).await? {
            Ok(c) => c,
            Err(r) => return Ok(r),
        };
        let root = fdb::get_or_create_root_folder(
            pool,
            rctx.context_type,
            rctx.context_id,
            rctx.root_account_id,
            now,
        )
        .await?;
        (root, Some(rctx))
    } else if let Some(fid_raw) = raw_fid {
        let fid = match verify_api_id(&fid_raw)? {
            Ok(id) => id,
            Err(r) => return Ok(r),
        };
        let Some(f) = fdb::folder_by_id(pool, fid).await? else {
            return Ok(call.error(ApiError::NotFound));
        };
        (f, None)
    } else {
        return Ok(call.error(ApiError::NotFound));
    };

    let mut perm = FilePerm::load(
        &call,
        FilesScope {
            folders: vec![folder.id],
            ..FilesScope::default()
        },
    )
    .await?;
    if !perm
        .ask(|p| {
            p.grants(
                &p.facts.files.folders[&folder.id],
                viewer.map(UserId),
                "read_contents",
            )
        })
        .await?
    {
        return Ok(unauthorized(&call));
    }

    let ctx = FileContext::parse(Some(&folder.context_type), Some(folder.context_id));
    let can_view_hidden = perm
        .ask(|p| p.can_view_hidden_files(ctx, viewer.map(UserId)))
        .await?;

    let sort = call
        .params
        .get("sort")
        .or_else(|| call.params.get("sort_by"))
        .unwrap_or("name");
    let desc = call.params.get("order") == Some("desc");
    let mut includes = call.params.array("include");
    if sort == "user" && !includes.iter().any(|s| s == "user") {
        includes.push("user".into());
    }
    let only = call.params.array("only");
    let omit_verifier = !call.params.boolean("use_verifiers");

    let (files, base_url) = if let Some(ref c) = rctx {
        let visible_fids = if can_view_hidden {
            None
        } else {
            Some(
                fdb::all_visible_folder_ids(
                    pool,
                    c.context_type,
                    c.context_id,
                    c.root_account_id,
                    now,
                )
                .await?,
            )
        };
        let list = fdb::list_files(
            pool,
            None,
            Some((c.context_type, c.context_id)),
            visible_fids.as_deref(),
            can_view_hidden,
            call.params.get("search_term"),
            &call.params.array("content_types"),
            &call.params.array("exclude_content_types"),
            call.params.get("category"),
            sort,
            desc,
            now,
        )
        .await?;
        let url = format!(
            "{}/api/v1/{}/{}/files",
            call.origin,
            c.url_segment(),
            c.context_id
        );
        (list, url)
    } else {
        let list = fdb::list_files(
            pool,
            Some(folder.id),
            None,
            None,
            can_view_hidden,
            call.params.get("search_term"),
            &call.params.array("content_types"),
            &call.params.array("exclude_content_types"),
            call.params.get("category"),
            sort,
            desc,
            now,
        )
        .await?;
        let url = format!("{}/api/v1/folders/{}/files", call.origin, folder.id);
        (list, url)
    };

    let Some(page) = Page::from_params(&call.params, files.len()) else {
        return Ok(call.error(ApiError::NotFound));
    };
    let slice = page.slice(&files);
    let bp_course = if can_view_hidden && folder.context_type == "Course" {
        Some(folder.context_id)
    } else {
        None
    };
    let json = render_attachment_list(
        &call,
        slice,
        Some(can_view_hidden),
        bp_course,
        &includes,
        &only,
        omit_verifier,
    )
    .await?;
    // `log_asset_access(["files", @context], "files")`, recorded for a course
    if let (Some(c), Some(me)) = (rctx.as_ref().filter(|c| c.context_type == "Course"), viewer) {
        let mem_type = canvas_db::groups_collab_store::user_course_membership_type(pool, c.context_id, me).await?;
        canvas_db::groups_collab_store::log_asset_access(
            pool,
            me,
            "Course",
            c.context_id,
            c.root_account_id,
            &format!("files:course_{}", c.context_id),
            "files",
            "unknown",
            None,
            mem_type.as_deref(),
            call.ctx.clock.now_naive(),
        )
        .await?;
    }
    let link = page.link_header(&base_url, &call.params);
    Ok(api::with_link(call.json(json), &link))
}

async fn course_files_quota(
    State(app): State<AppState>,
    Path(cid): Path<String>,
    req: Request,
) -> Response {
    api::serve(app, req, |call| files_api_quota(call, "Course", cid)).await
}

async fn group_files_quota(
    State(app): State<AppState>,
    Path(gid): Path<String>,
    req: Request,
) -> Response {
    api::serve(app, req, |call| files_api_quota(call, "Group", gid)).await
}

async fn user_files_quota(
    State(app): State<AppState>,
    Path(uid): Path<String>,
    req: Request,
) -> Response {
    api::serve(app, req, |call| files_api_quota(call, "User", uid)).await
}

async fn web_course_files_quota(
    State(app): State<AppState>,
    Path(cid): Path<String>,
    req: Request,
) -> Response {
    let xhr = crate::routes::inbox::is_xhr(&req);
    let wants_json = crate::routes::inbox::wants_json(&req);
    api::serve(app, req, move |call| files_web_quota(call, "Course", cid, xhr, wants_json)).await
}

async fn web_group_files_quota(
    State(app): State<AppState>,
    Path(gid): Path<String>,
    req: Request,
) -> Response {
    let xhr = crate::routes::inbox::is_xhr(&req);
    let wants_json = crate::routes::inbox::wants_json(&req);
    api::serve(app, req, move |call| files_web_quota(call, "Group", gid, xhr, wants_json)).await
}

async fn web_user_files_quota(
    State(app): State<AppState>,
    Path(uid): Path<String>,
    req: Request,
) -> Response {
    let xhr = crate::routes::inbox::is_xhr(&req);
    let wants_json = crate::routes::inbox::wants_json(&req);
    api::serve(app, req, move |call| files_web_quota(call, "User", uid, xhr, wants_json)).await
}

async fn web_account_files_quota(
    State(app): State<AppState>,
    Path(aid): Path<String>,
    req: Request,
) -> Response {
    let xhr = crate::routes::inbox::is_xhr(&req);
    let wants_json = crate::routes::inbox::wants_json(&req);
    api::serve(app, req, move |call| files_web_quota(call, "Account", aid, xhr, wants_json)).await
}

async fn files_web_quota(
    call: Call,
    kind: &'static str,
    raw_cid: String,
    xhr: bool,
    wants_json: bool,
) -> Outcome {
    if call.ctx.login.is_none() {
        return web_refuse(&call, wants_json, ErrorAt::default());
    }
    let rctx = match resolve_context(&call, kind, &raw_cid).await? {
        Ok(c) => c,
        Err(_) => return Err(Fallback::NOT_FOUND),
    };
    let viewer = viewer_id(&call);
    let mut perm = FilePerm::load(&call, scope_for_ctx(&rctx)).await?;
    let permitted = perm
        .ask(|p| {
            let u = viewer.map(UserId);
            p.file_context_grants_any(
                rctx.file_context(),
                u,
                &["manage_files_add", "manage_files_edit", "manage_files_delete"],
            )
        })
        .await?;
    if !permitted {
        return web_refuse(&call, wants_json, ErrorAt::new(rctx.context_type, rctx.context_id, None));
    }
    let pool = call.ctx.app.db.default_pool();
    let site_admin = canvas_db::accounts::special(pool, "site_admin")
        .await?
        .map(|a| a.id);
    let (quota, quota_used) =
        fdb::get_quota(pool, rctx.context_type, rctx.context_id, site_admin).await?;
    let mut res = call.json(json!({
        "quota": w16_routes::number_to_human_size(quota),
        "quota_used": w16_routes::number_to_human_size(quota_used),
        "quota_full": quota_used >= quota,
    }));
    if !xhr {
        res.headers_mut()
            .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
        res.headers_mut()
            .insert(header::PRAGMA, HeaderValue::from_static("no-cache"));
    }
    Ok(res)
}

async fn files_api_quota(call: Call, kind: &'static str, raw_cid: String) -> Outcome {
    if let Some(r) = require_user(&call)? {
        return Ok(r);
    }
    let rctx = match resolve_context(&call, kind, &raw_cid).await? {
        Ok(c) => c,
        Err(r) => return Ok(r),
    };
    let viewer = viewer_id(&call);
    let mut perm = FilePerm::load(&call, scope_for_ctx(&rctx)).await?;
    let domain_root = AccountId(call.ctx.domain_root_account.id);
    let permitted = perm
        .ask(|p| {
            let u = viewer.map(UserId);
            if rctx.context_type == "User"
                && p.file_context_grants_any(
                    FileContext::Account(domain_root),
                    u,
                    &["manage_files_add", "manage_files_edit", "manage_files_delete"],
                )
            {
                return true;
            }
            // `@context.attachments.build` has :create/:update/:delete via manage_files_* on context
            p.file_context_grants_any(
                rctx.file_context(),
                u,
                &["manage_files_add", "manage_files_edit", "manage_files_delete"],
            )
        })
        .await?;
    if !permitted {
        return Ok(unauthorized(&call));
    }
    let pool = call.ctx.app.db.default_pool();
    let site_admin = canvas_db::accounts::special(pool, "site_admin")
        .await?
        .map(|a| a.id);
    let (quota, quota_used) =
        fdb::get_quota(pool, rctx.context_type, rctx.context_id, site_admin).await?;
    Ok(call.json(json!({ "quota": quota, "quota_used": quota_used })))
}

async fn files_api_show(
    State(app): State<AppState>,
    Path(raw_id): Path<String>,
    req: Request,
) -> Response {
    let referer = req.headers().contains_key(header::REFERER);
    api::serve(app, req, move |call| file_show_action(call, None, raw_id, referer)).await
}

async fn course_file_show(
    State(app): State<AppState>,
    Path((cid, id)): Path<(String, String)>,
    req: Request,
) -> Response {
    let referer = req.headers().contains_key(header::REFERER);
    api::serve(app, req, move |call| file_show_action(call, Some(("Course", cid)), id, referer)).await
}

async fn group_file_show(
    State(app): State<AppState>,
    Path((gid, id)): Path<(String, String)>,
    req: Request,
) -> Response {
    let referer = req.headers().contains_key(header::REFERER);
    api::serve(app, req, move |call| file_show_action(call, Some(("Group", gid)), id, referer)).await
}

async fn user_file_show(
    State(app): State<AppState>,
    Path((uid, id)): Path<(String, String)>,
    req: Request,
) -> Response {
    let referer = req.headers().contains_key(header::REFERER);
    api::serve(app, req, move |call| file_show_action(call, Some(("User", uid)), id, referer)).await
}

async fn file_show_action(
    call: Call,
    ctx_spec: Option<(&'static str, String)>,
    raw_id: String,
    has_referer: bool,
) -> Outcome {
    let id = match verify_api_id(&raw_id)? {
        Ok(id) => id,
        Err(r) => return Ok(r),
    };
    let pool = call.ctx.app.db.default_pool();
    // `forbid_api_calls_for_limited_access_students`
    if let Some(me) = viewer_id(&call)
        && !has_referer
        && crate::routes::calendar::user_in_limited_access_account(&call.ctx, me).await?
    {
        return Ok(unauthorized(&call));
    }
    let rctx = match ctx_spec {
        Some((kind, cid)) => match resolve_context(&call, kind, &cid).await? {
            Ok(c) => Some(c),
            Err(r) => return Ok(r),
        },
        None => None,
    };

    let mut att = if let Some(ref c) = rctx {
        fdb::attachment_by_id(pool, id)
            .await?
            .filter(|a| {
                a.context_type.as_deref() == Some(c.context_type)
                    && a.context_id == Some(c.context_id)
                    && a.file_state.as_deref() != Some("deleted")
            })
    } else {
        fdb::attachment_by_id(pool, id)
            .await?
            .filter(|a| a.file_state.as_deref() != Some("deleted"))
    };

    if att.is_none() {
        if let (Some(rct), Some(rcid_s)) = (
            call.params.get("replacement_chain_context_type"),
            call.params.get("replacement_chain_context_id"),
        ) {
            let ct = match rct {
                "course" | "Course" => Some("Course"),
                "account" | "Account" => Some("Account"),
                _ => None,
            };
            if let (Some(ct), Ok(rcid)) = (ct, parse_numeric_id(rcid_s)) {
                att = fdb::attachment_or_replacement(pool, ct, rcid, id)
                    .await?
                    .filter(|a| a.file_state.as_deref() == Some("available"));
            }
        }
    }

    let Some(att) = att else {
        return Ok(call.error(ApiError::NotFound));
    };

    // `params[:view] && @context.horizon_course?`: `context_module_action` and `"view": true`
    let mut horizon_view = false;
    let mut horizon_module_course: Option<i64> = None;
    if call.params.get("view").is_some_and(|v| !v.is_empty())
        && let Some(c) = rctx.as_ref().filter(|c| c.context_type == "Course")
    {
        horizon_view = file_store::horizon_course(&call, c.context_id).await?;
        if horizon_view && call.ctx.login.is_some() && fdb::attachment_has_module_tags(pool, att.id).await? {
            horizon_module_course = Some(c.context_id);
        }
    }
    let viewer = viewer_id(&call);
    let verifier = call.params.get("verifier");
    let location = call.params.get("location");
    let domain_root = AccountId(call.ctx.domain_root_account.id);
    // an assessment question's file is read through its bank's course
    let aq_course = match (att.context_type.as_deref(), att.context_id) {
        (Some("AssessmentQuestion"), Some(qid)) => match fdb::assessment_question_context(pool, qid).await? {
            Some((Some(t), Some(cid), _)) if t == "Course" => Some(CourseId(cid)),
            _ => None,
        },
        _ => None,
    };
    let mut perm = FilePerm::load(
        &call,
        FilesScope {
            attachments: vec![att.id],
            courses: aq_course.into_iter().collect(),
            ..FilesScope::default()
        },
    )
    .await?;
    let att_root = AccountId(att.root_account_id.unwrap_or(call.ctx.domain_root_account.id));
    let now = call.ctx.clock.now_naive();
    let allowed = safe_domain::linked_resource(&call, att.id).await? || check_attachment_access(
        pool,
        &mut perm,
        &att,
        viewer,
        verifier,
        location,
        "read",
        domain_root,
        now,
    )
    .await?;
    if !allowed {
        return Ok(unauthorized(&call));
    }

    let includes = call.params.array("include");
    let omit_verifier = !call.params.boolean("use_verifiers");
    let bp_course = if includes.iter().any(|s| s == "blueprint_course_status") {
        if att.context_type.as_deref() == Some("Course") {
            att.context_id
        } else {
            None
        }
    } else {
        None
    };

    // `url_options[:location] = nil unless root_account.feature_enabled?(:file_association_access)`
    let location = match location {
        Some(l) if perm.ask(|p| p.feature_enabled(att_root, "file_association_access")).await? => Some(l),
        _ => None,
    };
    let mut obj =
        single_attachment_obj(&call, att.id, verifier, location, &includes, omit_verifier, true, bp_course).await?;
    if horizon_view {
        if let (Some(cid), Some(uid)) = (horizon_module_course, viewer) {
            crate::routes::discussions::module_action::context_module_action(
                &call.ctx,
                cid,
                uid,
                &[("Attachment", att.id)],
                crate::routes::discussions::module_action::ModuleAction::Read,
            )
            .await
            .map_err(Fallback::after_write)?;
        }
        obj.insert("view".into(), Value::Bool(true));
    }
    Ok(call.json(Value::Object(obj)))
}

async fn files_api_method_override(
    State(app): State<AppState>,
    Path(raw_id): Path<String>,
    req: Request,
) -> Response {
    // Rack::MethodOverride: the form's `_method`, else the header
    let header = crate::routes::gradebook::header_method_override(&req);
    let referer = req.headers().contains_key(header::REFERER);
    api::serve_json(app, req, move |call| async move {
        let method = call.params.get("_method").map(str::to_ascii_lowercase).or(header);
        match method.as_deref() {
            Some("put") | Some("patch") => files_api_update_inner(call, raw_id).await,
            Some("delete") => files_destroy_inner(call, raw_id).await,
            // no `options`/`link`/`unlink` route for `files/:id`
            Some("options" | "link" | "unlink") => Err(Fallback::NO_ROUTE),
            // `post "files/:id", action: :api_show` (and `get` for `_method=get`)
            _ => file_show_action(call, None, raw_id, referer).await,
        }
    })
    .await
}

async fn files_api_update(
    State(app): State<AppState>,
    Path(raw_id): Path<String>,
    req: Request,
) -> Response {
    api::serve_json(app, req, |call| files_api_update_inner(call, raw_id)).await
}

async fn files_api_update_inner(call: Call, raw_id: String) -> Outcome {
        if let Some(r) = require_user(&call)? {
            return Ok(r);
        }
        let id = match verify_api_id(&raw_id)? {
            Ok(id) => id,
            Err(r) => return Ok(r),
        };
        let pool = call.ctx.app.db.default_pool();
        let Some(att) = fdb::attachment_by_id(pool, id).await? else {
            return Ok(call.error(ApiError::NotFound));
        };
        let viewer = viewer_id(&call);
        let mut perm = FilePerm::load(
            &call,
            FilesScope {
                attachments: vec![att.id],
                ..FilesScope::default()
            },
        )
        .await?;
        if !perm
            .ask(|p| p.grants(&p.facts.files.attachments[&att.id], viewer.map(UserId), "update"))
            .await?
        {
            return Ok(unauthorized(&call));
        }

        let mut new_folder_id = att.folder_id;
        if let Some(pid_raw) = call.params.get("parent_folder_id").filter(|s| !s.is_empty()) {
            let (Some(ct), Some(cid)) = (att.context_type.as_deref(), att.context_id) else {
                return Ok(call.error(ApiError::NotFound));
            };
            let pid = parse_numeric_id(pid_raw)?;
            let Some(folder) = fdb::active_folder_in_context(pool, ct, cid, pid).await? else {
                return Ok(call.error(ApiError::NotFound));
            };
            let mut fperm = FilePerm::load(
                &call,
                FilesScope {
                    folders: vec![folder.id],
                    ..FilesScope::default()
                },
            )
            .await?;
            if !fperm
                .ask(|p| {
                    p.grants(
                        &p.facts.files.folders[&folder.id],
                        viewer.map(UserId),
                        "update",
                    )
                })
                .await?
            {
                return Ok(unauthorized(&call));
            }
            new_folder_id = Some(folder.id);
        }

        let mut new_display_name = att.display_name.clone().unwrap_or_default();
        if let Some(n) = call.params.get("name") {
            // `params[:name].truncate(255)` (Rails truncate puts "..." at end if >255)
            new_display_name = if n.chars().count() > 255 {
                let prefix: String = n.chars().take(252).collect();
                format!("{prefix}...")
            } else {
                n.to_string()
            };
        }
        let lock_at = if call.params.has("lock_at") {
            parse_optional_datetime(&call, call.params.get("lock_at")).await?
        } else {
            att.lock_at
        };
        let unlock_at = if call.params.has("unlock_at") {
            parse_optional_datetime(&call, call.params.get("unlock_at")).await?
        } else {
            att.unlock_at
        };
        let old_locked = att.locked.unwrap_or(false);
        let mut locked = if call.params.has("locked") {
            call.params.boolean("locked")
        } else {
            old_locked
        };
        let file_state = if call.params.has("hidden") {
            if call.params.boolean("hidden") {
                "hidden".to_string()
            } else {
                "available".to_string()
            }
        } else {
            att.file_state.clone().unwrap_or_else(|| "available".into())
        };
        let visibility_level = if let Some(vl) = call.params.get("visibility_level") {
            if !matches!(vl, "inherit" | "context" | "institution" | "public") {
                return Ok(call.error(ApiError::Json(
                    StatusCode::BAD_REQUEST,
                    json!({ "visibility_level": ["is not included in the list"] }),
                )));
            }
            vl.to_string()
        } else {
            att.visibility_level.clone()
        };

        let duration = match (att.context_type.as_deref(), att.context_id) {
            (Some("Course"), Some(cid)) => file_store::duration_change(&call, &call.params, cid, Some(id)).await?,
            _ => None,
        };

        let ur_required = match (att.context_type.as_deref(), att.context_id) {
            (Some("Course"), Some(cid)) => {
                if let Some(c) = fdb::find_course(pool, cid).await? {
                    course_usage_rights_required(pool, &c).await?
                } else {
                    false
                }
            }
            (Some("Group"), Some(gid)) => {
                if let Some(g) = fdb::find_group(pool, gid).await? {
                    if g.context_type == "Course" {
                        if let Some(c) = fdb::find_course(pool, g.context_id).await? {
                            let req = course_usage_rights_required(pool, &c).await?;
                            if req {
                                locked = att.usage_rights_id.is_none();
                            }
                            req
                        } else {
                            false
                        }
                    } else {
                        false
                    }
                } else {
                    false
                }
            }
            _ => false,
        };

        if !locked && locked != old_locked && att.usage_rights_id.is_none() && ur_required {
            return Ok(call.error(ApiError::Json(
                StatusCode::BAD_REQUEST,
                json!({ "message": "This file must have usage_rights set before it can be published." }),
            )));
        }

        let folder_or_name_changed =
            new_folder_id != att.folder_id || Some(new_display_name.as_str()) != att.display_name.as_deref();
        let mut on_dup_mode = None;
        if folder_or_name_changed {
            if let Some(fid) = new_folder_id {
                if fdb::active_display_name_exists(pool, fid, &new_display_name, Some(att.id))
                    .await?
                {
                    match call.params.get("on_duplicate") {
                        Some("overwrite") => on_dup_mode = Some("overwrite"),
                        Some("rename") => on_dup_mode = Some("rename"),
                        _ => {
                            return Ok(call.error(ApiError::Json(
                                StatusCode::CONFLICT,
                                json!({ "message": "file already exists; use on_duplicate='overwrite' or 'rename'" }),
                            )));
                        }
                    }
                }
            }
        }

        let now = call.ctx.clock.now_naive();
        let updated = fdb::update_attachment_metadata(
            pool,
            att.id,
            new_folder_id,
            &new_display_name,
            lock_at,
            unlock_at,
            locked,
            &file_state,
            &visibility_level,
            duration,
            now,
        )
        .await?;

        if let Some(mode) = on_dup_mode {
            file_store::handle_duplicates(pool, &updated, mode, None, now).await.map_err(Fallback::after_write)?;
        }
        render_single_attachment(
            &call,
            att.id,
            call.params.get("verifier"),
            None,
            &[],
            true,
            false,
            None,
        )
        .await.map_err(Fallback::after_write)
}

/// `files#destroy` with `replace=true`: `can_replace_file?` in the file's
/// own context, then `destroy_content_and_replace` and the file's JSON.
/// `None` when `can_replace_file?` refuses.
pub(crate) async fn destroy_content_and_replace(call: &Call, att: &fdb::AttachmentRow) -> Result<Option<Response>, Fallback> {
    let pool = call.ctx.app.db.default_pool();
    let viewer = viewer_id(call);
    let owner = match FileContext::parse(att.context_type.as_deref(), att.context_id) {
        FileContext::User(u) => Some(u),
        _ => None,
    };
        // `@context.context` for contexts that aren't a course, account, group or user
        let via_course = match (att.context_type.as_deref(), att.context_id) {
            (Some(t @ ("Assignment" | "Submission" | "Quizzes::QuizSubmission")), Some(id)) => {
                fdb::context_course_id(pool, t, id).await?
            }
            _ => None,
        };
        let mut perm = FilePerm::load(
            call,
            FilesScope {
                attachments: vec![att.id],
                users: owner.into_iter().collect(),
                courses: via_course.map(CourseId).into_iter().collect(),
                ..FilesScope::default()
            },
        )
        .await?;
        {
            let domain_root = AccountId(call.ctx.domain_root_account.id);
            let ctx = match via_course {
                Some(cid) => FileContext::Course(CourseId(cid)),
                None => FileContext::parse(att.context_type.as_deref(), att.context_id),
            };
            let can_replace = match ctx {
                // `User#can_masquerade?(@current_user, @domain_root_account)`
                FileContext::User(uid) => match viewer {
                    Some(v) => crate::auth::can_masquerade(&call.ctx, uid.0, v).await?,
                    None => false,
                },
                FileContext::Course(_) | FileContext::Group(_) | FileContext::Account(_) => {
                    perm.ask(|p| {
                        p.file_context_grants_any(
                            ctx,
                            viewer.map(UserId),
                            &["manage_files_edit", "manage_files_delete"],
                        ) && p
                            .facts
                            .accounts
                            .get(&domain_root)
                            .is_some_and(|a| p.grants(a, viewer.map(UserId), "become_user"))
                    })
                    .await?
                }
                _ => false,
            };
            if !can_replace {
                return Ok(None);
            }
            // a raise from here renders before `respond_to`, in `@attachment.context`
            let err_ctx = match ctx {
                FileContext::Course(c) => Some(("Course", c.0)),
                FileContext::Group(g) => Some(("Group", g)),
                FileContext::Account(a) => Some(("Account", a.0)),
                FileContext::User(u) => Some(("User", u.0)),
                _ => None,
            };
            // `@context` is set directly, not by `get_context`: no badge counts
            if let Some((class, id)) = err_ctx {
                crate::after_write::note_context(class, id);
            }
            crate::after_write::note_error_at(ErrorAt { ctx: err_ctx, before_format: true, no_badge: true, tab: Some("files"), ..ErrorAt::default() });
            let root_att = match att.root_attachment_id {
                Some(rid) => fdb::attachment_by_id(pool, rid).await?.unwrap_or_else(|| att.clone()),
                None => att.clone(),
            };
            if root_att.display_name.as_deref() != Some("file_removed.pdf") {
                let store = LocalStore::from_env(call.ctx.app.test_mode)?;
                // `Attachment.file_removed_path`, shipped with the app
                let canvas_root =
                    std::path::PathBuf::from(std::env::var("CANVAS_ROOT").unwrap_or_else(|_| ".".into()));
                let placeholder_path = canvas_root.join("public/file_removed/file_removed.pdf");
                let placeholder_bytes = std::fs::read(&placeholder_path).map_err(|_| {
                    Fallback::raised("Errno::ENOENT", format!("No such file or directory @ rb_sysopen - {}", placeholder_path.display()))
                })?;
                let now = call.ctx.clock.now_naive();
                if !fdb::has_active_purgatory(pool, root_att.id).await? {
                    // `send_to_purgatory`: `FileUtils.cp full_filename, local_purgatory_file`
                    let Some(ref old_fn) = root_att.filename else {
                        return Err(Fallback::raised("TypeError", "no implicit conversion of nil into String".into()));
                    };
                    let old_path = store.full_filename(root_att.id, old_fn);
                    if !old_path.is_file() {
                        return Err(Fallback::raised(
                            "Errno::ENOENT",
                            format!("No such file or directory @ rb_sysopen - {}", store.rails_full_filename(root_att.id, old_fn)),
                        ));
                    }
                    if let Some(prefix_dir) = store
                        .full_filename(0, "x")
                        .parent()
                        .and_then(|p| p.parent())
                        .and_then(|p| p.parent())
                    {
                        let purg_dir = prefix_dir.join("purgatory");
                        let _ = std::fs::create_dir_all(&purg_dir);
                        let _ = std::fs::copy(&old_path, purg_dir.join(root_att.id.to_string()));
                    }
                    fdb::upsert_purgatory(pool, &root_att, viewer, now).await?;
                }
                if let Some(ref old_fn) = root_att.filename {
                    let old_path = store.full_filename(root_att.id, old_fn);
                    let _ = std::fs::remove_file(old_path);
                }
                let stored = store
                    .write(root_att.id, "file_removed.pdf", &placeholder_bytes)
                    .map_err(crate::api::Fallback::after_write)?;
                // Rails updates `root_attachment` and reloads children separately via
                // `att.children.find_each`, leaving `@attachment` un-reloaded when it is a copy.
                let pre_resp = if att.root_attachment_id.is_some() {
                    Some(
                        render_single_attachment(call, att.id, None, None, &[], true, false, None)
                            .await.map_err(Fallback::after_write)?,
                    )
                } else {
                    None
                };
                fdb::replace_attachment_and_children(
                    pool,
                    root_att.id,
                    stored.size,
                    &stored.md5,
                    now,
                )
                .await?;
                // `att.save!`'s `touch_context_if_appropriate`
                if let (Some(ct), Some(cid)) = (root_att.context_type.as_deref(), root_att.context_id)
                    && ct != "ConversationMessage"
                {
                    fdb::touch_context(pool, ct, cid, now).await.map_err(Fallback::after_write)?;
                }
                if let Some(resp) = pre_resp {
                    return Ok(Some(resp));
                }
            }
            render_single_attachment(call, att.id, None, None, &[], true, false, None).await.map(Some)
        }
}

async fn files_destroy(
    State(app): State<AppState>,
    Path(raw_id): Path<String>,
    req: Request,
) -> Response {
    api::serve(app, req, |call| files_destroy_inner(call, raw_id)).await
}

async fn files_destroy_inner(call: Call, raw_id: String) -> Outcome {
        if let Some(r) = require_user(&call)? {
            return Ok(r);
        }
        let id = match verify_api_id(&raw_id)? {
            Ok(id) => id,
            Err(r) => return Ok(r),
        };
        let pool = call.ctx.app.db.default_pool();
        let Some(att) = fdb::attachment_by_id(pool, id).await? else {
            return Ok(call.error(ApiError::NotFound));
        };
        let viewer = viewer_id(&call);
        if call.params.boolean("replace") {
            return match destroy_content_and_replace(&call, &att).await? {
                Some(res) => Ok(res),
                None => Ok(unauthorized(&call)),
            };
        }
        let mut perm = FilePerm::load(
            &call,
            FilesScope {
                attachments: vec![att.id],
                ..FilesScope::default()
            },
        )
        .await?;
        let can_delete = perm
            .ask(|p| p.grants(&p.facts.files.attachments[&att.id], viewer.map(UserId), "delete"))
            .await?;
        if !can_delete {
            if perm.facts.files.submission_associated_attachments.contains(&att.id) {
                return Ok(call.error(ApiError::Json(
                    StatusCode::FORBIDDEN,
                    json!({ "message": "Cannot delete a file that has been submitted as part of an assignment" }),
                )));
            }
            return Ok(call.error(ApiError::Json(
                StatusCode::UNAUTHORIZED,
                json!({ "message": "Unauthorized to delete this file" }),
            )));
        }
        if crate::master_courses::is_editing_restricted(
            pool,
            att.migration_id.as_deref(),
            canvas_db::master_courses::RestrictedModel::Attachment,
            canvas_db::master_courses::EditType::Any,
        )
        .await?
        {
            return Ok(unauthorized(&call));
        }
        let now = call.ctx.clock.now_naive();
        fdb::soft_delete_attachment(pool, att.id, now).await?;
        if canvas_db::master_courses::is_child_content(att.migration_id.as_deref()) {
            canvas_db::master_courses::mark_downstream_raw(
                pool,
                "Attachment",
                att.id,
                &["manually_deleted", "deleted_at", "updated_at", "modified_at"],
                now,
            )
            .await?;
        }
        render_single_attachment(&call, att.id, None, None, &[], true, false, None).await.map_err(Fallback::after_write)
}

async fn group_create_file(
    State(app): State<AppState>,
    Path(raw_gid): Path<String>,
    req: Request,
) -> Response {
    api::serve_json(app, req, |call| async move {
        if let Some(r) = require_user(&call)? {
            return Ok(r);
        }
        let store = LocalStore::from_env(call.ctx.app.test_mode)?;
        let pool = call.ctx.app.db.default_pool();
        let gid = parse_numeric_id(&raw_gid)?;
        let Some(group) = fdb::find_group(pool, gid).await? else {
            return Ok(call.error(ApiError::Json(
                StatusCode::NOT_FOUND,
                json!({ "message": "Group not found" }),
            )));
        };
        if group.workflow_state == "deleted" {
            return Ok(call.error(ApiError::NotFound));
        }
        if canvas_db::groups_collab_store::find_group(pool, gid)
            .await?
            .is_some_and(|g| g.non_collaborative)
        {
            return Ok(call.error(ApiError::Json(
                StatusCode::UNAUTHORIZED,
                json!({ "message": "Not authorized to upload file to Differentiation Tag" }),
            )));
        }
        let rctx = match resolve_context(&call, "Group", &raw_gid).await? {
            Ok(c) => c,
            Err(r) => return Ok(r),
        };
        let viewer = viewer_id(&call);
        let mut perm = FilePerm::load(&call, scope_for_ctx(&rctx)).await?;
        if !perm
            .ask(|p| {
                p.file_context_grants(rctx.file_context(), viewer.map(UserId), "manage_files_add")
            })
            .await?
        {
            return Ok(unauthorized(&call));
        }
        let submit_assignment = matches!(
            call.params.get("submit_assignment").map(str::to_ascii_lowercase).as_deref(),
            Some("true" | "1" | "t" | "yes" | "on")
        );
        // `opts[:folder] = @context.submissions_folder`, found or created
        // before the preflight
        let submissions_folder = if submit_assignment {
            let now = call.ctx.clock.now_naive();
            // write-safety: a lazy find-or-create; Rails' rerun finds the row
            Some(canvas_db::submissions_grading::get_or_create_submissions_folder(pool, "Group", gid, rctx.root_account_id, 0, "", now).await?)
        } else {
            None
        };
        let outcome = file_store::preflight_with_url_opts(
            &call,
            &store,
            &PreflightOpts {
                context_type: rctx.context_type,
                context_id: rctx.context_id,
                root_account_id: rctx.root_account_id,
                user_id: viewer,
                default_folder_id: submissions_folder,
                check_quota: !submit_assignment,
                temporary: false,
                file_param: None,
                usage_rights_required: rctx.usage_rights_required,
            },
            None,
            file_store::UrlUploadOpts { assignment_id: None, submit_assignment },
        )
        .await?;
        Ok(outcome.response)
    })
    .await
}

/// `POST /api/v1/courses/:course_id/files` (`CoursesController#create_file`).
async fn course_create_file(
    State(app): State<AppState>,
    Path(raw_cid): Path<String>,
    req: Request,
) -> Response {
    api::serve_json(app, req, |call| async move {
        if let Some(r) = require_user(&call)? {
            return Ok(r);
        }
        let rctx = match resolve_context(&call, "Course", &raw_cid).await? {
            Ok(c) => c,
            Err(r) => return Ok(r),
        };
        context_preflight(&call, rctx).await
    })
    .await
}

/// `POST /api/v1/users/:user_id/files` (`UsersController#create_file`).
/// Rails authorizes against `@user` but uploads into `@current_user`, so
/// only the viewer's own user is ported.
async fn user_create_file(
    State(app): State<AppState>,
    Path(raw_uid): Path<String>,
    req: Request,
) -> Response {
    api::serve_json(app, req, |call| async move {
        if let Some(r) = require_user(&call)? {
            return Ok(r);
        }
        let rctx = match resolve_context(&call, "User", &raw_uid).await? {
            Ok(c) => c,
            Err(r) => return Ok(r),
        };
        // `before_action :check_limited_access_for_students`: `@context` is the path's user
        // `check_limited_access_for_students` on the user `@context`
        if crate::routes::calendar::user_in_limited_access_account(&call.ctx, rctx.context_id).await? {
            return Ok(unauthorized(&call));
        }
        let mut perm = FilePerm::load(&call, scope_for_ctx(&rctx)).await?;
        // `authorized_action(@user.attachments.build, :create)`, then the
        // preflight goes to `@current_user`'s own files
        let me = viewer_id(&call).expect("require_user");
        if rctx.context_id != me {
            let target = rctx.file_context();
            if !perm.ask(|p| p.file_context_grants(target, Some(UserId(me)), "manage_files_add")).await? {
                return Ok(unauthorized(&call));
            }
            let mine = match resolve_context(&call, "User", "self").await? {
                Ok(c) => c,
                Err(r) => return Ok(r),
            };
            return context_preflight(&call, mine).await;
        }
        context_preflight(&call, rctx).await
    })
    .await
}

/// `authorized_action(Attachment.new(context:), :create)` then
/// `api_attachment_preflight(context, request, check_quota: true)`.
async fn context_preflight(call: &Call, rctx: ResolvedContext) -> Result<Response, Fallback> {
    let mut perm = FilePerm::load(call, scope_for_ctx(&rctx)).await?;
    let viewer = viewer_id(call);
    // `before_action :check_limited_access_for_students` (courses only;
    // `users#create_file` has no such filter)
    // `context_account.limited_access_for_user?(@current_user)`
    if rctx.context_type == "Course"
        && let Some(course) = fdb::find_course(call.ctx.app.db.default_pool(), rctx.context_id).await?
        && let Some(res) = crate::routes::calendar::check_limited_access(
            call,
            crate::routes::calendar::LimitedAccessCtx::Account(course.account_id),
        )
        .await?
    {
        return Ok(res);
    }
    if !perm
        .ask(|p| {
            p.file_context_grants(rctx.file_context(), viewer.map(UserId), "manage_files_add")
        })
        .await?
    {
        return Ok(unauthorized(call));
    }
    let store = LocalStore::from_env(call.ctx.app.test_mode)?;
    let outcome = file_store::preflight(
        call,
        &store,
        &PreflightOpts {
            context_type: rctx.context_type,
            context_id: rctx.context_id,
            // `Attachment#set_root_account` prefers `Attachment.current_root_account`,
            // which `load_account` sets to the domain root account.
            root_account_id: call.ctx.domain_root_account.id,
            user_id: viewer,
            default_folder_id: None,
            check_quota: true,
            temporary: false,
            file_param: None,
            usage_rights_required: rctx.usage_rights_required,
        },
        None,
    )
    .await?;
    Ok(outcome.response)
}

/// `GET /courses/:course_id/files`, `/courses/:course_id/files/folder(/*full_path)`,
/// `/courses/:course_id/files/search` (`FilesController#index` / `#react_files`).
async fn course_files_html(
    State(app): State<AppState>,
    Path(raw_cid): Path<String>,
    req: Request,
) -> Response {
    let cookie = cookie_of(&req);
    let headers = req.headers().clone();
    crate::page::serve(app, req, move |req| course_files_html_inner(req, raw_cid, cookie, headers)).await
}

/// The raw `Cookie` header, for the logged-out login redirect.
fn cookie_of(req: &Request) -> Option<String> {
    req.headers().get(header::COOKIE).and_then(|v| v.to_str().ok()).map(str::to_string)
}

async fn course_files_html_path(
    State(app): State<AppState>,
    Path((raw_cid, _full_path)): Path<(String, String)>,
    req: Request,
) -> Response {
    let cookie = cookie_of(&req);
    let headers = req.headers().clone();
    crate::page::serve(app, req, move |req| course_files_html_inner(req, raw_cid, cookie, headers)).await
}

async fn course_files_html_inner(
    mut req: crate::page::Req,
    raw_cid: String,
    cookie: Option<String>,
    headers: axum::http::HeaderMap,
) -> Result<Response, Fallback> {
    use crate::routes::auth::login_redirect;
    use crate::page::env_helpers::{course_inherited_bool, insert_tutorial_js_env};
    use crate::page::{CourseShell, Owner, Page, Shell};

    let cid = parse_numeric_id(&raw_cid)?;
    req.ctx.localized = true;
    // logged out: a public course renders with the anonymous shell
    let shell = if req.ctx.login.is_some() {
        Shell::load(&req).await?
    } else if login_redirect::anon_can_read_course(&req, cid).await? {
        Shell::load_anonymous(&req).await?
    } else {
        // `authorized_action(@context, nil, :read)`
        return login_redirect::unauthorized_to_login(&req, cookie.as_deref()).map(login_redirect::no_cache);
    };
    let viewer = (!shell.anonymous).then_some(UserId(shell.user.id));
    let pool = req.ctx.app.db.default_pool();
    let extra = &[
        "read_files",
        "manage_files_add",
        "manage_files_edit",
        "manage_files_delete",
        "manage",
    ];
    let ctx = CourseShell::load(&req, &shell, cid, extra).await?;
    let can_files = ctx.can("read_files")
        || ctx.can("manage_files_add")
        || ctx.can("manage_files_edit")
        || ctx.can("manage_files_delete");
    let authorized = can_files && ctx.tab_enabled(crate::page::nav::TAB_FILES);
    if !can_files && shell.anonymous {
        return login_redirect::unauthorized_to_login(&req, cookie.as_deref()).map(login_redirect::no_cache);
    }
    if !can_files {
        // `authorized_action` -> `render_unauthorized_action`
        let opts = crate::routes::discussions::pages::CourseUnauthOpts {
            active_tab: Some("files"),
            js_env_from_view: true,
            ..Default::default()
        };
        return crate::routes::discussions::pages::render_course_unauthorized(&req, &shell, ctx, &headers, opts).await;
    }
    if !authorized {
        // `tab_enabled?` -> `render_tab_disabled`
        return crate::routes::discussions::pages::redirect_course_tab_disabled(&req, &headers, &shell.base_url, cid);
    }

    let files_a11y = shell.flag(Owner::SiteAdmin, "files_a11y_rewrite");
    let files_toggle = shell.flag(Owner::SiteAdmin, "files_a11y_rewrite_toggle");
    let files_v2 = if !files_a11y {
        false
    } else if !files_toggle {
        true
    } else {
        // Check `user.files_ui_version` (`get_preference(:files_ui_version) || "v2"`)
        let pref = shell.prefs.get("files_ui_version").and_then(|v| v.as_str());
        pref != Some("v1")
    };

    let now = req.ctx.clock.now_naive();
    let (root_folder_id, root_folder_right): (Value, Value) = if files_v2 {
        let folder = fdb::get_or_create_root_folder(
            pool,
            "Course",
            cid,
            ctx.course.root_account_id,
            now,
        )
        .await?;
        let rctx = ResolvedContext {
            context_type: "Course",
            context_id: cid,
            root_account_id: ctx.course.root_account_id,
            usage_rights_required: false,
        };
        let mut scope = scope_for_ctx(&rctx);
        scope.users.extend(viewer);
        scope.folders.push(folder.id);
        let facts = load_files(pool, &scope).await?;
        let fenv = Env {
            pool,
            registry: &req.ctx.app.flags,
            site_admin_id: Some(shell.site_admin),
            domain_root_account_id: Some(shell.root.id),
            local: req.ctx.app.test_mode,
        };
        let mut pf = PolicyFlags::new(&req.ctx.app.flags);
        let fid = folder.id;
        let can_read = pf
            .settle(&fenv, |f| {
                let p = Policy::new(&facts, f, now);
                p.grants(&p.facts.files.folders[&fid], viewer, "read_contents")
            })
            .await?;
        (json!(folder.id), json!(can_read))
    } else {
        (Value::Null, Value::Null)
    };

    let course_env = canvas_db::page_env_store::course_env(pool, cid)
        .await?
        .ok_or(Fallback::NOT_FOUND)?;
    let account_chain =
        canvas_db::page_env_store::account_chain_settings(pool, ctx.course.account_id).await?;
    let usage_rights_required = course_inherited_bool(
        course_env.settings.as_deref(),
        &account_chain,
        "usage_rights_required",
        false,
    );

    // `external_tools_display_hashes(:file_menu / :file_index_menu, @context)`
    let account_ids: Vec<i64> = account_chain.iter().map(|a| a.id).collect();
    let can_right = |r: &str| ctx.try_can(r);
    let file_menu_tools = crate::page::rce::external_tools_display_hashes(
        pool, &shell.base_url, "file_menu", crate::page::rce::ToolContext::Course(cid), &account_ids, &["accept_media_types"], can_right,
    )
    .await?;
    let file_index_menu_tools = crate::page::rce::external_tools_display_hashes(
        pool, &shell.base_url, "file_index_menu", crate::page::rce::ToolContext::Course(cid), &account_ids, &[], can_right,
    )
    .await?;

    let ctx_obj = json!({
        "asset_string": format!("course_{cid}"),
        "name": ctx.course.name,
        "usage_rights_required": usage_rights_required,
        "permissions": {
            "manage_files_add": ctx.can("manage_files_add"),
            "manage_files_edit": ctx.can("manage_files_edit"),
            "manage_files_delete": ctx.can("manage_files_delete"),
        },
        "file_menu_tools": file_menu_tools,
        "file_index_menu_tools": file_index_menu_tools,
        "root_folder_id": root_folder_id,
        "root_folder_right": root_folder_right,
    });
    let files_contexts = if files_v2 {
        if root_folder_right == Value::Bool(true) {
            vec![ctx_obj]
        } else {
            vec![]
        }
    } else {
        vec![ctx_obj]
    };

    let mut js_env = Map::new();
    js_env.insert("FILES_CONTEXTS".into(), Value::Array(files_contexts));
    js_env.insert("COURSE_ID".into(), json!(cid.to_string()));

    let fenv = Env {
        pool,
        registry: &req.ctx.app.flags,
        site_admin_id: Some(shell.site_admin),
        domain_root_account_id: Some(shell.root.id),
        local: req.ctx.app.test_mode,
    };
    insert_tutorial_js_env(&mut js_env, pool, &fenv, &shell, true, ctx.can("manage"))
        .await?;

    // log_asset_access(["files", @context], "files", "other")
    // `log_asset_access` needs a user
    if !shell.anonymous {
        let mem_type = canvas_db::groups_collab_store::user_course_membership_type(
            pool,
            cid,
            shell.user.id,
        )
        .await?;
        canvas_db::groups_collab_store::log_asset_access(
            pool,
            shell.user.id,
            "Course",
            cid,
            ctx.course.root_account_id,
            &format!("files:course_{cid}"),
            "files",
            "other",
            None,
            mem_type.as_deref(),
            now,
        )
        .await?;
    }

    let student_view_button = (ctx.can("use_student_view")
        && !ctx.tab_hidden(crate::page::nav::TAB_FILES))
    .then(|| format!("/courses/{cid}/student_view/1"));

    let page = ctx.page(Page {
        title: Some(crate::i18n::t(&shell.locale, "files.files_page_title", "Files", &[])),
        js_bundles: vec![if files_v2 { "files_v2" } else { "files" }],
        css_bundles: vec!["react_files"],
        env: js_env,
        body_classes: vec!["full-width", "padless-content"],
        crumbs: vec![],
        active_tab: Some("files".into()),
        context_in_env: true,
        content: String::new(),
        student_view_button,
        ..Page::default()
    });
    crate::page::render(&req, &shell, page).await
}

/// `GET /groups/:group_id/files`, `/groups/:group_id/files/folder(/*full_path)`,
/// `/groups/:group_id/files/search` (`FilesController#index` / `#react_files`).
async fn group_files_html(
    State(app): State<AppState>,
    Path(raw_gid): Path<String>,
    req: Request,
) -> Response {
    let headers = req.headers().clone();
    crate::page::serve(app, req, move |req| group_files_html_inner(req, raw_gid, headers)).await
}

async fn group_files_html_path(
    State(app): State<AppState>,
    Path((raw_gid, _full_path)): Path<(String, String)>,
    req: Request,
) -> Response {
    let headers = req.headers().clone();
    crate::page::serve(app, req, move |req| group_files_html_inner(req, raw_gid, headers)).await
}

async fn group_files_html_inner(
    mut req: crate::page::Req,
    raw_gid: String,
    headers: axum::http::HeaderMap,
) -> Result<Response, Fallback> {
    use crate::page::env_helpers::{
        account_inherited_bool, course_inherited_bool, insert_tutorial_js_env,
    };
    use crate::page::{GroupShell, Owner, Page, Shell};

    let gid = parse_numeric_id(&raw_gid)?;
    req.ctx.localized = true;
    let shell = Shell::load(&req).await?;
    let pool = req.ctx.app.db.default_pool();
    let extra = &[
        "read_files",
        "manage_files_add",
        "manage_files_edit",
        "manage_files_delete",
        "manage_content",
    ];
    let ctx = GroupShell::load(&req, &shell, gid, extra).await?;
    let can_read = ctx.can("read_files")
        || ctx.can("manage_files_add")
        || ctx.can("manage_files_edit")
        || ctx.can("manage_files_delete");
    if !can_read {
        // `authorized_action` -> `render_unauthorized_action`
        return crate::routes::discussions::pages::render_group_unauthorized_env(
            &req, &shell, ctx, &headers, serde_json::Map::new(), Some("files"), false, false, true,
        )
        .await;
    }
    if !ctx.tab_enabled(crate::page::nav::GROUP_TAB_FILES) {
        // `render_tab_disabled`: the notice, then the group's page
        let msg = crate::i18n::t(
            &shell.locale, "application.notices.page_disabled_for_group", "That page has been disabled for this group", &[],
        );
        return crate::routes::groups_collab::before::flash_redirect_with(
            &req.ctx.app.cookie_key, req.ctx.clock.now().timestamp(), &headers,
            &format!("{}/groups/{gid}", shell.base_url), "notice", &msg, false,
        );
    }

    let files_a11y = shell.flag(Owner::SiteAdmin, "files_a11y_rewrite");
    let files_toggle = shell.flag(Owner::SiteAdmin, "files_a11y_rewrite_toggle");
    let files_v2 = if !files_a11y {
        false
    } else if !files_toggle {
        true
    } else {
        let pref = shell.prefs.get("files_ui_version").and_then(|v| v.as_str());
        pref != Some("v1")
    };

    let now = req.ctx.clock.now_naive();
    let (root_folder_id, root_folder_right): (Value, Value) = if files_v2 {
        let folder = fdb::get_or_create_root_folder(
            pool,
            "Group",
            gid,
            ctx.group.root_account_id,
            now,
        )
        .await?;
        let rctx = ResolvedContext {
            context_type: "Group",
            context_id: gid,
            root_account_id: ctx.group.root_account_id,
            usage_rights_required: false,
        };
        let mut scope = scope_for_ctx(&rctx);
        scope.users.push(UserId(shell.user.id));
        scope.folders.push(folder.id);
        let facts = load_files(pool, &scope).await?;
        let fenv = Env {
            pool,
            registry: &req.ctx.app.flags,
            site_admin_id: Some(shell.site_admin),
            domain_root_account_id: Some(shell.root.id),
            local: req.ctx.app.test_mode,
        };
        let mut pf = PolicyFlags::new(&req.ctx.app.flags);
        let fid = folder.id;
        let me = UserId(shell.user.id);
        let can_read = pf
            .settle(&fenv, |f| {
                let p = Policy::new(&facts, f, now);
                p.grants(&p.facts.files.folders[&fid], Some(me), "read_contents")
            })
            .await?;
        (json!(folder.id), json!(can_read))
    } else {
        (Value::Null, Value::Null)
    };

    let account_chain =
        canvas_db::page_env_store::account_chain_settings(pool, ctx.account_id).await?;
    let usage_rights_required = if let Some(pc) = &ctx.parent_course {
        let course_env = canvas_db::page_env_store::course_env(pool, pc.id)
            .await?
            .ok_or(Fallback::NOT_FOUND)?;
        course_inherited_bool(
            course_env.settings.as_deref(),
            &account_chain,
            "usage_rights_required",
            false,
        )
    } else if ctx.parent_account.is_some() {
        account_inherited_bool(&account_chain, "usage_rights_required", false)
    } else {
        false
    };

    let ctx_obj = json!({
        "asset_string": format!("group_{gid}"),
        "name": ctx.group.name,
        "usage_rights_required": usage_rights_required,
        "permissions": {
            "manage_files_add": ctx.can("manage_files_add"),
            "manage_files_edit": ctx.can("manage_files_edit"),
            "manage_files_delete": ctx.can("manage_files_delete"),
        },
        "file_menu_tools": [],
        "file_index_menu_tools": [],
        "root_folder_id": root_folder_id,
        "root_folder_right": root_folder_right,
    });
    let files_contexts = if files_v2 {
        if root_folder_right == Value::Bool(true) {
            vec![ctx_obj]
        } else {
            vec![]
        }
    } else {
        vec![ctx_obj]
    };

    let mut js_env = Map::new();
    js_env.insert("FILES_CONTEXTS".into(), Value::Array(files_contexts));
    js_env.insert("COURSE_ID".into(), json!(gid.to_string()));

    let fenv = Env {
        pool,
        registry: &req.ctx.app.flags,
        site_admin_id: Some(shell.site_admin),
        domain_root_account_id: Some(shell.root.id),
        local: req.ctx.app.test_mode,
    };
    insert_tutorial_js_env(&mut js_env, pool, &fenv, &shell, true, ctx.can("manage_content"))
        .await?;

    let mem_type = ctx.has_membership_row.then_some("GroupMembership");
    canvas_db::groups_collab_store::log_asset_access(
        pool,
        shell.user.id,
        "Group",
        gid,
        ctx.group.root_account_id,
        &format!("files:group_{gid}"),
        "files",
        "other",
        None,
        mem_type,
        now,
    )
    .await?;

    let page = ctx.page(Page {
        title: Some(crate::i18n::t(&shell.locale, "files.files_page_title", "Files", &[])),
        js_bundles: vec![if files_v2 { "files_v2" } else { "files" }],
        css_bundles: vec!["react_files"],
        env: js_env,
        body_classes: vec!["full-width", "padless-content"],
        crumbs: vec![],
        active_tab: Some("files".into()),
        context_in_env: true,
        content: String::new(),
        student_view_button: None,
        ..Page::default()
    });
    crate::page::render(&req, &shell, page).await
}

async fn files_create_success(
    State(app): State<AppState>,
    Path(raw_id): Path<String>,
    req: Request,
) -> Response {
    api::serve(app, req, |call| async move {
        let id = match verify_api_id(&raw_id)? {
            Ok(id) => id,
            Err(r) => return Ok(r),
        };
        let (att, cb, now) = match file_store::complete_upload_begin(&call, id).await?
        {
            file_store::CompleteUploadStep::Response(r) => return Ok(r),
            file_store::CompleteUploadStep::Ready { att, callback, now } => (att, callback, now),
        };
        let pool = call.ctx.app.db.default_pool();
        match cb {
            file_store::ContextCallback::None => {}
            file_store::ContextCallback::ContentMigration(mut cm) => {
                // `Canvas::Plugin.find(migration_type)`: none fails the migration
                let plugin = super::migrations::find_migration_plugin(cm.migration_type.as_deref().unwrap_or(""));
                canvas_db::migrations_rows::delete_migration_issues(pool, cm.id).await?;
                cm = canvas_db::migrations_rows::update_content_migration(
                    pool,
                    cm.id,
                    "pre_processed",
                    cm.migration_settings.as_deref(),
                    cm.started_at,
                    cm.finished_at,
                    cm.source_course_id,
                    Some(att.id),
                    cm.progress,
                    now,
                )
                .await?;
                let root_acc = if let Some(raid) = cm.root_account_id.filter(|&id| id > 0) {
                    canvas_db::migrations_rows::account_by_id(pool, raid).await?
                } else {
                    None
                };
                super::migrations::queue_migration(
                    pool,
                    now,
                    &mut cm,
                    plugin,
                    root_acc.as_ref().and_then(|a| a.settings.as_deref()),
                )
                .await?;
            }
            file_store::ContextCallback::SisBatch(batch) => {
                canvas_db::sis_jobs_rows::update_sis_batch(
                    pool,
                    &canvas_db::sis_jobs_rows::UpdateSisBatch {
                        id: batch.id,
                        attachment_id: Some(att.id),
                        workflow_state: "created",
                        options: batch.options.as_deref().unwrap_or(""),
                        batch_mode: batch.batch_mode,
                        batch_mode_term_id: batch.batch_mode_term_id,
                        diffing_data_set_identifier: batch.diffing_data_set_identifier.as_deref(),
                        diffing_remaster: batch.diffing_remaster,
                        change_threshold: batch.change_threshold,
                        now,
                    },
                )
                .await?;
                let delay_secs: f64 =
                    canvas_db::settings::get(pool, "sis_batch_process_start_delay")
                        .await?
                        .and_then(|s| s.trim().parse().ok())
                        .unwrap_or(0.0);
                let run_at = (delay_secs > 0.0)
                    .then(|| now + chrono::TimeDelta::milliseconds((delay_secs * 1000.0) as i64));
                let default_shard = canvas_db::default_shard_id(pool).await?;
                let shard_id = canvas_jobs::ruby::shard_id_from_default(default_shard);
                let mut conn = pool.acquire().await?;
                super::sis_jobs::sis_imports::enqueue_sis_batch_job(
                    &mut conn,
                    batch.account_id,
                    run_at,
                    shard_id,
                    now,
                )
                .await?;
            }
        }
        file_store::complete_upload_finish(call, att, now)
            .await
            .map_err(Fallback::after_write)
    })
    .await
}

async fn files_api_capture(State(app): State<AppState>, req: Request) -> Response {
    api::serve_json(app, req, |_call| async move {
        // InstFS is disabled in this setup, so `FilesController#api_capture` returns 404 empty.
        Ok(StatusCode::NOT_FOUND.into_empty())
    })
    .await
}

/// A raise in `FilesController` before `respond_to`: the HTML 500 page,
/// with the controller's `active_tab = "files"`.
fn files_raise(f: Fallback) -> Fallback {
    crate::after_write::note_error_at(ErrorAt { before_format: true, tab: Some("files"), ..ErrorAt::default() });
    f
}

async fn files_create_pending(State(app): State<AppState>, req: Request) -> Response {
    api::serve_json(app, req, |call| async move {
        if let Some(mut r) = require_user(&call)? {
            r.headers_mut().remove(header::WWW_AUTHENTICATE);
            return Ok(r);
        }
        let store = LocalStore::from_env(call.ctx.app.test_mode)?;
        let intent = call.params.get("attachment[intent]");
        let asset_string = call.params.get("attachment[asset_string]");
        // `params[:attachment][:context_code]`
        let attachment = match call.params.value("attachment") {
            Some(Param::Hash(h)) => h,
            None | Some(Param::Null) => return Err(files_raise(Fallback::nil_method("[]"))),
            // `String#[]`, `Array#[]` and `Integer#[]` take no symbol
            Some(Param::Str(_) | Param::List(_)) => {
                return Err(files_raise(Fallback::raised("TypeError", "no implicit conversion of Symbol into Integer".into())));
            }
            Some(Param::Num(n)) if !n.contains(['.', 'e', 'E']) => {
                return Err(files_raise(Fallback::raised("TypeError", "no implicit conversion of Symbol into Integer".into())));
            }
            Some(p) => return Err(files_raise(Fallback::no_method_on("[]", p))),
        };
        // `Context.normalize_asset_string`: `start_with?` on the code itself
        let code = match attachment.get("context_code") {
            None | Some(Param::Null) => return Err(files_raise(Fallback::nil_method("start_with?"))),
            Some(Param::Str(c)) => c.as_str(),
            Some(p) => return Err(files_raise(Fallback::no_method_on("start_with?", p))),
        };
        let code = match code.strip_prefix("course_syllabus_") {
            Some(rest) => format!("course_{rest}"),
            None => code.to_string(),
        };
        // `Context.find_by_asset_string`: nil for a malformed code or a missing row
        let code = code.split_once('_');
        let kind: Option<&'static str> = match code.map(|(p, _)| p) {
            Some("course") => Some("Course"),
            Some("group") => Some("Group"),
            Some("user") => Some("User"),
            Some("account") => Some("Account"),
            _ => None,
        };
        let found = match (kind, code.map(|(_, id)| id)) {
            (Some(k), Some(raw)) => match crate::api::find::find_id(raw).ok().flatten() {
                Some(id) => {
                    let pool = call.ctx.app.db.default_pool();
                    let exists = match k {
                        "Course" => fdb::find_course(pool, id).await?.is_some(),
                        "Group" => fdb::find_group(pool, id).await?.is_some(),
                        "User" => fdb::find_user(pool, id).await?.is_some(),
                        _ => fdb::find_account(pool, id).await?.is_some(),
                    };
                    exists.then_some((k, raw))
                }
                None => None,
            },
            _ => None,
        };
        // A nil context leaves the assignment lookup unscoped. For comments
        // and non-discussion submissions Rails then replaces that context.
        let assignment_course;
        let found = if found.is_none()
            && matches!(intent, Some("comment" | "submit"))
            && let Some(raw) = asset_string
            && let Some(a) = super::submissions::pending_assignment(&call, raw).await?
            && (intent == Some("comment") || a.submission_types.as_deref() != Some("discussion_topic"))
        {
            assignment_course = a.context_id.to_string();
            Some(("Course", assignment_course.as_str()))
        } else {
            found
        };
        let Some((kind, raw_cid)) = found else {
            // `authorized_upload?(nil, nil, intent)`
            return Err(files_raise(Fallback::nil_method(match intent {
                Some("attach_discussion_file") => "discussion_topics",
                Some("message") => "grants_any_right?",
                _ => "attachments",
            })));
        };
        let rctx = match resolve_context(&call, kind, raw_cid).await? {
            Ok(c) => c,
            Err(r) => return Ok(r),
        };
        // Map `attachment[*]` params to preflight's flat params
        let mut pairs = Vec::new();
        for (src, dst) in [
            ("attachment[filename]", "filename"),
            ("attachment[content_type]", "content_type"),
            ("attachment[size]", "size"),
            ("attachment[folder_id]", "parent_folder_id"),
            ("attachment[on_duplicate]", "on_duplicate"),
            ("no_redirect", "no_redirect"),
        ] {
            if let Some(v) = call.params.get(src) {
                pairs.push(format!("{dst}={}", form_pct(v)));
            }
        }
        for inc in call.params.array("success_include") {
            pairs.push(format!("success_include[]={}", form_pct(&inc)));
        }
        let preflight_params = Params::from_query(&pairs.join("&"));
        let viewer = viewer_id(&call);
        let pending_ctx = super::submissions::PendingContext {
            context_type: rctx.context_type,
            context_id: rctx.context_id,
            root_account_id: rctx.root_account_id,
            usage_rights_required: rctx.usage_rights_required,
        };
        let me = viewer.expect("require_user");
        let (check_quota, temporary) =
            match super::submissions::create_pending_intent(&call, &store, &pending_ctx, me, intent, asset_string, &preflight_params)
                .await?
            {
                super::submissions::Pending::Done(r) => return Ok(r),
                super::submissions::Pending::Upload { check_quota, temporary } => (check_quota, temporary),
            };
        let mut perm = FilePerm::load(&call, scope_for_ctx(&rctx)).await.map_err(Fallback::after_write)?;
        if !perm
            .ask(|p| p.file_context_grants(rctx.file_context(), viewer.map(UserId), "manage_files_add"))
            .await?
        {
            return Ok(unauthorized(&call));
        }

        let outcome = file_store::preflight(
            &call,
            &store,
            &PreflightOpts {
                context_type: rctx.context_type,
                context_id: rctx.context_id,
                root_account_id: rctx.root_account_id,
                user_id: viewer,
                default_folder_id: None,
                check_quota,
                temporary,
                file_param: None,
                usage_rights_required: rctx.usage_rights_required,
            },
            Some(&preflight_params),
        )
        .await.map_err(Fallback::after_write).map_err(Fallback::after_write)?;
        Ok(outcome.response)
    })
    .await
}

async fn files_public_url(
    State(app): State<AppState>,
    Path(raw_id): Path<String>,
    req: Request,
) -> Response {
    api::serve(app, req, move |call| files_public_url_inner(call, raw_id, true, false, true)).await
}

async fn web_files_public_url(
    State(app): State<AppState>,
    Path(raw_id): Path<String>,
    req: Request,
) -> Response {
    let xhr = crate::routes::inbox::is_xhr(&req);
    let wants_json = crate::routes::inbox::wants_json(&req);
    api::serve(app, req, move |call| files_public_url_inner(call, raw_id, false, xhr, wants_json)).await
}

/// `files#public_url`'s `RecordNotFound`: no context, the `files` tab.
fn public_url_nf() -> Fallback {
    Fallback::not_found_at(crate::page::error_pages::ErrorAt { tab: Some("files"), ..Default::default() })
}

async fn files_public_url_inner(call: Call, raw_id: String, is_api: bool, xhr: bool, wants_json: bool) -> Outcome {
    let id = parse_numeric_id(&raw_id)?;
    let pool = call.ctx.app.db.default_pool();
    let Some(att) = fdb::attachment_by_id(pool, id).await? else {
        return if is_api {
            Ok(call.error(ApiError::NotFound))
        } else {
            Err(public_url_nf())
        };
    };
    let viewer = viewer_id(&call);
    let domain_root = AccountId(call.ctx.domain_root_account.id);
    let now = call.ctx.clock.now_naive();

    let mut perm = if let Some(sub_raw) = call.params.get("submission_id").filter(|s| !s.is_empty()) {
        let sub_id = parse_numeric_id(sub_raw)?;
        let mut probe = Facts::default();
        let cw_scope = canvas_policy::coursework_facts::CourseworkScope {
            submissions: vec![sub_id],
            ..Default::default()
        };
        canvas_policy::coursework_facts::load(pool, &mut probe, &cw_scope).await?;
        let Some(sub) = probe.coursework.submissions.get(&sub_id) else {
            return if is_api {
                Ok(call.error(ApiError::NotFound))
            } else {
                Err(public_url_nf())
            };
        };
        if sub.workflow_state == "deleted" {
            return if is_api {
                Ok(call.error(ApiError::NotFound))
            } else {
                Err(public_url_nf())
            };
        }
        if !fdb::submission_includes_attachment(pool, sub_id, att.id).await? {
            return if is_api {
                Ok(unauthorized(&call))
            } else {
                web_refuse(&call, wants_json, ErrorAt { no_context: true, ..ErrorAt::default() })
            };
        }
        let mut perm = FilePerm::load(
            &call,
            FilesScope {
                attachments: vec![att.id],
                courses: vec![sub.course_id],
                users: vec![sub.user_id],
                ..FilesScope::default()
            },
        )
        .await?;
        canvas_policy::coursework_facts::load(pool, &mut perm.facts, &cw_scope).await?;
        let can_read_sub = perm
            .ask(|p| p.grants(&p.facts.coursework.submissions[&sub_id], viewer.map(UserId), "read"))
            .await?;
        if !can_read_sub {
            return if is_api {
                Ok(unauthorized(&call))
            } else {
                web_refuse(&call, wants_json, ErrorAt { no_context: true, ..ErrorAt::default() })
            };
        }
        perm
    } else {
        let mut perm = FilePerm::load(
            &call,
            FilesScope {
                attachments: vec![att.id],
                ..FilesScope::default()
            },
        )
        .await?;
        let allowed = check_attachment_access(
            pool,
            &mut perm,
            &att,
            viewer,
            call.params.get("verifier"),
            call.params.get("location"),
            "download",
            domain_root,
            now,
        )
        .await?;
        if !allowed {
            return if is_api {
                Ok(unauthorized(&call))
            } else {
                web_refuse_no_store(&call, wants_json, ErrorAt { no_context: true, ..ErrorAt::default() })
            };
        }
        perm
    };

    let url = public_download_url(&call, &mut perm, &att, viewer).await?;
    let mut res = call.json(json!({ "public_url": url }));
    if !is_api && !xhr {
        res.headers_mut()
            .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
        res.headers_mut()
            .insert(header::PRAGMA, HeaderValue::from_static("no-cache"));
    }
    Ok(res)
}

/// `Attachment#public_url` for a serializer that has already authorized
/// its parent resource. No download request or delegated viewer is involved.
pub(crate) async fn attachment_public_url(call: &Call, att: &AttachmentRow) -> Result<String, Fallback> {
    let mut scope = FilesScope::default();
    if let Some(root) = att.root_account_id {
        scope.accounts.push(AccountId(root));
    }
    let mut perm = FilePerm::load(call, scope).await?;
    public_download_url(call, &mut perm, att, None).await
}

/// `Attachment#public_url` on local storage: the context's download URL
/// with the file's verifier, on the default host.
async fn public_download_url(call: &Call, perm: &mut FilePerm<'_>, att: &AttachmentRow, user: Option<i64>) -> Result<String, Fallback> {
    let root_acc = AccountId(att.root_account_id.unwrap_or(call.ctx.domain_root_account.id));
    let verifier = if perm.ask(|p| p.feature_enabled(root_acc, "file_association_access")).await? {
        verifier::issue(perm, att.id, user).await?
    } else {
        att.uuid.clone().unwrap_or_default()
    };
    let prefix = match (att.context_type.as_deref(), att.context_id) {
        (Some("Course"), Some(cid)) => format!("/courses/{cid}"),
        (Some("Group"), Some(gid)) => format!("/groups/{gid}"),
        (Some("User"), Some(uid)) => format!("/users/{uid}"),
        (Some("Account"), Some(aid)) => format!("/accounts/{aid}"),
        (Some("AssessmentQuestion"), Some(id)) => format!("/assessment_questions/{id}"),
        _ => String::new(),
    };
    let scheme = if call.origin.starts_with("https://") { "https" } else { "http" };
    let host = default_canvas_host();
    Ok(format!("{scheme}://{host}{prefix}/files/{}/download?verifier={verifier}", att.id))
}

/// Attachment#grants_right? for polymorphic resources such as Progress.
pub(crate) async fn attachment_read(call: &Call, id: i64) -> Result<Option<bool>, Fallback> {
    let mut perm = FilePerm::load(
        call,
        FilesScope { attachments: vec![id], ..FilesScope::default() },
    ).await?;
    let viewer = viewer_id(call).map(UserId);
    perm.ask(|p| p.facts.files.attachments.get(&id).map(|att| p.grants(att, viewer, "read"))).await
}

async fn course_file_ref(
    State(app): State<AppState>,
    Path((cid, migration_id)): Path<(String, String)>,
    req: Request,
) -> Response {
    api::serve(app, req, |call| async move {
        let rctx = match resolve_context(&call, "Course", &cid).await? {
            Ok(c) => c,
            Err(r) => return Ok(r),
        };
        let pool = call.ctx.app.db.default_pool();
        let Some(att) =
            fdb::attachment_by_migration_id(pool, "Course", rctx.context_id, &migration_id).await?
        else {
            return Ok(call.error(ApiError::NotFound));
        };
        if !attachment_read(&call, att.id).await?.unwrap_or(false) {
            return Ok(unauthorized(&call));
        }
        render_single_attachment(&call, att.id, None, None, &[], false, false, None).await
    })
    .await
}

async fn files_reset_verifier(
    State(app): State<AppState>,
    Path(raw_id): Path<String>,
    req: Request,
) -> Response {
    api::serve_json(app, req, |call| async move {
        if let Some(r) = require_user(&call)? {
            return Ok(r);
        }
        let id = match verify_api_id(&raw_id)? {
            Ok(id) => id,
            Err(r) => return Ok(r),
        };
        let pool = call.ctx.app.db.default_pool();
        let Some(att) = fdb::attachment_by_id(pool, id).await? else {
            return Ok(call.error(ApiError::NotFound));
        };
        let viewer = viewer_id(&call);
        let domain_root = AccountId(call.ctx.domain_root_account.id);
        let ctx = FileContext::parse(att.context_type.as_deref(), att.context_id);
        let can_replace = match ctx {
            FileContext::User(uid) => match viewer {
                Some(v) => crate::auth::can_masquerade(&call.ctx, uid.0, v).await?,
                None => false,
            },
            FileContext::Course(_) | FileContext::Account(_) | FileContext::Group(_) => {
                let mut perm = FilePerm::load(
                    &call,
                    FilesScope {
                        attachments: vec![att.id],
                        ..FilesScope::default()
                    },
                )
                .await?;
                perm.ask(|p| {
                    let u = viewer.map(UserId);
                    p.file_context_grants_any(ctx, u, &["manage_files_edit", "manage_files_delete"])
                        && p.file_context_grants(FileContext::Account(domain_root), u, "become_user")
                })
                .await?
            }
            _ => false,
        };
        if !can_replace {
            return Ok(unauthorized(&call));
        }
        let new_uuid = file_store::generate_uuid();
        let now = call.ctx.clock.now_naive();
        fdb::update_attachment_uuid(pool, att.id, &new_uuid, now).await?;
        render_single_attachment(
            &call,
            att.id,
            call.params.get("verifier"),
            None,
            &[],
            true,
            false,
            None,
        )
        .await.map_err(Fallback::after_write)
    })
    .await
}

async fn files_icon_metadata(
    State(app): State<AppState>,
    Path(raw_id): Path<String>,
    req: Request,
) -> Response {
    api::serve(app, req, |call| async move {
        let id = match verify_api_id(&raw_id)? {
            Ok(id) => id,
            Err(r) => return Ok(r),
        };
        let store = LocalStore::from_env(call.ctx.app.test_mode)?;
        let pool = call.ctx.app.db.default_pool();
        let Some(mut att) = fdb::attachment_by_id(pool, id).await? else {
            return Ok(call.error(ApiError::NotFound));
        };
        if att.file_state.as_deref() == Some("deleted") && att.replacement_attachment_id.is_some() {
            if let (Some(ct), Some(cid)) = (att.context_type.as_deref(), att.context_id) {
                if let Some(rep) = fdb::attachment_or_replacement(pool, ct, cid, id).await? {
                    att = rep;
                }
            }
        }
        if att.file_state.as_deref() == Some("deleted") {
            return Ok(call.error(ApiError::NotFound));
        }
        let viewer = viewer_id(&call);
        let domain_root = AccountId(call.ctx.domain_root_account.id);
        let now = call.ctx.clock.now_naive();
        let mut perm = FilePerm::load(
            &call,
            FilesScope {
                attachments: vec![att.id],
                ..FilesScope::default()
            },
        )
        .await?;
        if !check_attachment_access(
            pool,
            &mut perm,
            &att,
            viewer,
            call.params.get("verifier"),
            call.params.get("location"),
            "download",
            domain_root,
            now,
        )
        .await?
        {
            return Ok(unauthorized(&call));
        }
        if att.category != "icon_maker_icons" {
            return Ok(call.error(ApiError::Json(
                StatusCode::BAD_REQUEST,
                json!({ "errors": [{ "message": "The requested attachment does not support viewing metadata." }] }),
            )));
        }
        // `@icon.open`: `File.open(attachment.full_filename, "rb")`
        let Some((path_id, fname)) = file_store::resolve_storage_location(pool, &att).await? else {
            return Err(Fallback::raised("TypeError", "no implicit conversion of nil into String".into()));
        };
        let bytes = store.read(path_id, &fname).map_err(|_| {
            let path = store.rails_full_filename(path_id, &fname);
            Fallback::raised("Errno::ENOENT", format!("No such file or directory @ rb_sysopen - {path}"))
        })?;
        let text = String::from_utf8_lossy(&bytes);
        if let (Some(start), Some(end)) = (text.find("<metadata>"), text.find("</metadata>")) {
            let inner = text[start + "<metadata>".len()..end].trim();
            if inner.is_empty() {
                return Ok(StatusCode::NO_CONTENT.into_empty());
            }
            // `{ name: }.merge(JSON.parse(metadata))`
            let parsed = match crate::api::json::ruby_parse(inner.as_bytes()) {
                Ok(Value::Object(m)) => m,
                Ok(v) => {
                    let what = crate::api::raised::implicit_name(&v);
                    return Err(Fallback::raised("TypeError", format!("no implicit conversion of {what} into Hash")));
                }
                Err(e) => return Err(Fallback::raised(e.class, e.message)),
            };
            let mut out = Map::new();
            out.insert("name".into(), att.display_name.clone().unwrap_or_default().into());
            for (k, v) in parsed {
                out.insert(k, v);
            }
            Ok(call.json(Value::Object(out)))
        } else {
            Ok(StatusCode::NO_CONTENT.into_empty())
        }
    })
    .await
}

// ===========================================================================
// 3. File Download (`GET /*/files/:file_id/download`)
// ===========================================================================

pub(super) fn apply_limited_cors(headers: &mut axum::http::HeaderMap, origin: Option<&HeaderValue>) {
    headers.insert(
        header::ACCESS_CONTROL_ALLOW_ORIGIN,
        origin.cloned().unwrap_or_else(|| HeaderValue::from_static("")),
    );
    headers.insert(
        header::ACCESS_CONTROL_ALLOW_CREDENTIALS,
        HeaderValue::from_static("true"),
    );
    headers.insert(
        header::ACCESS_CONTROL_ALLOW_METHODS,
        HeaderValue::from_static("GET, HEAD"),
    );
}

use crate::page::error_pages::ErrorAt as UnauthorizedPage;

fn unauthorized_page_marker(ctx: Option<(&'static str, i64)>) -> Response {
    marker(UnauthorizedPage { ctx, tab: Some("files"), robots_noindex: true, js_env_from_view: true, login_no_store: true, ..Default::default() })
}

/// [`unauthorized_page_marker`] for `folders#show` (no active tab).
fn folder_unauthorized_page_marker(ctx: Option<(&'static str, i64)>) -> Response {
    marker(UnauthorizedPage { ctx, tab: None, js_env_from_view: true, login_no_store: true, ..Default::default() })
}

/// [`unauthorized_page_marker`] for an action outside `files` that refuses
/// before any `js_env`: the page with active tab `tab`; the login redirect
/// keeps `no-store` when the controller set it.
/// The request must be a GET: rendering the page can still fall back, and
/// the body is gone by then.
pub(crate) fn unauthorized_page_marker_tab(
    ctx: Option<(&'static str, i64)>,
    tab: Option<&'static str>,
    login_no_store: bool,
) -> Response {
    marker(UnauthorizedPage { ctx, tab, js_env_from_view: true, login_no_store, ..Default::default() })
}

/// [`unauthorized_page_marker_tab`] whose page is cached as `no-cache`.
pub(crate) fn unauthorized_page_marker_no_cache(ctx: Option<(&'static str, i64)>) -> Response {
    marker(UnauthorizedPage { ctx, tab: None, js_env_from_view: true, login_no_store: false, page_no_cache: true, ..Default::default() })
}

fn marker(page: UnauthorizedPage) -> Response {
    let mut res = Response::new(axum::body::Body::empty());
    res.extensions_mut().insert(page);
    res
}

/// `api::serve` for a files action that can end in [`UnauthorizedPage`].
async fn serve_file<F, Fut>(app: AppState, req: Request, handler: F) -> Response
where
    F: FnOnce(Call) -> Fut + Send + 'static,
    Fut: std::future::Future<Output = Outcome> + Send,
{
    let (parts, body) = req.into_parts();
    let again = parts.clone();
    let res = api::serve(app.clone(), Request::from_parts(parts, body), handler).await;
    render_unauthorized_marker(app, again, res).await
}

/// Serves [`unauthorized_page_marker_tab`]'s page in place of `res`, if
/// `res` carries one; `again` is the request's head.
pub(crate) async fn render_unauthorized_marker(
    app: AppState,
    again: axum::http::request::Parts,
    res: Response,
) -> Response {
    if let Some(LockedDownload(ctx, id)) = res.extensions().get::<LockedDownload>().copied() {
        let headers = again.headers.clone();
        return crate::page::serve_error_page(app, again, axum::body::Bytes::new(), move |req| async move {
            show_html::locked_download(req, ctx, id, headers).await
        }).await;
    }
    if let Some(missing) = res.extensions().get::<MissingDownload>().cloned() {
        return missing_download_html(app, again, missing).await;
    }
    if let Some(BrokenLinkPage(ctx)) = res.extensions().get::<BrokenLinkPage>().copied() {
        return broken_link_html(app, again, ctx).await;
    }
    if let Some(deleted) = res.extensions().get::<DeletedDownload>().copied() {
        return deleted_download_html(app, again, deleted).await;
    }
    let Some(marked) = res.extensions().get::<UnauthorizedPage>().copied() else {
        return res;
    };
    let mut page = unauthorized_html(app, again, marked).await;
    // headers a before_action set (`open_limited_cors`) stay
    for (k, v) in res.headers() {
        if k.as_str().starts_with("access-control-") {
            page.headers_mut().insert(k.clone(), v.clone());
        }
    }
    if marked.robots_noindex && page.extensions().get::<crate::proxy::Proxied>().is_none() {
        page.headers_mut().insert(
            axum::http::header::HeaderName::from_static("x-robots-tag"),
            HeaderValue::from_static("noindex, nofollow"),
        );
    }
    page
}

#[derive(Clone, Copy)]
struct LockedDownload(Option<(&'static str, i64)>, i64);

#[derive(Clone)]
struct MissingDownload {
    ctx: Option<(&'static str, i64)>,
    attachment: i64,
    log_course_access: bool,
    message: String,
}

/// `show` rescues an exception from `send_attachment` inside the action,
/// keeping the cache headers and rendering the 404 template with status 400.
async fn missing_download_html(app: AppState, parts: axum::http::request::Parts, error: MissingDownload) -> Response {
    crate::page::serve_error_page(app, parts.clone(), axum::body::Bytes::new(), move |req| {
        missing_download_page(req, parts, error)
    }).await
}

async fn missing_download_page(
    mut req: crate::page::Req,
    parts: axum::http::request::Parts,
    error: MissingDownload,
) -> Result<Response, Fallback> {
    use crate::page::{self, error_pages, nav::Crumb};
    use canvas_core::yaml::Value as Y;
    req.ctx.localized = true;
    let pool = req.ctx.app.db.default_pool();
    let att = fdb::attachment_by_id(pool, error.attachment).await?.ok_or(Fallback::NOT_FOUND)?;
    let shell = error_pages::load_shell(&req).await?;
    let at = ErrorAt { ctx: error.ctx, student_view: true, ..Default::default() };
    let layout = error_pages::context_layout(&req, &shell, &parts.headers, at).await?;
    let mut p = page::Page {
        active_tab: Some("files".into()),
        js_env_from_view: true,
        ..Default::default()
    };
    if let Some((kind, id)) = error.ctx {
        let path = format!("/{}s/{id}/files", kind.to_ascii_lowercase());
        p.crumbs.push(Crumb::link(crate::i18n::t(&shell.locale, "crumbs.files", "Files", &[]), path));
    }
    if let Some(layout) = layout {
        p = layout(p);
    }
    let message = crate::i18n::t(&shell.locale, "files.errors.not_found",
        "It looks like something went wrong when this file was uploaded, and we can't find the actual file.  You may want to notify the owner of the file and have them re-upload it.", &[]);
    let mut res = error_pages::render_404_message_with(&req, &shell, &parts.headers, p, Some(&message)).await?;
    *res.status_mut() = StatusCode::BAD_REQUEST;
    res.headers_mut().insert("x-robots-tag", HeaderValue::from_static("noindex, nofollow"));
    res.headers_mut().remove(header::PRAGMA);
    file_store::set_cache_header(res.headers_mut(), &att, att.filename.as_deref().unwrap_or(""), req.ctx.clock.now_naive());
    finish_download(&req.ctx, &att, error.log_course_access).await.map_err(Fallback::after_write)?;
    let context = vec![(Y::Str("type".into()), Y::Str("FilesController".into()))];
    api::error_report::capture_with_context(&req.ctx, &parts, "FilesController", &error.message, context, vec![], None)
        .await.map_err(Fallback::after_write)?;
    Ok(res)
}

/// `files#show` downloading a deleted file ([`show_html::deleted_file_as`]).
#[derive(Clone, Copy)]
struct DeletedDownload {
    ctx: show_html::DeletedIn,
    att_id: i64,
    image_preview: bool,
}

async fn deleted_download_html(app: AppState, parts: axum::http::request::Parts, d: DeletedDownload) -> Response {
    let headers = parts.headers.clone();
    let json = crate::routes::inbox::wants_json(&Request::from_parts(parts.clone(), Body::empty()));
    // the deleted-file answers ignore the action's format: `{deleted: true}`
    // for JSON, otherwise a redirect or `404_message` with `formats: [:html]`
    crate::page::serve_error_page(app, parts, axum::body::Bytes::new(), move |mut req| async move {
        let pool = req.ctx.app.db.default_pool();
        let att = fdb::attachment_by_id(pool, d.att_id).await?.ok_or(Fallback::NOT_FOUND)?;
        show_html::deleted_file_as(&mut req, &headers, d.ctx, &att, json, d.image_preview).await
    })
    .await
}

/// `show_relative`'s `shared/errors/file_not_found` (400) in `@context`.
#[derive(Clone, Copy)]
struct BrokenLinkPage((&'static str, i64));

async fn broken_link_html(app: AppState, parts: axum::http::request::Parts, ctx: (&'static str, i64)) -> Response {
    let headers = parts.headers.clone();
    let req = Request::from_parts(parts, Body::empty());
    crate::page::serve(app, req, move |mut req| async move {
        req.ctx.localized = true;
        let shell = crate::page::error_pages::load_shell(&req).await?;
        let at = ErrorAt { ctx: Some(ctx), ..ErrorAt::default() };
        let layout = crate::page::error_pages::context_layout(&req, &shell, &headers, at).await?;
        let l = shell.locale.as_str();
        // `active_tab = "files"` runs first; the rescue's view sets js_env
        // after the head renders, so the head has no cookie-consent script.
        let mut p = crate::page::Page {
            active_tab: Some("files".into()),
            js_env_from_view: true,
            title: Some(crate::i18n::t(l, "shared.errors.file_not_found.title", "Broken Link Error", &[])),
            js_bundles: vec!["file_not_found"],
            css_bundles: vec!["unauthorized_message"],
            content: format!(
                "<div id=\"unauthorized_holder\">\n  <div id=\"unauthorized_message\">\n    <h2 class=\"ui-state-error\"> \n      {}\n    </h2>\n    <div id=\"sendMessageForm\"></div>\n  </div>\n</div>\n",
                crate::redirect::html_escape(&crate::i18n::t(
                    l,
                    "shared.errors.file_not_found.headings.unauthorized_action",
                    "Oops you’ve found a broken link!",
                    &[],
                )),
            ),
            ..Default::default()
        };
        if let Some(layout) = layout {
            p = layout(p);
        }
        let mut res = crate::page::render(&req, &shell, p).await?;
        *res.status_mut() = StatusCode::BAD_REQUEST;
        Ok(res)
    })
    .await
}

/// [`crate::page::error_pages::render_unauthorized`] for a GET, as a page.
async fn unauthorized_html(
    app: AppState,
    parts: axum::http::request::Parts,
    marked: UnauthorizedPage,
) -> Response {
    let headers = parts.headers.clone();
    let req = Request::from_parts(parts, axum::body::Body::empty());
    crate::page::serve(app, req, move |req| async move {
        crate::page::error_pages::render_unauthorized(req, &headers, marked).await
    })
    .await
}

/// The FilesController before_action also supplies CORS headers when
/// Attachment.find raises and the shared error handler renders the page.
async fn file_download_with_cors(
    app: AppState,
    req: Request,
    ctx_spec: Option<(&'static str, String)>,
    raw_id: String,
) -> Response {
    let fullpath = full_path_of(&req);
    let origin = req.headers().get(header::ORIGIN).cloned();
    let mut res = serve_file(app, req, move |call| file_download_action(call, ctx_spec, Some(raw_id), fullpath, None)).await;
    if res.extensions().get::<crate::proxy::Proxied>().is_none() {
        apply_limited_cors(res.headers_mut(), origin.as_ref());
    }
    res
}

async fn file_download(
    State(app): State<AppState>,
    Path(raw_id): Path<String>,
    req: Request,
) -> Response {
    file_download_with_cors(app, req, None, raw_id).await
}

/// `GET /files/:id` (`files#show`): `download` or `preview` sends the file
/// as `/files/:id/download` does; otherwise the HTML page.
async fn bare_file_show(State(app): State<AppState>, Path(raw_id): Path<String>, req: Request) -> Response {
    if inline_view::handles(&req) {
        return inline_view::dispatch(app, req, None, raw_id).await;
    }
    let origin = req.headers().get(header::ORIGIN).cloned();
    let headers = req.headers().clone();
    let mut res = crate::page::serve(app, req, move |r| show_html::bare_file_show_html(r, raw_id, headers)).await;
    // `open_limited_cors` runs before the action
    if res.extensions().get::<crate::proxy::Proxied>().is_none() {
        apply_limited_cors(res.headers_mut(), origin.as_ref());
    }
    res
}

async fn files_reorder(app: AppState, ctx_type: &'static str, cid: String, req: Request) -> Response {
    let wants_json = crate::routes::inbox::wants_json(&req);
    let xhr = crate::routes::inbox::is_xhr(&req);
    let (parts, body) = req.into_parts();
    let Ok(bytes) = axum::body::to_bytes(body, 1 << 20).await else {
        return axum::response::IntoResponse::into_response(StatusCode::PAYLOAD_TOO_LARGE);
    };
    let facts = crate::rescue::RequestFacts::with_body(&parts, &bytes);
    let kept = parts.clone();
    let req = Request::from_parts(parts, axum::body::Body::from(bytes));
    api::serve_json(app, req, move |call| fuc_tail::reorder(call, ctx_type, cid, wants_json, xhr, kept, facts)).await
}
async fn course_files_reorder(State(app): State<AppState>, Path(cid): Path<String>, req: Request) -> Response {
    files_reorder(app, "Course", cid, req).await
}
async fn group_files_reorder(State(app): State<AppState>, Path(cid): Path<String>, req: Request) -> Response {
    files_reorder(app, "Group", cid, req).await
}
async fn user_files_reorder(State(app): State<AppState>, Path(cid): Path<String>, req: Request) -> Response {
    files_reorder(app, "User", cid, req).await
}
async fn account_files_reorder(State(app): State<AppState>, Path(cid): Path<String>, req: Request) -> Response {
    files_reorder(app, "Account", cid, req).await
}

async fn course_file_download(
    State(app): State<AppState>,
    Path((cid, fid)): Path<(String, String)>,
    req: Request,
) -> Response {
    file_download_with_cors(app, req, Some(("Course", cid)), fid).await
}

async fn group_file_download(
    State(app): State<AppState>,
    Path((gid, fid)): Path<(String, String)>,
    req: Request,
) -> Response {
    file_download_with_cors(app, req, Some(("Group", gid)), fid).await
}

async fn account_file_download(
    State(app): State<AppState>,
    Path((aid, fid)): Path<(String, String)>,
    req: Request,
) -> Response {
    file_download_with_cors(app, req, Some(("Account", aid)), fid).await
}

async fn user_file_download(
    State(app): State<AppState>,
    Path((uid, fid)): Path<(String, String)>,
    req: Request,
) -> Response {
    file_download_with_cors(app, req, Some(("User", uid)), fid).await
}

/// `request.fullpath`.
fn full_path_of(req: &Request) -> String {
    req.uri().path_and_query().map(|p| p.as_str().to_string()).unwrap_or_default()
}

/// `GET /courses/:course_id/files/:file_id/*file_path` (`files#show_relative`).
async fn course_file_show_relative(
    State(app): State<AppState>,
    Path((cid, fid, file_path)): Path<(String, String, String)>,
    req: Request,
) -> Response {
    let fullpath = full_path_of(&req);
    serve_file(app, req, move |call| file_download_action(call, Some(("Course", cid)), Some(fid), fullpath, Some(file_path))).await
}

/// `GET /courses/:course_id/file_contents/*file_path` (`files#show_relative`).
async fn course_file_contents(
    State(app): State<AppState>,
    Path((cid, file_path)): Path<(String, String)>,
    req: Request,
) -> Response {
    let fullpath = full_path_of(&req);
    serve_file(app, req, move |call| file_download_action(call, Some(("Course", cid)), None, fullpath, Some(file_path))).await
}

/// `GET /groups/:group_id/files/:file_id/*file_path` (`files#show_relative`).
async fn group_file_show_relative(
    State(app): State<AppState>,
    Path((gid, fid, file_path)): Path<(String, String, String)>,
    req: Request,
) -> Response {
    let fullpath = full_path_of(&req);
    serve_file(app, req, move |call| file_download_action(call, Some(("Group", gid)), Some(fid), fullpath, Some(file_path))).await
}

/// `GET /groups/:group_id/file_contents/*file_path` (`files#show_relative`).
async fn group_file_contents(
    State(app): State<AppState>,
    Path((gid, file_path)): Path<(String, String)>,
    req: Request,
) -> Response {
    let fullpath = full_path_of(&req);
    serve_file(app, req, move |call| file_download_action(call, Some(("Group", gid)), None, fullpath, Some(file_path))).await
}

/// `GET /accounts/:account_id/files/:file_id/*file_path` (`files#show_relative`).
async fn account_file_show_relative(
    State(app): State<AppState>,
    Path((aid, fid, file_path)): Path<(String, String, String)>,
    req: Request,
) -> Response {
    let fullpath = full_path_of(&req);
    serve_file(app, req, move |call| file_download_action(call, Some(("Account", aid)), Some(fid), fullpath, Some(file_path))).await
}

/// `GET /accounts/:account_id/file_contents/*file_path` (`files#show_relative`).
async fn account_file_contents(
    State(app): State<AppState>,
    Path((aid, file_path)): Path<(String, String)>,
    req: Request,
) -> Response {
    let fullpath = full_path_of(&req);
    serve_file(app, req, move |call| file_download_action(call, Some(("Account", aid)), None, fullpath, Some(file_path))).await
}

/// `GET /users/:user_id/files/:file_id/*file_path` (`files#show_relative`).
async fn user_file_show_relative(
    State(app): State<AppState>,
    Path((uid, fid, file_path)): Path<(String, String, String)>,
    req: Request,
) -> Response {
    let fullpath = full_path_of(&req);
    serve_file(app, req, move |call| file_download_action(call, Some(("User", uid)), Some(fid), fullpath, Some(file_path))).await
}

async fn file_download_action(
    call: Call,
    ctx_spec: Option<(&'static str, String)>,
    raw_id: Option<String>,
    fullpath: String,
    file_path: Option<String>,
) -> Outcome {
    let store = LocalStore::from_env(call.ctx.app.test_mode)?;
    let pool = call.ctx.app.db.default_pool();

    // `params[:preview]`, or the `preview` route's `:preview => "1"` default
    let preview_param = call.params.get("preview").is_some_and(|s| !s.is_empty())
        || (file_path.is_none() && fullpath.split('?').next().is_some_and(|p| p.ends_with("/preview")));
    let mut ctx_kind = ctx_spec.as_ref().map(|(k, _)| *k);
    let mut ctx_spec_parsed: Option<(&'static str, i64)> = None;
    let att = match ctx_spec {
        Some(("AssessmentQuestion", cid)) => {
            let qid = parse_numeric_id(&cid)?;
            ctx_spec_parsed = Some(("AssessmentQuestion", qid));
            let id = parse_numeric_id(raw_id.as_deref().ok_or(Fallback::NOT_FOUND)?)?;
            let file = if call.ctx.login.is_none() {
                fdb::attachment_by_id(pool, id).await?
            } else {
                fdb::attachment_or_replacement(pool, "AssessmentQuestion", qid, id).await?
            };
            match file {
                Some(a) => a,
                None => {
                    return Err(Fallback::not_found_at(crate::page::error_pages::ErrorAt {
                        ctx: None,
                        no_context: true,
                        tab: Some("files"),
                        robots_noindex: true,
                        ..Default::default()
                    }));
                }
            }
        }
        // `@context` nil (no `get_context` branch matched): `Attachment.find`
        Some(("Nil", _)) => {
            let id = parse_numeric_id(raw_id.as_deref().ok_or(Fallback::NOT_FOUND)?)?;
            fdb::attachment_by_id(pool, id).await?.ok_or_else(|| {
                Fallback::not_found_at(crate::page::error_pages::ErrorAt {
                    no_context: true,
                    tab: Some("files"),
                    robots_noindex: true,
                    ..Default::default()
                })
            })?
        }
        Some((kind, cid)) => {
            let rctx = match resolve_context(&call, kind, &cid).await? {
                Ok(c) => c,
                Err(_) => {
                    // `get_context(user_scope: merged_user_scope)` also finds a
                    // merged user: `context_for_file_after_user_merge`, then a
                    // read check that refuses after `log_asset_access`
                    let merged = match (kind, api::find::find_id(&cid)?) {
                        ("User", Some(uid)) => fdb::merged_user_exists(pool, uid).await?,
                        _ => false,
                    };
                    if merged {
                        let uid = parse_numeric_id(&cid)?;
                        let owner = match raw_id.as_deref().and_then(api::find::where_id) {
                            Some(id) => fdb::user_after_merge_for_file(pool, uid, id).await?.unwrap_or(uid),
                            None => uid,
                        };
                        ResolvedContext {
                            context_type: "User", context_id: owner, root_account_id: 0, usage_rights_required: false,
                        }
                    } else {
                    // `RecordNotFound` with `@context` nil, after the robots header
                    return Err(Fallback::not_found_at(crate::page::error_pages::ErrorAt {
                        no_context: true,
                        tab: Some("files"),
                        robots_noindex: true,
                        ..Default::default()
                    }));
                    }
                }
            };
            ctx_spec_parsed = Some((kind, rctx.context_id));
            if let Some(path) = &file_path {
                // `show_relative`: try file_id first when it matches the path, else path lookup
                let mut found: Option<AttachmentRow> = None;
                if let Some(rid) = raw_id.as_deref() {
                    if let Ok(id) = parse_numeric_id(rid) {
                        if let Some(named) = fdb::attachment_by_id(pool, id).await?.filter(|a| {
                            a.context_type.as_deref() == Some(rctx.context_type)
                                && a.context_id == Some(rctx.context_id)
                        }) {
                            if safe_domain::matches_path(pool, &named, path).await? {
                                found = Some(named);
                            }
                        }
                    }
                }
                if found.is_none() {
                    if let Some(att_id) = w16_routes::find_attachment_in_context_with_path(
                        pool,
                        rctx.context_type,
                        rctx.context_id,
                        path,
                    )
                    .await?
                    {
                        found = fdb::attachment_by_id(pool, att_id).await?;
                    }
                }
                match found {
                    Some(a) => a,
                    None => {
                        // `authorized_action(@context, @current_user, :read)` before the
                        // `file_not_found` page
                        let scope = scope_for_ctx(&rctx);
                        let target = rctx.file_context();
                        let viewer = viewer_id(&call);
                        let mut scope = scope;
                        scope.users.extend(viewer.map(UserId));
                        let mut perm = FilePerm::load(&call, scope).await?;
                        if perm.ask(|p| p.file_context_grants(target, viewer.map(UserId), "read")).await? {
                            // `render "shared/errors/file_not_found", status: :bad_request`
                            let mut res = Response::new(Body::empty());
                            res.extensions_mut().insert(BrokenLinkPage((rctx.context_type, rctx.context_id)));
                            return Ok(res);
                        }
                        // `show_relative` refuses before `show` sets the robots header
                        return Ok(marker(UnauthorizedPage {
                            ctx: ctx_spec_parsed,
                            tab: Some("files"),
                            js_env_from_view: true,
                            login_no_store: true,
                            ..Default::default()
                        }));
                    }
                }
            } else {
                let id = api::find::find_id(raw_id.as_deref().unwrap_or_default())?.ok_or_else(|| {
                    Fallback::not_found_at(crate::page::error_pages::ErrorAt {
                        ctx: ctx_spec_parsed,
                        tab: Some("files"),
                        robots_noindex: true,
                        student_view: true,
                        ..Default::default()
                    })
                })?;
                let viewer = viewer_id(&call);
                // `if @context.nil? || @current_user.nil? || @context == @current_user`
                if viewer.is_none() || (rctx.context_type == "User" && viewer == Some(rctx.context_id)) {
                    match fdb::attachment_by_id(pool, id).await? {
                        Some(a) => {
                            let keep_ctx = (rctx.context_type == "User" && viewer == Some(rctx.context_id))
                                || (a.context_type.as_deref() == Some(rctx.context_type)
                                    && a.context_id == Some(rctx.context_id));
                            if !keep_ctx {
                                ctx_spec_parsed = None;
                                ctx_kind = None;
                            }
                            a
                        }
                        None => {
                            return Err(Fallback::not_found_at(crate::page::error_pages::ErrorAt {
                                ctx: ctx_spec_parsed,
                                tab: Some("files"),
                                robots_noindex: true,
                                student_view: true,
                                ..Default::default()
                            }));
                        }
                    }
                } else {
                    match fdb::attachment_or_replacement(pool, rctx.context_type, rctx.context_id, id)
                        .await?
                    {
                        Some(a) => a,
                        // `attachment_or_replacement` raises RecordNotFound in the context
                        None => {
                            return Err(Fallback::not_found_at(crate::page::error_pages::ErrorAt {
                                ctx: ctx_spec_parsed,
                                tab: Some("files"),
                                robots_noindex: true,
                                student_view: true,
                                ..Default::default()
                            }));
                        }
                    }
                }
            }
        }
        None => {
            let id = parse_numeric_id(raw_id.as_deref().ok_or(Fallback::NOT_FOUND)?)?;
            match fdb::attachment_by_id(pool, id).await? {
                Some(a) => a,
                // `Attachment.find` raises RecordNotFound, the viewer as `@context`
                None => {
                    return Err(Fallback::not_found_at(crate::page::error_pages::ErrorAt {
                        ctx: viewer_id(&call).map(|me| ("User", me)),
                        tab: Some("files"),
                        robots_noindex: true,
                        ..Default::default()
                    }));
                }
            }
        }
    };

    let grant = safe_domain::grant(&call, att.id).await?;
    if let Some(url) = &grant.redirect {
        let mut res = crate::redirect::found(url);
        if let Some(cookie) = grant.cookie {
            res.headers_mut().append(header::SET_COOKIE, cookie);
        }
        return Ok(res);
    }
    if att.file_state.as_deref() == Some("deleted") {
        // `@attachment.deleted? && !jwt_resource_match(@attachment)`
        use show_html::DeletedIn;
        let me = viewer_id(&call);
        let ctx = match ctx_spec_parsed {
            Some(("Course", id)) => DeletedIn::Course(id),
            Some(("Group", id)) => DeletedIn::Group(id),
            Some(("Account", id)) => DeletedIn::Account(id),
            Some(("User", id)) => DeletedIn::User(id),
            Some((_, id)) => DeletedIn::Question(id),
            None if ctx_kind == Some("Nil") => DeletedIn::Nothing,
            // bare `/files/:id`: `get_context` makes the viewer the context
            None => me.map_or(DeletedIn::Nothing, DeletedIn::User),
        };
        let image_preview = preview_param
            && canvas_serializers::attachment::mime_class(att.content_type.as_deref()) == "image";
        let mut res = Response::new(Body::empty());
        res.extensions_mut().insert(DeletedDownload { ctx, att_id: att.id, image_preview });
        return Ok(res);
    }

    let viewer = viewer_id(&call);
    let domain_root = AccountId(call.ctx.domain_root_account.id);
    let now = call.ctx.clock.now_naive();
    let mut perm = grant.permissions(&call, att.id).await?;
    let files_domain = perm
        .facts
        .accounts
        .get(&domain_root)
        .and_then(|a| a.settings.str("files_domain"))
        .map(str::to_string);

    let can_read = grant.read || check_attachment_access(
        pool,
        &mut perm,
        &att,
        viewer.or(grant.user),
        call.params.get("verifier"),
        call.params.get("location"),
        "read",
        domain_root,
        now,
    )
    .await?;
    if !can_read {
        return Ok(unauthorized_page_marker(ctx_spec_parsed));
    }
    let can_download = grant.download || check_attachment_access(
        pool,
        &mut perm,
        &att,
        viewer.or(grant.user),
        call.params.get("verifier"),
        call.params.get("location"),
        "download",
        domain_root,
        now,
    )
    .await?;
    if !can_download {
        let mut res = Response::new(Body::empty());
        res.extensions_mut().insert(LockedDownload(ctx_spec_parsed, att.id));
        return Ok(res);
    }

    // `FilesController#send_attachment` inline vs attachment logic
    let download_frd = call.params.get("download_frd").is_some_and(|s| !s.is_empty());
    let ct = att.content_type.as_deref().unwrap_or("");
    let fname = att.filename.as_deref().unwrap_or("");
    let inline_content = ct.starts_with("text")
        || fname.ends_with(".html")
        || fname.ends_with(".htm")
        || fname.ends_with(".swf");
    let inline = if call.params.get("inline").is_some_and(|s| !s.is_empty())
        && !download_frd
        && (ct.starts_with("text")
            || matches!(
                canvas_serializers::attachment::mime_class(Some(ct)),
                "text" | "html" | "code" | "image"
            ))
    {
        true
    } else if inline_content && !download_frd && ctx_kind != Some("AssessmentQuestion") {
        if file_path.is_none() && call.params.has("wrap") {
            let target = match ctx_spec_parsed {
                Some(("Course", cid)) => format!("{}/courses/{cid}/files/{}", call.origin, att.id),
                Some(("Group", gid)) => format!("{}/groups/{gid}/files/{}", call.origin, att.id),
                Some(("User", uid)) => format!("{}/users/{uid}/files/{}", call.origin, att.id),
                Some(("Account", aid)) => format!("{}/accounts/{aid}/files/{}", call.origin, att.id),
                _ => format!("{}/files/{}", call.origin, att.id),
            };
            let mut res = crate::redirect::found(&target);
            let h = res.headers_mut();
            h.insert(
                axum::http::header::HeaderName::from_static("x-robots-tag"),
                HeaderValue::from_static("noindex, nofollow"),
            );
            h.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
            h.insert(header::PRAGMA, HeaderValue::from_static("no-cache"));
            return Ok(res);
        }
        true
    } else {
        false
    };

    let is_preview = preview_param;
    let log_course_access = !is_preview
        && viewer.is_some()
        && matches!(ctx_spec_parsed, Some(("Course", _)))
        && att.context_type.as_deref() == Some("Course");
    // `render_or_redirect_to_stored_file`: build the response before any DB write
    // so no fallback can follow `asset_user_accesses` logging.
    let manifest = if !inline {
        kaltura::manifest_download(&call, &store, &att).await?
    } else { None };
    let mut res = if let Some(url) = manifest {
        crate::redirect::found(&url)
    } else if let Some(host) = safe_domain::safer_domain(&call, files_domain.as_deref())? {
        let relative = match (att.context_type.as_deref(), att.context_id, ctx_kind) {
            (Some("Course"), Some(id), Some("Course")) => Some(("courses", id)),
            (Some("Group"), Some(id), Some("Group")) => Some(("groups", id)),
            (Some("Account"), Some(id), Some("Account")) => Some(("accounts", id)),
            (Some("User"), Some(id), Some("User")) => Some(("users", id)),
            (Some("User"), Some(id), None) if viewer == Some(id) => Some(("users", id)),
            _ => None,
        };
        let url = safe_domain::safe_domain_file_url(
            &call,
            safe_domain::SafeUrl {
                att: &att,
                permission: Some(&["read", "download"]),
                fallback: None,
                download: !inline,
                return_url: None,
                relative,
                fullpath: &fullpath,
                host: &host,
                include_verifier: true,
            },
        )
        .await?;
        let mut res = crate::redirect::found(&url);
        res.headers_mut().insert(
            axum::http::header::HeaderName::from_static("x-robots-tag"),
            HeaderValue::from_static("noindex, nofollow"),
        );
        // write-safety: a response header, not a row
        if att.instfs_uuid.is_none() {
            file_store::set_cache_header(res.headers_mut(), &att, att.filename.as_deref().unwrap_or(""), now);
        } else {
            res.headers_mut().insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
            res.headers_mut().insert(header::PRAGMA, HeaderValue::from_static("no-cache"));
        }
        res
    } else if let Some(instfs_uuid) = att.instfs_uuid.as_deref() {
        let url = safe_domain::instfs_authenticated_url(
            &call,
            &att,
            instfs_uuid,
            safe_domain::InstFsRequest::File { download: !inline },
            &fullpath,
            Some(&grant),
        )
        .await?;
        let mut res = crate::redirect::found(&url);
        let h = res.headers_mut();
        h.insert(
            axum::http::header::HeaderName::from_static("x-robots-tag"),
            HeaderValue::from_static("noindex, nofollow"),
        );
        h.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
        h.insert(header::PRAGMA, HeaderValue::from_static("no-cache"));
        res
    } else {
        file_store::send_file_with_rescue(pool, &store, &att, inline, now, |_, message| {
            let mut res = Response::new(Body::empty());
            res.extensions_mut().insert(MissingDownload { ctx: ctx_spec_parsed, attachment: att.id, log_course_access, message });
            Ok(res)
        }).await?
    };

    // The rescue page can still fail to load. Finish its writes there,
    // after rendering, so a retry cannot log access or enqueue work twice.
    if res.extensions().get::<MissingDownload>().is_none() {
        finish_download(&call.ctx, &att, log_course_access).await.map_err(Fallback::after_write)?;
    }
    if let Some(cookie) = grant.cookie {
        res.headers_mut().append(header::SET_COOKIE, cookie);
    }
    Ok(res)
}

async fn finish_download(ctx: &crate::ctx::Ctx, att: &fdb::AttachmentRow, log_access: bool) -> Result<(), Fallback> {
    show_html::ensure_media_object(ctx, att).await.map_err(Fallback::after_write)?;
    if log_access {
        show_html::log_course_attachment_access(ctx, att).await.map_err(Fallback::after_write)?;
    }
    Ok(())
}

async fn course_file_preview(
    State(app): State<AppState>,
    Path((cid, fid)): Path<(String, String)>,
    req: Request,
) -> Response {
    let headers = req.headers().clone();
    crate::page::serve(app, req, move |r| file_preview_page(r, "Course", cid, fid, headers)).await
}

async fn user_file_preview(
    State(app): State<AppState>,
    Path((uid, fid)): Path<(String, String)>,
    req: Request,
) -> Response {
    let headers = req.headers().clone();
    crate::page::serve(app, req, move |r| file_preview_page(r, "User", uid, fid, headers)).await
}

/// What `FilePreviewsController#show` renders.
enum Preview {
    /// `shared/errors/404_message`: no such file in the context.
    NotFound(ResolvedContext),
    /// `file_previews/unauthorized_preview`: no `:read`.
    Unauthorized(ResolvedContext),
    /// `file_previews/lock_explanation`: `:read` but no `:download`.
    Locked { att: AttachmentRow, rctx: ResolvedContext, msg: PreviewLock },
    /// `file_previews/media_preview`.
    Media { att: AttachmentRow, rctx: ResolvedContext, user: Option<i64> },
    /// `file_previews/no_preview`, after the module read.
    NoPreview { att: AttachmentRow, rctx: ResolvedContext },
    /// A redirect or `img_preview`, its writes done.
    Done(Response),
}

/// The lock `lock_explanation` explains.
enum PreviewLock {
    /// `@file.folder.locked?`: the folder's name.
    Folder(String),
    /// `@file.locked_for?(@current_user)`, if it gave a hash.
    Item(Option<canvas_policy::files_facts::AttachmentLock>),
}

/// `FilePreviewsController#show` up to the file's type: the file in its
/// context, and the read and download rights.
async fn preview_checks<'a>(
    call: &'a Call,
    kind: &'static str,
    raw_cid: &str,
    raw_id: &str,
) -> Result<Result<(AttachmentRow, ResolvedContext, Option<i64>, FilePerm<'a>), Preview>, Fallback> {
    // FilePreviews allows JWT and OAuth login in load_user. Only
    // FilesController sets @access_verifier from sf_verifier.
    let user_id = call.ctx.login.as_ref().map(|l| l.user.id);
    let pool = call.ctx.app.db.default_pool();
    let id = parse_numeric_id(raw_id)?;
    // `get_context`'s `api_find` raises `RecordNotFound`
    let rctx = resolve_context(call, kind, raw_cid).await?.map_err(|_| Fallback::NOT_FOUND)?;
    // `@context.attachments.not_deleted.find_by(id:)`
    let att = match fdb::attachment_by_id(pool, id).await? {
        Some(a)
            if a.context_type.as_deref() == Some(rctx.context_type)
                && a.context_id == Some(rctx.context_id)
                && a.file_state.as_deref() != Some("deleted") =>
        {
            a
        }
        _ => return Ok(Err(Preview::NotFound(rctx))),
    };
    let domain_root = AccountId(call.ctx.domain_root_account.id);
    let now = call.ctx.clock.now_naive();
    let mut perm = FilePerm::load(
        call,
        FilesScope {
            attachments: vec![att.id],
            ..FilesScope::default()
        },
    )
    .await?;
    for access in ["read", "download"] {
        let ok = check_attachment_access(
            pool,
            &mut perm,
            &att,
            user_id,
            call.params.get("verifier"),
            call.params.get("location"),
            access,
            domain_root,
            now,
        )
        .await?;
        if ok {
            continue;
        }
        if access == "read" {
            return Ok(Err(Preview::Unauthorized(rctx)));
        }
        // `@lock_info = @file.locked_for?(@current_user)`; the view checks the folder first
        let folder_locked = match att.folder_id {
            Some(fid) => perm.ask(|p| p.facts.files.folders.get(&fid).is_some_and(|f| p.folder_locked(f))).await?,
            None => false,
        };
        let msg = if folder_locked {
            let fid = att.folder_id.unwrap_or_default();
            PreviewLock::Folder(fdb::folder_by_id(pool, fid).await?.and_then(|f| f.name).unwrap_or_default())
        } else {
            let me = user_id.map(UserId);
            let lock = perm
                .ask(|p| p.facts.files.attachments.get(&att.id).and_then(|pa| p.attachment_locked_for(pa, me, false)))
                .await?;
            PreviewLock::Item(lock)
        };
        return Ok(Err(Preview::Locked { att, rctx, msg }));
    }
    Ok(Ok((att, rctx, user_id, perm)))
}

/// `log_asset_access(@file, "files", "files")`, logged by `log_participation`.
async fn log_preview_access(
    ctx: &crate::ctx::Ctx,
    kind: &str,
    rctx: &ResolvedContext,
    att: &AttachmentRow,
    user_id: i64,
) -> Result<(), Fallback> {
    let pool = ctx.app.db.default_pool();
    let membership = match (kind, &ctx.context_enrollment) {
        ("Course", Some(e)) => fdb::enrollment_type(pool, e.id).await?,
        ("User", _) if rctx.context_id == user_id => Some("User".to_string()),
        _ => None,
    };
    canvas_db::users_file_access::log_file_access(pool, user_id, att, membership.as_deref(), ctx.clock.now_naive()).await?;
    Ok(())
}

/// `@file.context_module_action(@current_user, :read)`.
async fn preview_module_read(ctx: &crate::ctx::Ctx, att: &AttachmentRow, user_id: Option<i64>) -> Result<(), Fallback> {
    let pool = ctx.app.db.default_pool();
    if let (Some(uid), Some(cid)) = (user_id, att.context_id.filter(|_| att.context_type.as_deref() == Some("Course")))
        && fdb::attachment_has_module_tags(pool, att.id).await?
    {
        crate::routes::discussions::module_action::context_module_action(
            ctx,
            cid,
            uid,
            &[("Attachment", att.id)],
            crate::routes::discussions::module_action::ModuleAction::Read,
        )
        .await?;
    }
    Ok(())
}

/// `FilePreviewsController#show`. The checks run on a [`Call`]; the pages
/// it renders (`layout: false` views of `_head` and `_foot`) on the
/// [`crate::page::Req`].
async fn file_preview_page(
    req: crate::page::Req,
    kind: &'static str,
    raw_cid: String,
    raw_id: String,
    headers: axum::http::HeaderMap,
) -> Result<Response, Fallback> {
    use crate::page::{self, Page, Req};
    let Req { ctx, params, host, scheme, path, fullpath, accept_language, user_agent, test_host, cdn_host, html_format } = req;
    let call = Call { origin: format!("{scheme}://{host}"), ctx, params, enc: api::Encoding::default() };
    let preview = file_preview_action(&call, kind, &raw_cid, &raw_id).await;
    let Call { ctx, params, .. } = call;
    let mut req = Req { ctx, params, host, scheme, path, fullpath, accept_language, user_agent, test_host, cdn_host, html_format };
    req.ctx.localized = true;
    let preview = match preview? {
        Preview::Done(res) => return Ok(res),
        p => p,
    };
    let shell = load_preview_shell(&req).await?;
    let l = shell.locale.as_str();
    const PLAIN_BODY: &str = "<body style=\"margin:0; padding: 0; background: transparent;\">";
    let mut js_bundles = vec![];
    let (rctx, body, content, status, module_read) = match preview {
        Preview::Done(res) => return Ok(res),
        Preview::Media { att, rctx, user } => return media_preview_page(req, shell, kind, att, rctx, user).await,
        Preview::NotFound(rctx) => {
            // the action never calls `js_env`
            let p = Page { css_bundles: vec!["react_files"], no_headers: true, js_env_from_view: true, ..Page::default() };
            let mut p = preview_context_page(&req, &shell, kind, &rctx, p).await?;
            // `@show_left_side = false`
            p.tabs = None;
            return crate::page::error_pages::render_404_message(&req, &shell, &headers, p).await;
        }
        Preview::Unauthorized(rctx) => {
            let content = format!(
                "  <div id=\"content\" class=\"file_preview_container\" style=\"{PREVIEW_BOX}\">\n    <img class=\"ic-Error-img\" role=\"presentation\" alt=\"\" aria-hidden=\"true\" src=\"/images/401_permissions.svg\">\n    <h2>{}</h2>\n    <div>{}</div>\n  </div>",
                h(&crate::i18n::t_inferred(l, "Access Denied", &[])),
                h(&crate::i18n::t_inferred(l, "You don't have access to view this resource.", &[])),
            );
            (rctx, PLAIN_BODY, content, Some(StatusCode::UNAUTHORIZED), None)
        }
        Preview::Locked { att, rctx, msg } => {
            let text = match msg {
                PreviewLock::Folder(folder) => h(&crate::i18n::t(
                    l,
                    "file_previews.lock_explanation.messages.folder_locked",
                    "The folder \"%{folder},\" which includes this file, has been locked.",
                    &[("folder", &folder)],
                )),
                PreviewLock::Item(None) => {
                    h(&crate::i18n::t(l, "file_previews.lock_explanation.messages.file_locked", "This file has not been unlocked yet.", &[]))
                }
                PreviewLock::Item(Some(lock)) => {
                    let now = req.ctx.clock.now_naive();
                    let (info, module) = show_html::lock_info(att.id, &lock, now);
                    let course = (kind == "Course").then_some(rctx.context_id);
                    let module = module.filter(|_| info.unlock_at.is_none());
                    if module.as_ref().is_some_and(|m| m != "unpublished") && course.is_some() {
                        // `lock_explanation` adds `js_bundle :prerequisites_lookup`
                        js_bundles.push("prerequisites_lookup");
                    }
                    let zone = shell.zone()?;
                    let text = canvas_serializers::locked_for::in_zone(crate::time_parse::to_local(&zone), || {
                        canvas_serializers::locked_for::lock_explanation(&info, "file", course, &shell.base_url, now)
                    })
                    .map_err(|e| crate::page::error_pages::rust_bug(e.0.into()))?;
                    // only the module explanation is html_safe
                    if module.is_some() { text } else { h(&text) }
                }
            };
            let content = format!(
                "<div id=\"content\" class=\"file_preview_container\">\n  <h2>{}</h2>\n  <div>\n      {text}\n  </div>\n</div>",
                h(att.display_name.as_deref().unwrap_or(""))
            );
            (rctx, "<body>", content, None, None)
        }
        Preview::NoPreview { att, rctx } => {
            let prefix = if kind == "Course" { "courses" } else { "users" };
            let size = att.size.map_or_else(|| "size unknown".to_string(), crate::file_store::number_to_human_size);
            let content = format!(
                "  <div id=\"content\" class=\"file_preview_container\" style=\"{PREVIEW_BOX}\">\n    <h2>{}</h2>\n    <div>{} {}</div>\n    <div style=\"margin-top: 1rem;\">\n      <a href=\"/{prefix}/{}/files/{}/download?download_frd=1\" class=\"btn\">\n        <i class=\"icon-download\" aria-hidden=\"true\"></i> {}\n      </a>\n    </div>\n  </div>",
                h(&crate::i18n::t(l, "file_previews.no_preview_available", "No preview is available for this file.", &[])),
                h(att.display_name.as_deref().unwrap_or("")),
                h(&size),
                rctx.context_id,
                att.id,
                h(&crate::i18n::t(l, "file_previews.download", "Download", &[])),
            );
            (rctx, PLAIN_BODY, content, None, Some(att))
        }
    };
    let common = page::assets::get().map_err(Fallback)?.css_url("common", &shell.css_variant(false)).map_err(Fallback)?;
    let p = Page {
        js_bundles,
        css_bundles: vec!["react_files"],
        head_before_css: format!("<link rel=\"stylesheet\" href=\"{common}\" media=\"all\" />\n  "),
        bare: true,
        bare_body: Some(body.to_string()),
        content,
        // the action never calls `js_env`
        js_env_from_view: true,
        ..Page::default()
    };
    let p = preview_bare_context(&req, &shell, kind, &rctx, p).await?;
    let mut res = page::render(&req, &shell, p).await?;
    if let Some(s) = status {
        *res.status_mut() = s;
    }
    // the page rendered: now its writes, so a fallback can't repeat them
    if let Some(att) = &module_read {
        let user = req.ctx.login.as_ref().map(|l| l.user.id);
        preview_module_read(&req.ctx, att, user).await.map_err(Fallback::after_write)?;
    }
    Ok(res)
}

/// The inline style `no_preview` and `unauthorized_preview` center with.
const PREVIEW_BOX: &str = "margin:0; padding: 0; position: absolute; top: 50%; left: 50%; -webkit-transform: translate(-50%, -50%); transform: translate(-50%, -50%); color: white; text-align: center;";

fn h(s: &str) -> String {
    crate::redirect::html_escape(s)
}

async fn load_preview_shell(req: &crate::page::Req) -> Result<crate::page::Shell, Fallback> {
    match req.ctx.login {
        Some(_) => crate::page::Shell::load(req).await,
        None => crate::page::Shell::load_anonymous(req).await,
    }
}

/// The page in `@context`'s layout (`get_context`'s crumb included).
async fn preview_context_page(
    req: &crate::page::Req,
    shell: &crate::page::Shell,
    kind: &'static str,
    rctx: &ResolvedContext,
    p: crate::page::Page,
) -> Result<crate::page::Page, Fallback> {
    if kind == "Course" {
        let cshell = crate::page::CourseShell::load(req, shell, rctx.context_id, &[]).await?;
        return Ok(cshell.page(crate::page::Page { context_in_env: true, ..p }));
    }
    show_html::user_error_page(req, shell, rctx.context_id, crate::page::Page {
        context_features: Some([false, false]), ..p
    }).await
}

/// A `layout: false` page's `@context`: its ENV and time zone, no menu.
async fn preview_bare_context(
    req: &crate::page::Req,
    shell: &crate::page::Shell,
    kind: &'static str,
    rctx: &ResolvedContext,
    p: crate::page::Page,
) -> Result<crate::page::Page, Fallback> {
    let pool = req.ctx.app.db.default_pool();
    if kind == "Course" {
        let cshell = crate::page::CourseShell::load(req, shell, rctx.context_id, &[]).await?;
        let mut p = cshell.page(crate::page::Page { context_in_env: true, ..p });
        p.tabs = None;
        p.crumbs.clear();
        p.crumb_ids.clear();
        return Ok(p);
    }
    let me = req.ctx.login.as_ref().map(|l| l.user.id);
    let name = if Some(rctx.context_id) == me {
        shell.user.name.clone()
    } else {
        fdb::find_user(pool, rctx.context_id).await?.and_then(|u| u.name)
    };
    let current = json!({
        "id": rctx.context_id.to_string(),
        "name": name,
        "type": "User",
        "url": format!("{}/about/{}", shell.base_url, rctx.context_id),
    });
    Ok(crate::page::Page {
        user_current_context: Some(current),
        context_asset: Some(format!("user_{}", rctx.context_id)),
        context_in_env: true,
        ..p
    })
}

/// `file_previews/media_preview` (`layout: false`) for an audio or video
/// file: `_head`, the view's own `<body>`, `_foot`. The module read and the
/// access log run once the page has rendered.
async fn media_preview_page(
    req: crate::page::Req,
    shell: crate::page::Shell,
    kind: &'static str,
    att: AttachmentRow,
    rctx: ResolvedContext,
    user: Option<i64>,
) -> Result<Response, Fallback> {
    use crate::page::{self, Page};
    let pool = req.ctx.app.db.default_pool();
    let ct = att.content_type.as_deref().unwrap_or("");
    // `attachment_locked?`: a blueprint child's restricted file
    let bp_locked = canvas_db::master_courses::attachment_locked_for_preview(pool, att.id).await?;
    let prefix = if kind == "Course" { "courses" } else { "users" };
    // `media_preview_attributes`: `data-#{attr}=#{val} `, unquoted
    let mut attrs = format!(
        "data-attachment_id={} data-bp_locked_attachment={} data-type={} data-download_url=/{prefix}/{}/files/{}/download ",
        att.id,
        bp_locked,
        if ct.contains("video") { "video" } else { "audio" },
        rctx.context_id,
        att.id
    );
    if let Some(m) = att.media_entry_id.as_deref() {
        attrs.push_str(&format!("data-media_entry_id={} ", crate::redirect::html_escape(m)));
    }
    let common = page::assets::get().map_err(Fallback)?.css_url("common", &shell.css_variant(false)).map_err(Fallback)?;
    let mut env = Map::new();
    env.insert("NEW_FILES_PREVIEW".into(), json!(1));
    let p = Page {
        js_bundles: vec!["file_preview"],
        css_bundles: vec!["react_files"],
        head_before_css: format!("<link rel=\"stylesheet\" href=\"{common}\" media=\"all\" />\n  "),
        env,
        bare: true,
        bare_body: Some("<body style=\"margin:0; padding: 0; background: transparent;\">".into()),
        content: format!(
            "  <div id=\"content\" class=\"file_preview_container\">\n    <div id=\"media_preview\" {attrs}></div>\n  </div>"
        ),
        ..Page::default()
    };
    let p = preview_bare_context(&req, &shell, kind, &rctx, p).await?;
    let res = page::render(&req, &shell, p).await?;
    // the page rendered: now its writes, so a fallback can't repeat them
    preview_module_read(&req.ctx, &att, user).await.map_err(Fallback::after_write)?;
    if let Some(uid) = user {
        log_preview_access(&req.ctx, kind, &rctx, &att, uid).await.map_err(Fallback::after_write)?;
    }
    Ok(res)
}

async fn file_preview_action(call: &Call, kind: &'static str, raw_cid: &str, raw_id: &str) -> Result<Preview, Fallback> {
    let (att, rctx, user_id, mut perm) = match preview_checks(call, kind, raw_cid, raw_id).await? {
        Ok(found) => found,
        Err(page) => return Ok(page),
    };
    let pool = call.ctx.app.db.default_pool();
    let domain_root = AccountId(call.ctx.domain_root_account.id);
    let canvadoc_url = if fdb::canvadocs_plugin_enabled(pool).await? {
        let for_sub = match att.folder_id {
            Some(fid) => !fdb::canvadoc_submission_folder_ids(pool, &[fid]).await?.is_empty(),
            None => false,
        };
        let iwork = perm
            .ask(|p| p.feature_enabled(domain_root, "docviewer_enable_iwork_files"))
            .await?;
        if canvas_serializers::attachment::is_canvadocable(att.content_type.as_deref(), for_sub, iwork) {
            let key = call.ctx.app.encryption_keys.current().as_str();
            let shard = canvas_db::default_shard_id(pool).await?;
            let user_gid = user_id.map(|u| shard * 10_000_000_000_000 + u);
            Some(canvas_serializers::attachment::canvadoc_session_url(
                serde_json::Map::new(),
                user_gid,
                att.id,
                key,
                None,
            ))
        } else {
            None
        }
    } else {
        None
    };
    let ct = att.content_type.as_deref().unwrap_or("");
    let services = canvas_db::accounts::layout(pool, domain_root.0)
        .await?
        .and_then(|a| a.allowed_services);
    let location = if let Some(cd_path) = canvadoc_url {
        format!("{}{cd_path}", call.origin)
    } else if google_docs_previewable(services.as_deref(), ct) {
        // GoogleDocsPreview.url_for supplies no user to public_url.
        let url = public_download_url(call, &mut perm, &att, None).await?;
        format!("//docs.google.com/viewer?embedded=true&url={}", form_pct(&url))
    } else if ct == "text/html" || ct.starts_with("image/") {
        let prefix = match kind {
            "Course" => "courses",
            _ => "users",
        };
        format!("{}/{prefix}/{}/files/{}/preview", call.origin, rctx.context_id, att.id)
    } else if ct.starts_with("audio/") || ct.starts_with("video/") {
        return Ok(Preview::Media { att, rctx, user: user_id });
    } else {
        // `@accessed_asset = nil`: no access log
        return Ok(Preview::NoPreview { att, rctx });
    };
    // `file_previews/img_preview` (`layout: false`)
    let img_html = ct.starts_with("image/").then(|| {
        format!(
            "\n<body style=\"height: 100vh; margin:0; padding: 0;\">\n  <img src=\"{}?instfs={}\" alt=\"{}\" style=\"margin: 0; padding:0; max-width: 100%; max-height: 100%; position: absolute; top: 50%; left: 50%; -webkit-transform: translate(-50%, -50%); transform: translate(-50%, -50%);\">\n</body>\n",
            location.strip_prefix(call.origin.as_str()).unwrap_or(&location),
            att.instfs_uuid.is_some(),
            crate::redirect::html_escape(att.display_name.as_deref().unwrap_or("")),
        )
    });

    preview_module_read(&call.ctx, &att, user_id).await.map_err(Fallback::after_write)?;
    if let Some(uid) = user_id {
        log_preview_access(&call.ctx, kind, &rctx, &att, uid)
            .await
            .map_err(Fallback::after_write)?;
    }
    let mut res = match img_html {
        Some(body) => {
            let mut r = Response::new(Body::from(body));
            r.headers_mut()
                .insert(header::CONTENT_TYPE, HeaderValue::from_static("text/html; charset=utf-8"));
            r
        }
        None => crate::redirect::found(&location),
    };
    let h = res.headers_mut();
    h.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    h.insert(header::PRAGMA, HeaderValue::from_static("no-cache"));
    if let Some(uid) = user_id {
        let global_user = canvas_db::default_shard_id(pool)
            .await
            .map_err(Fallback::after_write)?
            * 10_000_000_000_000
            + uid;
        h.insert("x-canvas-user-id", HeaderValue::from(global_user));
    }
    Ok(Preview::Done(res))
}

/// `GoogleDocsPreview.previewable?` for a locally stored file.
fn google_docs_previewable(allowed_services: Option<&str>, content_type: &str) -> bool {
    const TYPES: &[&str] = &[
        "application/vnd.openxmlformats-officedocument.wordprocessingml.template",
        "application/vnd.oasis.opendocument.spreadsheet",
        "application/vnd.sun.xml.writer",
        "application/excel",
        "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet",
        "text/rtf",
        "text/plain",
        "application/vnd.openxmlformats-officedocument.spreadsheetml.template",
        "application/vnd.sun.xml.impress",
        "application/vnd.sun.xml.calc",
        "application/vnd.ms-excel",
        "application/msword",
        "application/mspowerpoint",
        "application/rtf",
        "application/vnd.oasis.opendocument.presentation",
        "application/vnd.oasis.opendocument.text",
        "application/vnd.openxmlformats-officedocument.presentationml.template",
        "application/vnd.openxmlformats-officedocument.presentationml.slideshow",
        "application/vnd.openxmlformats-officedocument.presentationml.presentation",
        "application/vnd.openxmlformats-officedocument.wordprocessingml.document",
        "application/postscript",
        "application/pdf",
        "application/vnd.ms-powerpoint",
    ];
    google_docs_previews_enabled(allowed_services) && TYPES.contains(&content_type)
}

/// `Account#service_enabled?(:google_docs_previews)` (on by default).
fn google_docs_previews_enabled(allowed_services: Option<&str>) -> bool {
    let mut on = true;
    for (i, entry) in allowed_services.unwrap_or("").split(',').filter(|s| !s.is_empty()).enumerate() {
        let (flag, name) = match entry.as_bytes()[0] {
            b'+' | b'-' => (&entry[..1], &entry[1..]),
            _ => ("", entry),
        };
        if i == 0 && flag.is_empty() {
            on = false;
        }
        if name == "google_docs_previews" {
            on = flag != "-";
        }
    }
    on
}

// ===========================================================================
// 4. Usage Rights handlers
// ===========================================================================

async fn course_licenses(
    State(app): State<AppState>,
    Path(cid): Path<String>,
    req: Request,
) -> Response {
    api::serve(app, req, |call| licenses_action(call, "Course", cid)).await
}

async fn group_licenses(
    State(app): State<AppState>,
    Path(gid): Path<String>,
    req: Request,
) -> Response {
    api::serve(app, req, |call| licenses_action(call, "Group", gid)).await
}

async fn user_licenses(
    State(app): State<AppState>,
    Path(uid): Path<String>,
    req: Request,
) -> Response {
    api::serve(app, req, |call| licenses_action(call, "User", uid)).await
}

async fn licenses_action(call: Call, kind: &'static str, raw_cid: String) -> Outcome {
    if let Some(r) = require_user(&call)? {
        return Ok(r);
    }
    let rctx = match resolve_context(&call, kind, &raw_cid).await? {
        Ok(c) => c,
        Err(r) => return Ok(r),
    };
    let viewer = viewer_id(&call);
    let mut perm = FilePerm::load(&call, scope_for_ctx(&rctx)).await?;
    if !perm
        .ask(|p| p.file_context_grants(rctx.file_context(), viewer.map(UserId), "read"))
        .await?
    {
        return Ok(unauthorized(&call));
    }
    let arr: Vec<Value> = CONTENT_LICENSES
        .iter()
        .map(|(id, name, url)| json!({ "id": id, "name": name, "url": url }))
        .collect();
    Ok(call.json(Value::Array(arr)))
}

async fn course_set_usage_rights(
    State(app): State<AppState>,
    Path(cid): Path<String>,
    req: Request,
) -> Response {
    api::serve_json(app, req, |call| set_usage_rights_action(call, "Course", cid)).await
}

async fn group_set_usage_rights(
    State(app): State<AppState>,
    Path(gid): Path<String>,
    req: Request,
) -> Response {
    api::serve_json(app, req, |call| set_usage_rights_action(call, "Group", gid)).await
}

async fn user_set_usage_rights(
    State(app): State<AppState>,
    Path(uid): Path<String>,
    req: Request,
) -> Response {
    api::serve_json(app, req, |call| set_usage_rights_action(call, "User", uid)).await
}

async fn set_usage_rights_action(call: Call, kind: &'static str, raw_cid: String) -> Outcome {
    if let Some(r) = require_user(&call)? {
        return Ok(r);
    }
    let rctx = match resolve_context(&call, kind, &raw_cid).await? {
        Ok(c) => c,
        Err(r) => return Ok(r),
    };
    let viewer = viewer_id(&call);
    let mut perm = FilePerm::load(&call, scope_for_ctx(&rctx)).await?;
    if !perm
        .ask(|p| p.file_context_grants(rctx.file_context(), viewer.map(UserId), "manage_files_edit"))
        .await?
    {
        return Ok(unauthorized(&call));
    }
    let file_id_strs = param_id_list(&call.params, "file_ids");
    let folder_id_strs = param_id_list(&call.params, "folder_ids");
    if file_id_strs.is_empty() && folder_id_strs.is_empty() {
        return Ok(call.error(ApiError::Json(
            StatusCode::BAD_REQUEST,
            json!({ "message": "Must supply 'file_ids' and/or 'folder_ids' parameter" }),
        )));
    }
    if !matches!(call.params.value("usage_rights"), Some(Param::Hash(_))) {
        return Ok(call.error(ApiError::Json(
            StatusCode::BAD_REQUEST,
            json!({ "message": "No 'usage_rights' object supplied" }),
        )));
    }
    let just = call
        .params
        .get("usage_rights[use_justification]")
        .unwrap_or("");
    let valid_just = matches!(
        just,
        "own_copyright" | "public_domain" | "used_by_permission" | "fair_use" | "creative_commons"
    );
    let raw_lic = call
        .params
        .get("usage_rights[license]")
        .filter(|s| !s.is_empty());
    let license = match raw_lic {
        Some(l) => l,
        None => match just {
            "public_domain" => "public_domain",
            "creative_commons" => "cc_by_nc_nd",
            _ => "private",
        },
    };
    let valid_lic = CONTENT_LICENSES.iter().any(|(id, _, _)| *id == license);
    if !valid_just || !valid_lic {
        let mut errs = Map::new();
        if !valid_just {
            errs.insert(
                "use_justification".into(),
                json!(["is not included in the list"]),
            );
        }
        if !valid_lic {
            errs.insert("license".into(), json!(["is not included in the list"]));
        }
        return Ok(call.error(ApiError::Json(
            StatusCode::BAD_REQUEST,
            json!({ "errors": Value::Object(errs) }),
        )));
    }
    let copyright = call.params.get("usage_rights[legal_copyright]");
    let pool = call.ctx.app.db.default_pool();
    let ur = fdb::find_or_create_usage_rights(
        pool,
        rctx.context_type,
        rctx.context_id,
        just,
        license,
        copyright,
    )
    .await?;

    let publish = call.params.boolean("publish");
    let (file_ids, count) =
        apply_usage_rights(pool, &rctx, &file_id_strs, &folder_id_strs, Some(ur.id), publish)
            .await?;

    let mut body = usage_rights_json(&ur);
    body.insert("message".into(), files_updated_msg(count).into());
    body.insert(
        "file_ids".into(),
        Value::Array(file_ids.into_iter().map(Value::from).collect()),
    );
    Ok(call.json(Value::Object(body)))
}

async fn course_remove_usage_rights(
    State(app): State<AppState>,
    Path(cid): Path<String>,
    req: Request,
) -> Response {
    api::serve_json(app, req, |call| remove_usage_rights_action(call, "Course", cid)).await
}

async fn group_remove_usage_rights(
    State(app): State<AppState>,
    Path(gid): Path<String>,
    req: Request,
) -> Response {
    api::serve_json(app, req, |call| remove_usage_rights_action(call, "Group", gid)).await
}

async fn user_remove_usage_rights(
    State(app): State<AppState>,
    Path(uid): Path<String>,
    req: Request,
) -> Response {
    api::serve_json(app, req, |call| remove_usage_rights_action(call, "User", uid)).await
}

async fn remove_usage_rights_action(call: Call, kind: &'static str, raw_cid: String) -> Outcome {
    if let Some(r) = require_user(&call)? {
        return Ok(r);
    }
    let rctx = match resolve_context(&call, kind, &raw_cid).await? {
        Ok(c) => c,
        Err(r) => return Ok(r),
    };
    let viewer = viewer_id(&call);
    let mut perm = FilePerm::load(&call, scope_for_ctx(&rctx)).await?;
    if !perm
        .ask(|p| {
            p.file_context_grants(rctx.file_context(), viewer.map(UserId), "manage_files_delete")
        })
        .await?
    {
        return Ok(unauthorized(&call));
    }
    let file_id_strs = param_id_list(&call.params, "file_ids");
    let folder_id_strs = param_id_list(&call.params, "folder_ids");
    if file_id_strs.is_empty() && folder_id_strs.is_empty() {
        return Ok(call.error(ApiError::Json(
            StatusCode::BAD_REQUEST,
            json!({ "message": "Must supply 'file_ids' and/or 'folder_ids' parameter" }),
        )));
    }
    let pool = call.ctx.app.db.default_pool();
    let (file_ids, count) =
        apply_usage_rights(pool, &rctx, &file_id_strs, &folder_id_strs, None, false).await?;
    Ok(call.json(json!({
        "message": files_updated_msg(count),
        "file_ids": file_ids
    })))
}

async fn apply_usage_rights(
    pool: &canvas_db::PgPool,
    rctx: &ResolvedContext,
    file_id_strs: &[String],
    folder_id_strs: &[String],
    usage_rights_id: Option<i64>,
    publish: bool,
) -> Result<(Vec<i64>, u64), canvas_db::Error> {
    let folder_ids: Vec<i64> = folder_id_strs
        .iter()
        .map(|s| crate::api::paginate::ruby_to_i(s))
        .collect();
    let mut file_ids =
        fdb::enumerate_folder_file_ids(pool, rctx.context_type, rctx.context_id, &folder_ids)
            .await?;
    let direct_ids: Vec<i64> = file_id_strs
        .iter()
        .map(|s| crate::api::paginate::ruby_to_i(s))
        .collect();
    if !direct_ids.is_empty() {
        let matched = fdb::active_attachment_ids_in_context(
            pool,
            rctx.context_type,
            rctx.context_id,
            &direct_ids,
        )
        .await?;
        file_ids.extend(matched);
    }
    let count = fdb::assign_usage_rights_to_files(
        pool,
        rctx.context_type,
        rctx.context_id,
        &file_ids,
        usage_rights_id,
        publish,
    )
    .await?;
    Ok((file_ids, count))
}

// ===========================================================================
// Small utilities
// ===========================================================================

async fn quiz_attachment_access(
    perm: &mut FilePerm<'_>,
    att: &AttachmentRow,
    user: Option<UserId>,
    right: &str,
) -> Result<bool, Fallback> {
    let Some(id) = att.context_id else { return Ok(false) };
    if !matches!(right, "read" | "download") {
        return Ok(false);
    }
    let unlocked = perm.ask(|p| p.facts.files.attachments.get(&att.id)
        .is_some_and(|a| p.attachment_locked_for(a, user, true).is_none())).await?;
    if right == "download" && !unlocked {
        return Ok(false);
    }
    match att.context_type.as_deref() {
        Some("AssessmentQuestion") => quiz_access::question(perm, id, user, unlocked).await,
        Some("Quizzes::QuizSubmission") => quiz_access::attempt(perm, att, id, user, false).await,
        Some("Quizzes::Quiz") => Ok((user.is_some() && user.map(|u| u.0) == att.user_id)
            || quiz_access::grants(perm, id, user, None, "grade").await?),
        _ => Ok(false),
    }
}

/// Supply the submitter, observer and peer-review facts used by
/// Attachment#can_read_through_assignment? for this viewer. The policy
/// already knows about the uploader, graders and download locks.
async fn load_assignment_access(
    pool: &canvas_db::PgPool,
    facts: &mut Facts,
    id: i64,
    viewer: Option<UserId>,
) -> Result<(), Fallback> {
    let Some(uid) = viewer else { return Ok(()) };
    let Some(attachment) = facts.files.attachments.get(&id) else { return Ok(()) };
    let FileContext::Assignment(aid) = attachment.context else { return Ok(()) };
    let Some(assignment) = facts.coursework.assignments.get(&aid) else { return Ok(()) };
    if attachment.user_id == Some(uid) || facts.files.assignment_submission_attachments.contains_key(&(id, uid)) {
        return Ok(());
    }
    let visible = fdb::assignment_attachment_visible(
        pool, aid, assignment.course_id.0, id, uid.0, assignment.published() && assignment.peer_reviews,
    ).await?;
    facts.files.assignment_submission_attachments.insert((id, uid), visible);
    Ok(())
}

async fn check_attachment_access(
    pool: &canvas_db::PgPool,
    perm: &mut FilePerm<'_>,
    att: &AttachmentRow,
    viewer: Option<i64>,
    verifier: Option<&str>,
    location: Option<&str>,
    access_type: &str,
    domain_root: AccountId,
    now: NaiveDateTime,
) -> Result<bool, Fallback> {
    // `access_via_location?`: `AttachmentAssociation.verify_access(location, ...)`
    if let Some(loc) = location.filter(|_| matches!(access_type, "read" | "download")) {
        if verifier::via_location(perm, att, loc, viewer.map(UserId)).await? {
            return Ok(true);
        }
    }
    // `params[:verifier] && !params[:location]`
    if let Some(v) = verifier.filter(|s| !s.is_empty() && location.is_none()) {
        let disable_uuid = perm
            .ask(|p| p.feature_enabled(domain_root, "disable_file_verifier_access"))
            .await?;
        if !disable_uuid {
            if let Some(ref au) = att.uuid {
                if au == v {
                    return Ok(true);
                }
                if v.len() == au.len() && fdb::related_attachment_has_uuid(pool, att, v).await? {
                    return Ok(true);
                }
            }
        }
        if v.contains('.') && verifier::grants(perm, att, v, access_type).await? {
            return Ok(true);
        }
    }
    if perm.facts.files.submission_associated_attachments.contains(&att.id) {
        let sub_ids = fdb::submission_ids_for_attachment(pool, att.id).await?;
        // AttachmentHelper#access_allowed checks each associated submission
        // before falling through to the attachment's own policy. A user's
        // upload need not belong to the course where it was submitted.
        let mut probe = Facts::default();
        let cw = canvas_policy::coursework_facts::CourseworkScope { submissions: sub_ids, ..Default::default() };
        canvas_policy::coursework_facts::load(pool, &mut probe, &cw).await?;
        let subs = &probe.coursework.submissions;
        let mut facts = load_files(pool, &FilesScope {
            users: subs.values().map(|s| s.user_id).chain(viewer.map(UserId)).collect(),
            courses: subs.values().map(|s| s.course_id).chain(probe.coursework.assignments.values().map(|a| a.course_id)).collect(),
            accounts: perm.env.site_admin_id.map(AccountId).into_iter().chain(Some(domain_root)).collect(),
            ..Default::default()
        }).await?;
        facts.coursework = probe.coursework;
        let granted = perm.flags.settle(&perm.env, |features| {
            let p = Policy::new(&facts, features, now);
            facts.coursework.submissions.values().any(|s| p.grants(s, viewer.map(UserId), access_type))
        }).await.map_err(crate::api::raised::db_err)?;
        if granted {
            return Ok(true);
        }
    }
    if matches!(att.context_type.as_deref(), Some("AssessmentQuestion" | "Quizzes::Quiz" | "Quizzes::QuizSubmission")) {
        return quiz_attachment_access(perm, att, viewer.map(UserId), access_type).await;
    }
    if att.context_type.as_deref() == Some("Assignment") {
        load_assignment_access(pool, &mut perm.facts, att.id, viewer.map(UserId)).await?;
    }
    let ok = perm
        .ask(|p| {
            p.facts
                .files
                .attachments
                .get(&att.id)
                .is_some_and(|pa| p.grants(pa, viewer.map(UserId), access_type))
        })
        .await?;
    Ok(ok)
}

fn scope_for_ctx(rctx: &ResolvedContext) -> FilesScope {
    let mut s = FilesScope::default();
    match rctx.context_type {
        "Course" => s.courses.push(CourseId(rctx.context_id)),
        "Group" => s.groups.push(rctx.context_id),
        "User" => s.users.push(UserId(rctx.context_id)),
        "Account" => s.accounts.push(AccountId(rctx.context_id)),
        _ => {}
    }
    s
}

fn param_id_list(params: &Params, key: &str) -> Vec<String> {
    let list = params.list(key);
    if !list.is_empty() {
        return list.into_iter().map(str::to_string).collect();
    }
    match params.get(key) {
        Some(s) if !s.is_empty() => vec![s.to_string()],
        _ => vec![],
    }
}

fn files_updated_msg(count: u64) -> String {
    if count == 1 {
        "1 file updated".into()
    } else {
        format!("{count} files updated")
    }
}

pub(crate) fn percent_decode(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let Ok(hex) = std::str::from_utf8(&bytes[i + 1..i + 3]) {
                if let Ok(b) = u8::from_str_radix(hex, 16) {
                    out.push(b);
                    i += 3;
                    continue;
                }
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn form_pct(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(b as char);
            }
            b' ' => out.push('+'),
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

pub(super) fn default_canvas_host() -> String {
    if let Ok(h) = std::env::var("RAILS_HOST_WITH_PORT") {
        if !h.is_empty() {
            return h;
        }
    }
    "localhost".to_string()
}

trait EmptyResp {
    fn into_empty(self) -> Response;
}

impl EmptyResp for StatusCode {
    fn into_empty(self) -> Response {
        let mut r = Response::new(Body::empty());
        *r.status_mut() = self;
        r
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn files_router_builds_without_route_conflicts() {
        let _r = routes();
    }
}

/// `GET /image.jpg`: no route. A browser-like Accept (`*/*` beside other
/// types) is ignored, so Rails takes the format from the path's extension
/// (`format_from_path_extension`, jpeg) and renders the 404 page as a
/// non-HTML format.
async fn image_jpg_not_found(state: axum::extract::State<AppState>, mut req: axum::extract::Request) -> axum::response::Response {
    let accept = req.headers().get(axum::http::header::ACCEPT).and_then(|v| v.to_str().ok()).unwrap_or("");
    if browser_like_accept(accept) {
        req.headers_mut().insert(axum::http::header::ACCEPT, axum::http::HeaderValue::from_static("image/jpeg"));
    }
    super::chrome::routing_not_found_route(state, req).await
}

pub(crate) use crate::api::format::browser_like_accept;

// ---- Wave 16 Batch 2 thin wrappers (files & folders web routes) ----
async fn web_course_images(State(app): State<AppState>, Path(cid): Path<String>, req: Request) -> Response {
    let xhr = crate::routes::inbox::is_xhr(&req);
    api::serve(app, req, move |call| w16_b2_more::web_files_images(call, "Course", cid, xhr)).await
}
async fn web_group_images(State(app): State<AppState>, Path(cid): Path<String>, req: Request) -> Response {
    let xhr = crate::routes::inbox::is_xhr(&req);
    api::serve(app, req, move |call| w16_b2_more::web_files_images(call, "Group", cid, xhr)).await
}
async fn web_user_images(State(app): State<AppState>, Path(cid): Path<String>, req: Request) -> Response {
    let xhr = crate::routes::inbox::is_xhr(&req);
    api::serve(app, req, move |call| w16_b2_more::web_files_images(call, "User", cid, xhr)).await
}
async fn web_account_images(State(app): State<AppState>, Path(cid): Path<String>, req: Request) -> Response {
    let xhr = crate::routes::inbox::is_xhr(&req);
    api::serve(app, req, move |call| w16_b2_more::web_files_images(call, "Account", cid, xhr)).await
}
async fn web_bare_file_update(State(app): State<AppState>, Path(fid): Path<String>, req: Request) -> Response {
    let wants_json = crate::routes::inbox::wants_json(&req);
    let xhr = crate::routes::inbox::is_xhr(&req);
    api::serve_json(app, req, move |call| w16_b2_more::web_file_update(call, None, fid, wants_json, xhr)).await
}
async fn web_course_file_update(State(app): State<AppState>, Path((cid, fid)): Path<(String, String)>, req: Request) -> Response {
    let wants_json = crate::routes::inbox::wants_json(&req);
    let xhr = crate::routes::inbox::is_xhr(&req);
    api::serve_json(app, req, move |call| w16_b2_more::web_file_update(call, Some(("Course", cid)), fid, wants_json, xhr)).await
}
async fn web_group_file_update(State(app): State<AppState>, Path((cid, fid)): Path<(String, String)>, req: Request) -> Response {
    let wants_json = crate::routes::inbox::wants_json(&req);
    let xhr = crate::routes::inbox::is_xhr(&req);
    api::serve_json(app, req, move |call| w16_b2_more::web_file_update(call, Some(("Group", cid)), fid, wants_json, xhr)).await
}
async fn web_user_file_update(State(app): State<AppState>, Path((cid, fid)): Path<(String, String)>, req: Request) -> Response {
    let wants_json = crate::routes::inbox::wants_json(&req);
    let xhr = crate::routes::inbox::is_xhr(&req);
    api::serve_json(app, req, move |call| w16_b2_more::web_file_update(call, Some(("User", cid)), fid, wants_json, xhr)).await
}
async fn web_account_file_update(State(app): State<AppState>, Path((cid, fid)): Path<(String, String)>, req: Request) -> Response {
    let wants_json = crate::routes::inbox::wants_json(&req);
    let xhr = crate::routes::inbox::is_xhr(&req);
    api::serve_json(app, req, move |call| w16_b2_more::web_file_update(call, Some(("Account", cid)), fid, wants_json, xhr)).await
}
async fn web_bare_file_destroy(State(app): State<AppState>, Path(fid): Path<String>, req: Request) -> Response {
    let wants_json = crate::routes::inbox::wants_json(&req);
    let xhr = crate::routes::inbox::is_xhr(&req);
    let activity = req.extensions().get::<crate::activity::ActivitySlot>().cloned();
    api::serve_json(app, req, move |call| w16_b2_more::web_file_destroy(call, None, fid, wants_json, xhr, activity)).await
}
async fn web_course_file_destroy(State(app): State<AppState>, Path((cid, fid)): Path<(String, String)>, req: Request) -> Response {
    let wants_json = crate::routes::inbox::wants_json(&req);
    let xhr = crate::routes::inbox::is_xhr(&req);
    let activity = req.extensions().get::<crate::activity::ActivitySlot>().cloned();
    api::serve_json(app, req, move |call| w16_b2_more::web_file_destroy(call, Some(("Course", cid)), fid, wants_json, xhr, activity)).await
}
async fn web_group_file_destroy(State(app): State<AppState>, Path((cid, fid)): Path<(String, String)>, req: Request) -> Response {
    let wants_json = crate::routes::inbox::wants_json(&req);
    let xhr = crate::routes::inbox::is_xhr(&req);
    let activity = req.extensions().get::<crate::activity::ActivitySlot>().cloned();
    api::serve_json(app, req, move |call| w16_b2_more::web_file_destroy(call, Some(("Group", cid)), fid, wants_json, xhr, activity)).await
}
async fn web_user_file_destroy(State(app): State<AppState>, Path((cid, fid)): Path<(String, String)>, req: Request) -> Response {
    let wants_json = crate::routes::inbox::wants_json(&req);
    let xhr = crate::routes::inbox::is_xhr(&req);
    let activity = req.extensions().get::<crate::activity::ActivitySlot>().cloned();
    api::serve_json(app, req, move |call| w16_b2_more::web_file_destroy(call, Some(("User", cid)), fid, wants_json, xhr, activity)).await
}
async fn web_account_file_destroy(State(app): State<AppState>, Path((cid, fid)): Path<(String, String)>, req: Request) -> Response {
    let wants_json = crate::routes::inbox::wants_json(&req);
    let xhr = crate::routes::inbox::is_xhr(&req);
    let activity = req.extensions().get::<crate::activity::ActivitySlot>().cloned();
    api::serve_json(app, req, move |call| w16_b2_more::web_file_destroy(call, Some(("Account", cid)), fid, wants_json, xhr, activity)).await
}
async fn web_course_folders_index(State(app): State<AppState>, Path(cid): Path<String>, req: Request) -> Response {
    let xhr = crate::routes::inbox::is_xhr(&req);
    let wants_json = crate::routes::inbox::wants_json(&req);
    api::serve(app, req, move |call| w16_b2_folders::web_folders_index(call, "Course", cid, xhr, wants_json)).await
}
async fn web_group_folders_index(State(app): State<AppState>, Path(cid): Path<String>, req: Request) -> Response {
    let xhr = crate::routes::inbox::is_xhr(&req);
    let wants_json = crate::routes::inbox::wants_json(&req);
    api::serve(app, req, move |call| w16_b2_folders::web_folders_index(call, "Group", cid, xhr, wants_json)).await
}
async fn web_user_folders_index(State(app): State<AppState>, Path(cid): Path<String>, req: Request) -> Response {
    let xhr = crate::routes::inbox::is_xhr(&req);
    let wants_json = crate::routes::inbox::wants_json(&req);
    api::serve(app, req, move |call| w16_b2_folders::web_folders_index(call, "User", cid, xhr, wants_json)).await
}
async fn web_account_folders_index(State(app): State<AppState>, Path(cid): Path<String>, req: Request) -> Response {
    let xhr = crate::routes::inbox::is_xhr(&req);
    let wants_json = crate::routes::inbox::wants_json(&req);
    api::serve(app, req, move |call| w16_b2_folders::web_folders_index(call, "Account", cid, xhr, wants_json)).await
}
async fn web_course_folders_create(State(app): State<AppState>, Path(cid): Path<String>, req: Request) -> Response {
    let wants_json = crate::routes::inbox::wants_json(&req);
    let xhr = crate::routes::inbox::is_xhr(&req);
    let activity = req.extensions().get::<crate::activity::ActivitySlot>().cloned();
    api::serve_json(app, req, move |call| w16_b2_folders::web_folder_create(call, "Course", cid, wants_json, xhr, activity)).await
}
async fn web_group_folders_create(State(app): State<AppState>, Path(cid): Path<String>, req: Request) -> Response {
    let wants_json = crate::routes::inbox::wants_json(&req);
    let xhr = crate::routes::inbox::is_xhr(&req);
    let activity = req.extensions().get::<crate::activity::ActivitySlot>().cloned();
    api::serve_json(app, req, move |call| w16_b2_folders::web_folder_create(call, "Group", cid, wants_json, xhr, activity)).await
}
async fn web_user_folders_create(State(app): State<AppState>, Path(cid): Path<String>, req: Request) -> Response {
    let wants_json = crate::routes::inbox::wants_json(&req);
    let xhr = crate::routes::inbox::is_xhr(&req);
    let activity = req.extensions().get::<crate::activity::ActivitySlot>().cloned();
    api::serve_json(app, req, move |call| w16_b2_folders::web_folder_create(call, "User", cid, wants_json, xhr, activity)).await
}
async fn web_account_folders_create(State(app): State<AppState>, Path(cid): Path<String>, req: Request) -> Response {
    let wants_json = crate::routes::inbox::wants_json(&req);
    let xhr = crate::routes::inbox::is_xhr(&req);
    let activity = req.extensions().get::<crate::activity::ActivitySlot>().cloned();
    api::serve_json(app, req, move |call| w16_b2_folders::web_folder_create(call, "Account", cid, wants_json, xhr, activity)).await
}
async fn web_course_folder_show(State(app): State<AppState>, Path((cid, fid)): Path<(String, String)>, req: Request) -> Response {
    let xhr = crate::routes::inbox::is_xhr(&req);
    serve_file(app, req, move |call| w16_b2::web_folder_show_html_redirect(call, "Course", cid, fid, xhr)).await
}
async fn web_group_folder_show(State(app): State<AppState>, Path((cid, fid)): Path<(String, String)>, req: Request) -> Response {
    let xhr = crate::routes::inbox::is_xhr(&req);
    serve_file(app, req, move |call| w16_b2::web_folder_show_html_redirect(call, "Group", cid, fid, xhr)).await
}
async fn web_user_folder_show(State(app): State<AppState>, Path((cid, fid)): Path<(String, String)>, req: Request) -> Response {
    let xhr = crate::routes::inbox::is_xhr(&req);
    serve_file(app, req, move |call| w16_b2::web_folder_show_html_redirect(call, "User", cid, fid, xhr)).await
}
async fn web_account_folder_show(State(app): State<AppState>, Path((cid, fid)): Path<(String, String)>, req: Request) -> Response {
    let xhr = crate::routes::inbox::is_xhr(&req);
    serve_file(app, req, move |call| w16_b2::web_folder_show_html_redirect(call, "Account", cid, fid, xhr)).await
}
async fn web_course_folder_update(State(app): State<AppState>, Path((cid, fid)): Path<(String, String)>, req: Request) -> Response {
    let wants_json = crate::routes::inbox::wants_json(&req);
    let xhr = crate::routes::inbox::is_xhr(&req);
    let (parts, body) = req.into_parts();
    let again = parts.clone();
    api::serve_json(app, Request::from_parts(parts, body), move |call| w16_b2_folders::web_folder_update(call, "Course", cid, fid, wants_json, xhr, again)).await
}
async fn web_group_folder_update(State(app): State<AppState>, Path((cid, fid)): Path<(String, String)>, req: Request) -> Response {
    let wants_json = crate::routes::inbox::wants_json(&req);
    let xhr = crate::routes::inbox::is_xhr(&req);
    let (parts, body) = req.into_parts();
    let again = parts.clone();
    api::serve_json(app, Request::from_parts(parts, body), move |call| w16_b2_folders::web_folder_update(call, "Group", cid, fid, wants_json, xhr, again)).await
}
async fn web_user_folder_update(State(app): State<AppState>, Path((cid, fid)): Path<(String, String)>, req: Request) -> Response {
    let wants_json = crate::routes::inbox::wants_json(&req);
    let xhr = crate::routes::inbox::is_xhr(&req);
    let (parts, body) = req.into_parts();
    let again = parts.clone();
    api::serve_json(app, Request::from_parts(parts, body), move |call| w16_b2_folders::web_folder_update(call, "User", cid, fid, wants_json, xhr, again)).await
}
async fn web_account_folder_update(State(app): State<AppState>, Path((cid, fid)): Path<(String, String)>, req: Request) -> Response {
    let wants_json = crate::routes::inbox::wants_json(&req);
    let xhr = crate::routes::inbox::is_xhr(&req);
    let (parts, body) = req.into_parts();
    let again = parts.clone();
    api::serve_json(app, Request::from_parts(parts, body), move |call| w16_b2_folders::web_folder_update(call, "Account", cid, fid, wants_json, xhr, again)).await
}
async fn web_course_folder_destroy(State(app): State<AppState>, Path((cid, fid)): Path<(String, String)>, req: Request) -> Response {
    let wants_json = crate::routes::inbox::wants_json(&req);
    let xhr = crate::routes::inbox::is_xhr(&req);
    api::serve_json(app, req, move |call| w16_b2_folders::web_folder_destroy(call, "Course", cid, fid, wants_json, xhr)).await
}
async fn web_group_folder_destroy(State(app): State<AppState>, Path((cid, fid)): Path<(String, String)>, req: Request) -> Response {
    let wants_json = crate::routes::inbox::wants_json(&req);
    let xhr = crate::routes::inbox::is_xhr(&req);
    api::serve_json(app, req, move |call| w16_b2_folders::web_folder_destroy(call, "Group", cid, fid, wants_json, xhr)).await
}
async fn web_user_folder_destroy(State(app): State<AppState>, Path((cid, fid)): Path<(String, String)>, req: Request) -> Response {
    let wants_json = crate::routes::inbox::wants_json(&req);
    let xhr = crate::routes::inbox::is_xhr(&req);
    api::serve_json(app, req, move |call| w16_b2_folders::web_folder_destroy(call, "User", cid, fid, wants_json, xhr)).await
}
async fn web_account_folder_destroy(State(app): State<AppState>, Path((cid, fid)): Path<(String, String)>, req: Request) -> Response {
    let wants_json = crate::routes::inbox::wants_json(&req);
    let xhr = crate::routes::inbox::is_xhr(&req);
    api::serve_json(app, req, move |call| w16_b2_folders::web_folder_destroy(call, "Account", cid, fid, wants_json, xhr)).await
}
