//! `GradebookUploadsController#create` and `#show` (`POST /courses/{course_id}/gradebook_uploads`,
//! `GET /courses/{course_id}/gradebook_upload`).

use axum::body::{Body, to_bytes};
use axum::extract::{Path, Request, State};
use axum::response::{IntoResponse, Response};
use canvas_core::yaml::RubyValue;
use canvas_db::feature_flags::ContextRef;
use canvas_db::files_store::{self as fdb, NewAttachment};
use canvas_db::gradebook_rows::{self as db, ProgressRow};
use canvas_flags::Env as FlagEnv;
use canvas_jobs::ruby::{self, PerformableMethod, RubyJob, Target};
use serde_json::{Map, Value, json};

use super::pages::{custom_grade_status_as_json, flag_on, masked_csrf};
use super::{parse_id, progress_json};
use crate::AppState;
use crate::api::{Fallback, Params};
use crate::ctx::{Ctx, CtxError};
use crate::file_store::{self, LocalStore};
use crate::page::{self, CourseShell, Crumb, Owner, Page, Req, Shell};
use crate::redirect::found;

const MAX_UPLOAD_BODY: usize = 16 * 1024 * 1024;

/// `GET /courses/{course_id}/gradebook_uploads/{id}` (`gradebook_uploads#show`).
pub async fn show_by_id(
    State(app): State<AppState>,
    Path((course_id, id)): Path<(String, String)>,
    req: Request,
) -> Response {
    // `new.html` is `gradebook_uploads#new`, which Rails routes first
    match crate::api::format::split(&id) {
        Ok(("new", _)) => return super::pages::gradebook_uploads_new(State(app), Path(course_id), req).await,
        Ok(_) => {}
        Err(_) => return crate::api::format::no_route(&app, req).await,
    }
    show(State(app), Path(course_id), req).await
}

/// `GET /courses/{course_id}/gradebook_upload` (`gradebook_uploads#show`).
pub async fn show(
    State(app): State<AppState>,
    Path(course_id): Path<String>,
    req: Request,
) -> Response {
    if crate::api::format::segment(&course_id).is_err() {
        return crate::api::format::no_route(&app, req).await;
    }
    let referer = req
        .headers()
        .get("referer")
        .and_then(|v| v.to_str().ok())
        .map(str::to_string);
    let headers = req.headers().clone();
    crate::routes::auth::login_redirect::serve_user(app, req, move |req| handle_show(req, course_id, referer, headers)).await
}

async fn handle_show(
    mut req: Req,
    raw_course_id: String,
    referer: Option<String>,
    headers: axum::http::HeaderMap,
) -> Result<Response, Fallback> {
    let course_id = match crate::routes::courses::page_course_id(&req, &raw_course_id, &headers, None).await? {
        Ok(id) => id,
        Err(not_found) => return Ok(not_found),
    };
    req.ctx.localized = true;
    let shell = Shell::load(&req).await?;
    let ctx = CourseShell::load(&req, &shell, course_id, &["manage_grades"]).await?;
    if !ctx.can("manage_grades") {
        return Err(Fallback::unauthorized_at(
            crate::page::error_pages::ErrorAt::new("Course", course_id, Some("grades")),
        ));
    }
    let pool = req.ctx.app.db.default_pool();
    let Some(upload) = db::find_gradebook_upload(pool, course_id, shell.user.id).await? else {
        let mut res = found(&format!(
            "{}/courses/{course_id}/gradebook_upload/new",
            shell.base_url
        ));
        let h = res.headers_mut();
        h.insert(axum::http::header::PRAGMA, axum::http::HeaderValue::from_static("no-cache"));
        h.insert(axum::http::header::CACHE_CONTROL, axum::http::HeaderValue::from_static("no-store"));
        return Ok(res);
    };
    let Some(progress) = db::find_progress(pool, upload.progress_id).await? else {
        return Err(Fallback::nil_method("id"));
    };
    if crate::page::missing_html_view(&req) {
        return Err(Fallback::unknown_format_at(crate::page::error_pages::ErrorAt::new("Course", course_id, None)));
    }
    render_show(&req, &shell, ctx, &progress, referer.as_deref()).await
}

/// `POST /courses/{course_id}/gradebook_uploads` (`gradebook_uploads#create`).
pub async fn create(
    State(app): State<AppState>,
    Path(course_id): Path<String>,
    req: Request,
) -> Response {
    let (parts, body) = req.into_parts();
    if course_id.contains('.') {
        return crate::proxy::forward_parts(&app, parts, body, "gradebook_uploads#create format suffix").await;
    }
    let Ok(bytes) = to_bytes(body, MAX_UPLOAD_BODY).await else {
        return crate::proxy::forward_parts(&app, parts, Body::empty(), "gradebook_uploads body too large").await;
    };
    let ctx = match Ctx::build(&app, &parts).await {
        Ok(c) => c,
        Err(CtxError::Unsupported(why)) => {
            return crate::proxy::forward_parts(&app, parts, Body::from(bytes), why).await;
        }
        Err(e) => return e.into_response(),
    };
    if ctx.session.as_ref().is_some_and(|s| s.pending_otp) {
        return crate::proxy::forward_parts(&app, parts, Body::from(bytes), "check_pending_otp").await;
    }

    let h = |name: &str| {
        parts
            .headers
            .get(name)
            .and_then(|v| v.to_str().ok())
            .map(str::to_string)
    };
    let ct = h("content-type").unwrap_or_default();
    let ct_lower = ct.to_ascii_lowercase();
    let mut params = Params::from_query(parts.uri.query().unwrap_or(""));
    let mut multipart_form = None;
    if ct_lower.starts_with("multipart/form-data") {
        let Some(form) = file_store::parse_multipart(&ct, &bytes) else {
            return crate::proxy::forward_parts(&app, parts, Body::from(bytes), "gradebook_uploads multipart parse")
                .await;
        };
        multipart_form = Some(form);
    } else if ct_lower.starts_with("application/x-www-form-urlencoded") {
        params = params.with_form(&bytes);
    }

    let form_csrf = multipart_form
        .as_ref()
        .and_then(|f| f.field("authenticity_token"));
    let hdr_csrf = parts.headers.get("x-csrf-token").and_then(|v| v.to_str().ok());
    let submitted = [params.get("authenticity_token"), form_csrf, hdr_csrf];
    if !submitted.iter().any(|t| ctx.csrf.accepts(*t)) {
        return crate::proxy::forward_parts(&app, parts, Body::from(bytes), "CSRF token").await;
    }

    let referer = h("referer");
    let test = ctx.app.test_mode;
    let page_req = Req {
        params,
        host: h("host").unwrap_or_else(|| "localhost".into()),
        scheme: h("x-forwarded-proto").unwrap_or_else(|| "http".into()),
        path: parts.uri.path().to_string(),
        fullpath: parts
            .uri
            .path_and_query()
            .map(|p| p.as_str().to_string())
            .unwrap_or_default(),
        accept_language: h("accept-language"),
        user_agent: h("user-agent"),
        test_host: h("x-canvas-test-host").filter(|_| test),
        html_format: true,
        cdn_host: h("x-canvas-test-cdn-host").filter(|_| test),
        ctx,
    };

    match handle_create(page_req, course_id, multipart_form, referer).await {
        Ok(resp) => resp,
        Err(e) => crate::proxy::forward_parts(&app, parts, Body::from(bytes), e.0).await,
    }
}

async fn handle_create(
    req: Req,
    raw_course_id: String,
    multipart: Option<file_store::MultipartForm>,
    referer: Option<String>,
) -> Result<Response, Fallback> {
    let Some(course_id) = parse_id(&raw_course_id) else {
        return Err(Fallback::NOT_FOUND);
    };
    let shell = Shell::load(&req).await?;
    let ctx = CourseShell::load(&req, &shell, course_id, &["manage_grades"]).await?;
    if !ctx.can("manage_grades") {
        return Err(Fallback::unauthorized_at(
            crate::page::error_pages::ErrorAt::new("Course", course_id, Some("grades")),
        ));
    }

    // Check if `gradebook_upload[uploaded_data]` file was submitted.
    let uploaded_file = multipart
        .as_ref()
        .and_then(|f| f.file.as_ref())
        .filter(|f| f.field_name == "gradebook_upload[uploaded_data]");

    let has_gb_upload_param = uploaded_file.is_some()
        || multipart.as_ref().is_some_and(|f| {
            f.fields
                .iter()
                .any(|(k, _)| k == "gradebook_upload" || k.starts_with("gradebook_upload["))
        })
        || req.params.has("gradebook_upload");

    if !has_gb_upload_param {
        return render_new_with_error(
            &req,
            &shell,
            ctx,
            "Please select a CSV file to upload",
        )
        .await;
    }

    let pool = req.ctx.app.db.default_pool();
    if db::find_gradebook_upload(pool, course_id, shell.user.id)
        .await?
        .is_some()
    {
        return Err(Fallback::raised(
            "ActiveRecord::RecordNotUnique",
            "duplicate key value violates unique constraint \"index_gradebook_uploads_on_course_id_and_user_id\"".into(),
        ));
    }

    let valid_file = uploaded_file.and_then(|f| {
        let name = f.filename.as_deref().filter(|s| !s.is_empty())?;
        Some((f, name))
    });

    let now = req.ctx.clock.now_naive();
    let Some((file, raw_filename)) = valid_file else {
        // `GradebookUpload.queue_from` rescues `ActiveRecord::RecordInvalid` on the attachment:
        // marks the progress failed with `"Invalid attachment"` and renders `:show`.
        let mut conn = pool.acquire().await?;
        let mut progress = db::create_progress(
            &mut conn,
            course_id,
            "Course",
            Some(shell.user.id),
            "gradebook_upload",
            now,
        )
        .await?;
        let _upload_id =
            db::insert_gradebook_upload(&mut conn, course_id, shell.user.id, progress.id, now)
                .await
                .map_err(Fallback::after_write)?;
        db::fail_progress(&mut conn, progress.id, "Invalid attachment", now)
            .await
            .map_err(Fallback::after_write)?;
        progress.workflow_state = "failed".into();
        progress.message = Some("Invalid attachment".into());
        return render_show(&req, &shell, ctx, &progress, referer.as_deref())
            .await
            .map_err(Fallback::after_write);
    };

    let store = LocalStore::from_env(req.ctx.app.test_mode)?;
    let default_shard = canvas_db::default_shard_id(pool).await?;
    let shard_id = ruby::shard_id_from_default(default_shard);

    let mut conn = pool.acquire().await?;
    let progress = db::create_progress(
        &mut conn,
        course_id,
        "Course",
        Some(shell.user.id),
        "gradebook_upload",
        now,
    )
    .await?;

    let upload_id =
        db::insert_gradebook_upload(&mut conn, course_id, shell.user.id, progress.id, now).await?;

    let sanitized = file_store::sanitize_filename(raw_filename);
    let display_name = file_store::truncate_filename(raw_filename, 255);
    let content_type = file
        .content_type
        .as_deref()
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .unwrap_or_else(|| file_store::mimetype(&sanitized).to_string());
    let uuid = file_store::generate_uuid();
    let md5 = file_store::md5_hex(&file.bytes);
    let ns = format!("account_{}", ctx.course.root_account_id);

    let att = fdb::insert_attachment(
        pool,
        &NewAttachment {
            context_type: "GradebookUpload",
            context_id: upload_id,
            root_account_id: ctx.course.root_account_id,
            folder_id: None,
            user_id: None,
            filename: &sanitized,
            display_name: &display_name,
            content_type: &content_type,
            uuid: &uuid,
            locked: false,
            file_state: "available",
            workflow_state: "processed",
            category: "uncategorized",
            namespace: Some(&ns),
            size: Some(file.bytes.len() as i64),
            md5: Some(&md5),
            now,
        },
    )
    .await?;

    store
        .write(att.id, &sanitized, &file.bytes)
        .map_err(crate::api::Fallback::after_write)?;

    let pm = PerformableMethod::new(Target::Class("GradebookImporter".into()), "create_from").args(
        vec![
            RubyValue::ActiveRecord {
                class: "Progress".into(),
                id: progress.id,
            },
            RubyValue::ActiveRecord {
                class: "GradebookUpload".into(),
                id: upload_id,
            },
            RubyValue::ActiveRecord {
                class: "User".into(),
                id: shell.user.id,
            },
            RubyValue::ActiveRecord {
                class: "Attachment".into(),
                id: att.id,
            },
        ],
    );
    let job = RubyJob::ProgressWork {
        progress_id: progress.id,
        method: pm,
    };
    let opts = ruby::progress_job_options(shard_id);
    let enqueued = ruby::enqueue(&mut conn, &job, &opts, now)
        .await
        .map_err(Fallback::after_write)?;
    if let Some(job_id) = enqueued.id() {
        db::set_progress_delayed_job_id(&mut conn, progress.id, &job_id.to_string(), now).await?;
    }
    drop(conn);

    render_show(&req, &shell, ctx, &progress, referer.as_deref()).await
}

async fn render_show(
    req: &Req,
    shell: &Shell,
    ctx: CourseShell,
    progress: &ProgressRow,
    referer: Option<&str>,
) -> Result<Response, Fallback> {
    let course_id = ctx.course.id;
    let pool = req.ctx.app.db.default_pool();
    let fenv = FlagEnv {
        pool,
        registry: &req.ctx.app.flags,
        site_admin_id: Some(shell.site_admin),
        domain_root_account_id: Some(shell.root.id),
        local: req.ctx.app.test_mode,
    };
    let custom_statuses_enabled =
        flag_on(&fenv, ContextRef::Account(shell.site_admin), "custom_gradebook_statuses").await?;
    let custom_statuses: Vec<Value> = if custom_statuses_enabled {
        db::custom_grade_statuses(pool, ctx.course.root_account_id)
            .await?
            .iter()
            .map(custom_grade_status_as_json)
            .collect()
    } else {
        vec![]
    };

    let mut env = Map::new();
    env.insert("course_id".into(), json!(course_id));
    env.insert("progress".into(), progress_json(progress, &shell.base_url)?);
    env.insert(
        "uploaded_gradebook_data_path".into(),
        json!(format!("/courses/{course_id}/gradebook_upload/data")),
    );
    env.insert("gradebook_path".into(), json!(format!("/courses/{course_id}/gradebook")));
    env.insert(
        "bulk_update_path".into(),
        json!(format!("/api/v1/courses/{course_id}/submissions/update_grades")),
    );
    env.insert(
        "bulk_update_custom_columns_path".into(),
        json!(format!("/api/v1/courses/{course_id}/custom_gradebook_column_data")),
    );
    env.insert(
        "bulk_update_override_scores_path".into(),
        json!(format!("/api/v1/courses/{course_id}/update_final_grade_overrides")),
    );
    env.insert(
        "create_assignment_path".into(),
        json!(format!("/api/v1/courses/{course_id}/assignments")),
    );
    env.insert(
        "new_gradebook_upload_path".into(),
        json!(format!("/courses/{course_id}/gradebook_uploads")),
    );
    env.insert("custom_grade_statuses".into(), Value::Array(custom_statuses));

    let l = shell.locale.as_str();
    let dir_left = crate::i18n::direction(l, "left");
    let course_name = ctx.course.name.as_deref().unwrap_or("");
    let upload_gb = crate::i18n::t_inferred(l, "Upload Gradebook", &[]);
    let title = crate::i18n::join_title(l, &[&upload_gb, course_name]);
    let title_esc = html_escape(&title);
    let csrf_input = if req.ctx.csrf.protect {
        format!(
            r#"<input type="hidden" name="authenticity_token" value="{}" autocomplete="off" />"#,
            html_escape(&masked_csrf(&req.ctx.csrf.token))
        )
    } else {
        String::new()
    };
    let gb_url = html_escape(&format!("{}/courses/{course_id}/gradebook", shell.base_url));
    let form_action = html_escape(&req.path);
    let cancel_href = html_escape(referer.unwrap_or("javascript:history.back()"));
    let t = |k: &str, d: &str| html_escape(&crate::i18n::t(l, k, d, &[]));
    let ti = |d: &str| html_escape(&crate::i18n::t_inferred(l, d, &[]));
    let h_import_err = t("gradebook_uploads.show.headers.import_error", "There was some stuff I couldn't figure out with the data that you uploaded:");
    let h_missing_stu = t("gradebook_uploads.show.headers.missing_student", "You uploaded rows for the following students, I couldn't decide which student in your class they are.  Please tell me which student they are.");
    let th_stu_q = t("gradebook_uploads.show.student_question", "Student in question");
    let th_stu_a = t("gradebook_uploads.show.student_answer", "This person is really");
    let th_stu_ex = t("gradebook_uploads.show.student_example", "Some Guy");
    let opt_choose_stu = ti("-- Choose student --");
    let opt_ignore_stu = t("gradebook_uploads.show.ignore_student_option", "Not in my class, Ignore this row.");
    let h_missing_asg = t("gradebook_uploads.show.headers.missing_assignment", "You uploaded some assignments that don't appear to be in your gradebook before now.  Please tell me if it is a new assignment, or if it represents an existing assignment.");
    let th_asg_q = t("gradebook_uploads.show.assignment_question", "Assignment in question");
    let th_asg_a = t("gradebook_uploads.show.assignment_answer", "This Assignment is");
    let th_asg_ex = t("gradebook_uploads.show.assignment_example", "Equity Indices Quiz");
    let opt_choose_asg = ti("-- Choose assignment --");
    let opt_new_asg = t("gradebook_uploads.show.new_assignment_option", "A new assignment");
    let opt_ignore_asg = t("gradebook_uploads.show.ignore_assignment_option", "Bogus, ignore it");
    let lbl_pts = ti("Points Possible");
    let btn_continue = crate::i18n::t(l, "gradebook_uploads.show.buttons.continue", "Continue %{icon}", &[("icon", "&rarr;")]);
    let h_no_changes = t("gradebook_uploads.show.headers.no_changes", "There were no changes detected in the gradebook you uploaded.");
    let lnk_back = t("gradebook_uploads.show.links.back", "Go back to Gradebook");
    let btn_save = t("gradebook_uploads.show.buttons.save_changes", "Save Changes");
    let btn_cancel = t("buttons.cancel", "Cancel");
    let note_unchanged = t("gradebook_uploads.show.notices.unchanged", "Note: You uploaded some assignments that had no grade changes detected. They have been hidden.");
    let msg_closed = ti("Some assignments could not be created because they would fall in a closed grading period.");
    let msg_ungradeable = ti("Some submissions are not gradeable; grade changes for those submissions have been ignored.");
    let msg_readonly = ti("Some custom columns could not be changed because they were read only; changes for those columns have been ignored.");

    let content = format!(
        r#"<h1>{title_esc}</h1>

<div id="spinner" style="height:250px"></div>

<form id="gradebook_importer_resolution_section" style="display:none;">
  <h3>{h_import_err}</h3>
  <div class="student_section" style="display:none;">
    <h4>{h_missing_stu}</h4>
    <table cellspacing="0" class="ui-widget ui-widget-content">
      <thead>
        <tr>
          <th class="ui-widget-header">{th_stu_q}</th>
          <th class="ui-widget-header">{th_stu_a}</th>
        </tr>
      </thead>
      <tbody>
        <tr id="student_resolution_template" style="display:none">
          <th class='name'>{th_stu_ex}</th>
          <td>
            <select name="student_-iterator-">
              <option value="">{opt_choose_stu}</option>
              <option value="ignore" class="ignore">{opt_ignore_stu}</option>
            </select>
          </td>
        </tr>
      </tbody>
    </table>
  </div>
  <div class="assignment_section" style="display:none">
    <h4>{h_missing_asg}</h4>
    <table cellspacing="0" class="ui-widget ui-widget-content">
      <thead>
        <tr>
          <th class="ui-widget-header">{th_asg_q}</th>
          <th class="ui-widget-header">{th_asg_a}</th>
        </tr>
      </thead>
      <tbody>
        <tr id="assignment_resolution_template" style="display:none;">
          <th class='title'>{th_asg_ex}</th>
          <td>
            <select name="assignment_-iterator-">
              <option value="">{opt_choose_asg}</option>
              <option value="new" class="new">{opt_new_asg}</option>
              <option value="ignore" class="ignore">{opt_ignore_asg}</option>
            </select>
            <span class="points_possible_section">
              <label for="points_possible">{lbl_pts}</label>
              <input id="points_possible" type="text" class="points_possible" />
            </span>
          </td>
        </tr>
      </tbody>
    </table>
  </div>
  <div class="button-container">
    <button type="submit" class="btn">{btn_continue}</button>
  </div>
</form>

<div id="no_changes_detected" style="display:none;">
  <h2>{h_no_changes}</h2>
  <p>
  <a href="{gb_url}">{lnk_back}</a>
  </p>

</div>

<form id="gradebook_grid_form" style="display:none;" action="{form_action}" accept-charset="UTF-8" method="post"><input name="utf8" type="hidden" value="&#x2713;" autocomplete="off" /><input type="hidden" name="_method" value="put" autocomplete="off" />{csrf_input}
  <div id="gradebook_uploader_container">
    <div id="grid">
      <div id="gradebook_grid_header"></div>
      <div id="gradebook_grid"></div>
    </div>
  </div>
  <input type="hidden" name="json_data_to_submit" value="" />
  <div class="button-container" style="padding-{dir_left}:7px;">
    <button type="submit" class="btn">{btn_save}</button>
    <a class="btn btn button-secondary" href="{cancel_href}">{btn_cancel}</a>
    <span id="assignments_without_changes_alert" style="display:none; margin-{dir_left}: 50px;">{note_unchanged}</span>
  </div>
</form>
<div id="prevented-new-assignment-in-closed-period" style="display:none;">
  <h4>{msg_closed}</h4>
</div>

<div id="prevented-grading-ungradeable-submission" style="display:none;">
  <h4>{msg_ungradeable}</h4>
</div>

<div id="prevented_changing_read_only_column" style="display:none;">
  <h4>{msg_readonly}</h4>
</div>

<style>
  /*keep this here because jquery.rule needs it to stick in dynamic styles for the slick.grid to keep all of the columns the same width*/
</style>"#
    );

    let page = ctx.page(Page {
        title: Some(title),
        css_bundles: vec!["slickgrid", "gradebook_uploads"],
        js_bundles: vec!["gradebook_uploads"],
        env,
        context_in_env: true,
        content,
        ..Default::default()
    });
    page::render(req, shell, page).await
}

async fn render_new_with_error(
    req: &Req,
    shell: &Shell,
    ctx: CourseShell,
    no_file_message: &str,
) -> Result<Response, Fallback> {
    let l = shell.locale.as_str();
    let course_id = ctx.course.id;
    let course_name = ctx.course.name.as_deref().unwrap_or("");
    let upload_gb = crate::i18n::t_inferred(l, "Upload Gradebook", &[]);
    let title = crate::i18n::join_title(l, &[&upload_gb, course_name]);
    let import_lbl = crate::i18n::t_inferred(l, "Import", &[]);
    let instui_nav = shell.flag(Owner::Root, "instui_nav");
    let crumbs = if instui_nav {
        vec![
            Crumb::link(
                crate::i18n::t_inferred(l, "Grades", &[]),
                format!("/courses/{course_id}/grades"),
            ),
            Crumb::text(import_lbl.clone()),
        ]
    } else {
        vec![]
    };
    let heading = if instui_nav {
        format!(
            "<h1 class=\"ic-Action-header__Heading ic-Action-header-title\">{}</h1>",
            html_escape(&import_lbl)
        )
    } else {
        format!(
            "<h1 class=\"ic-Action-header__Heading\">{}</h1>",
            html_escape(&title)
        )
    };
    let csrf_input = if req.ctx.csrf.protect {
        format!(
            r#"<input type="hidden" name="authenticity_token" value="{}" autocomplete="off" />"#,
            html_escape(&masked_csrf(&req.ctx.csrf.token))
        )
    } else {
        String::new()
    };
    let choose_csv = html_escape(&crate::i18n::t_inferred(l, "Choose a CSV file to upload:", &[]));
    let guide_url = html_escape(super::pages::instructor_import_grades_url(l));
    let csv_help = html_escape(&crate::i18n::t_inferred(l, "What should the CSV file look like?", &[]));
    let upload_data = html_escape(&crate::i18n::t_inferred(l, "Upload Data", &[]));
    let msg_esc = html_escape(no_file_message);
    let content = format!(
        r#"<div class="grid-row">
  <div class="col-xs-12 col-md-8">

    <div class="ic-Action-header" style="margin-bottom: 2.25rem">
      <div class="ic-Action-header__Primary">
      {heading}
      </div>
    </div>

    <form class="ic-Form-group" id="new_gradebook_upload" title="{choose_csv}" enctype="multipart/form-data" action="/courses/{course_id}/gradebook_uploads" accept-charset="UTF-8" method="post"><input name="utf8" type="hidden" value="&#x2713;" autocomplete="off" />{csrf_input}
      <p style="margin-top: 0">
        <a class="icon-question" target="_blank" href="{guide_url}">{csv_help}</a>
      </p>
      <div class="ic-Form-control">
        <label class="ic-Label" for="gradebook_upload_uploaded_data">{choose_csv}</label>
        <input class="ic-Input" type="file" name="gradebook_upload[uploaded_data]" id="gradebook_upload_uploaded_data" />
      </div>

      <p
        class="ic-Form-message ic-Form-message--error"
        style="color: #E62429; margin: 0; display: flex; align-items: center;"
        role="alert"
        aria-live="assertive"
      >
        <i class="icon-warning icon-Solid" aria-hidden="true" style="margin-right: 4px"></i>
        {msg_esc}
      </p>

      <div class="ic-Form-actions">
        <input type="submit" name="commit" value="{upload_data}" class="Button Button--primary" data-disable-with="{upload_data}" />
      </div>
</form>  </div>
</div>"#
    );

    let page = ctx.page(Page {
        title: Some(title),
        crumbs,
        context_in_env: true,
        js_env_from_view: true,
        content,
        ..Default::default()
    });
    page::render(req, shell, page).await
}

fn html_escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            _ => out.push(c),
        }
    }
    out
}
