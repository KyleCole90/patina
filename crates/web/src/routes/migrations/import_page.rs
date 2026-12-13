//! `GET /courses/:course_id/content_migrations` (`content_migrations#index`,
//! HTML) for both the InstUI redesign (`instui_for_import_page` on) and the
//! legacy page (`instui_for_import_page` off).

use axum::Router;
use axum::extract::{Path, Request, State};
use axum::response::Response;
use axum::routing::get;
use canvas_db::PgPool;
use canvas_db::feature_flags::ContextRef;
use canvas_db::migrations_rows as db;
use canvas_flags::{Env, Target};
use canvas_policy::Policy;
use canvas_policy::ids::{AccountId, UserId};
use canvas_policy::load::{Scope, load};
use serde_json::{Map, Value, json};

use super::content_migrations::{check_pre_processing_timeout, serialize_content_migrations_core};
use super::{parse_yaml_doc, yval_truthy};
use crate::AppState;
use crate::api::Fallback;
use crate::page::env_helpers::insert_tutorial_js_env;
use crate::page::{CourseShell, Page, Shell};
use crate::policy_flags::PolicyFlags;
use crate::routes::ported;

pub fn routes() -> Router<AppState> {
    Router::new().route("/courses/{course_id}/content_migrations", ported(get(index_html)))
}

async fn index_html(State(app): State<AppState>, Path(raw_cid): Path<String>, req: Request) -> Response {
    let headers = req.headers().clone();
    crate::page::serve(app, req, move |req| index_page(req, raw_cid, headers)).await
}

fn legacy_content(locale: &str) -> String {
    let uploading = crate::redirect::html_escape(&crate::i18n::t_inferred(locale, "Uploading...", &[]));
    format!(
        "  <form id=\"migrationConverterContainer\" class=\"form-horizontal\"></form>\n\
  <div id=\"migration_upload_progress_container\" style=\"width: 100%; display: none;\">\n\
    <div style=\"display: flex;\">\n\
      <span>{uploading}&ensp;</span>\n\
      <span id=\"migration_upload_progress_bar\" style=\"flex-grow: 1;\"></span>\n\
    </div>\n\
  </div>\n\
  <div id=\"progress\" class=\"span10\"></div>"
    )
}

async fn index_page(
    mut req: crate::page::Req,
    raw_cid: String,
    headers: axum::http::HeaderMap,
) -> Result<Response, Fallback> {
    req.ctx.localized = true;
    // require_user (a logged-out viewer falls back here), then the context
    let shell = Shell::load(&req).await?;
    let cid = match crate::routes::courses::page_course_id(&req, &raw_cid, &headers, None).await? {
        Ok(id) => id,
        Err(res) => return Ok(res),
    };
    let pool = req.ctx.app.db.default_pool();
    let extra = &[
        "manage_course_content_add",
        "manage_course_content_edit",
        "manage_course_content_delete",
        "manage",
    ];
    let ctx = CourseShell::load_any_root(&req, &shell, cid, extra).await?;
    let zone = shell.zone()?;
    // `authorized_action(@context, @current_user, GRANULAR_MANAGE_COURSE_CONTENT_PERMISSIONS)`
    if !(ctx.can("manage_course_content_add")
        || ctx.can("manage_course_content_edit")
        || ctx.can("manage_course_content_delete"))
    {
        return Err(Fallback::unauthorized_at(crate::page::error_pages::ErrorAt::new("Course", cid, None)));
    }

    let fenv = Env {
        pool,
        registry: &req.ctx.app.flags,
        site_admin_id: Some(shell.site_admin),
        domain_root_account_id: Some(shell.root.id),
        local: req.ctx.app.test_mode,
    };
    let site_admin = target(&fenv, ContextRef::Account(shell.site_admin)).await?;
    let instui = fenv.feature_enabled(&site_admin, "instui_for_import_page").await?;

    let course = canvas_db::page_env_store::course_env(pool, cid)
        .await?
        .ok_or(Fallback::NOT_FOUND)?;
    // `QUESTION_BANKS`: each bank `as_json` with its root key; the nested
    // ids stay numbers
    let question_banks: Vec<Value> = db::course_question_banks_active(pool, cid)
        .await?
        .into_iter()
        .map(|(id, title)| json!({ "assessment_question_bank": { "title": title, "id": id } }))
        .collect();

    let now = req.ctx.clock.now_naive();
    // `Folder.root_folders(@context)`
    canvas_db::files_store::get_or_create_root_folder(pool, "Course", cid, course.root_account_id, now).await?;
    let folder_options = folder_options(pool, cid).await?;

    let (quota, used) = canvas_db::files_store::get_quota(pool, "Course", cid, Some(shell.site_admin)).await?;
    let upload_limit = (quota - used).max(0);

    let course_t = target(&fenv, ContextRef::Course(cid)).await?;
    let root_t = target(&fenv, ContextRef::Account(course.root_account_id)).await?;
    let quizzes_next = fenv.feature_enabled(&course_t, "quizzes_next").await?;
    let chain = canvas_db::page_env_store::account_chain_settings(pool, course.account_id).await?;
    let account_ids: Vec<i64> = chain.iter().map(|a| a.id).collect();
    let quizzes_next_enabled =
        quizzes_next && canvas_db::lti_rows::has_quiz_lti_tool(pool, cid, &account_ids).await?;
    let nq_migration_flag = fenv.feature_enabled(&root_t, "new_quizzes_migration").await?;
    let nq_migration =
        fenv.feature_allowed(&root_t, "quizzes_next").await? && nq_migration_flag;
    let require_migration = fenv.feature_enabled(&root_t, "require_migration_to_new_quizzes").await?;
    let migration_default =
        fenv.feature_enabled(&root_t, "migrate_to_new_quizzes_by_default").await? || require_migration;
    let unattached_bank = quizzes_next
        && nq_migration_flag
        && fenv.feature_enabled(&site_admin, "new_quizzes_bank_migrations").await?
        && fenv.feature_enabled(&site_admin, "new_quizzes_unattached_bank_migrations").await?;

    let blueprint_eligible = db::blueprint_eligible(pool, cid).await?;
    let me = UserId(shell.user.id);
    let (show_bp, is_site_admin) = if blueprint_eligible || !instui {
        let account = AccountId(course.account_id);
        let facts = load(
            pool,
            &Scope {
                users: vec![me],
                accounts: vec![
                    AccountId(shell.root.id),
                    AccountId(course.root_account_id),
                    AccountId(shell.site_admin),
                    account,
                ],
                courses: vec![],
            },
        )
        .await?;
        let mut pf = PolicyFlags::new(&req.ctx.app.flags);
        pf.settle(&fenv, |f| {
            let p = Policy::new(&facts, f, now);
            let bp = if blueprint_eligible {
                let a = p.account(account);
                p.grants(a, Some(me), "manage_courses_admin") && p.grants(a, Some(me), "manage_master_courses")
            } else {
                false
            };
            let sa = p.grants(p.account(AccountId(shell.site_admin)), Some(me), "read");
            (bp, sa)
        })
        .await?
    } else {
        (false, false)
    };

    let expire_days: i64 = db::setting_value(pool, "content_migrations_expire_after_days")
        .await?
        .and_then(|s| s.trim().parse().ok())
        .unwrap_or(30);
    let show_select = show_course_copy_dropdown(pool, shell.user.id).await?;
    let missing_policy = db::course_missing_policy_enabled(pool, cid).await?;

    let l = shell.locale.as_str();
    let mut env = Map::new();
    let content = if instui {
        env.insert("COURSE_ID".into(), json!(cid));
        env.insert("UPLOAD_LIMIT".into(), json!(upload_limit));
        env.insert("QUESTION_BANKS".into(), Value::Array(question_banks));
        env.insert("SHOW_BP_SETTINGS_IMPORT_OPTION".into(), json!(show_bp));
        env.insert("QUIZZES_NEXT_ENABLED".into(), json!(quizzes_next_enabled));
        env.insert("NEW_QUIZZES_IMPORT".into(), json!(quizzes_next));
        env.insert("NEW_QUIZZES_MIGRATION".into(), json!(nq_migration));
        env.insert("NEW_QUIZZES_MIGRATION_DEFAULT".into(), json!(migration_default));
        env.insert("NEW_QUIZZES_MIGRATION_REQUIRED".into(), json!(require_migration));
        env.insert("NEW_QUIZZES_UNATTACHED_BANK_MIGRATIONS".into(), json!(unattached_bank));
        env.insert("CONTENT_MIGRATIONS_EXPIRE_DAYS".into(), json!(expire_days));
        // `datetime_string(date, :verbose)` in `Time.zone`
        env.insert("OLD_START_DATE".into(), json!(course.start_at.map(|dt| crate::i18n::datetime_string_verbose(l, zone.utc_to_local(dt)))));
        env.insert("OLD_END_DATE".into(), json!(course.conclude_at.map(|dt| crate::i18n::datetime_string_verbose(l, zone.utc_to_local(dt)))));
        env.insert("SHOW_SELECT".into(), json!(show_select));
        env.insert("MISSING_POLICY_ENABLED".into(), json!(missing_policy));
        "<div id=\"instui_content_migrations\"></div>".to_string()
    } else {
        let tools = super::content_migrations::migration_selection_tool_rows(
            &req.ctx,
            "Course",
            cid,
            Some(cid),
            &account_ids,
            course.root_account_id,
            l,
        )
        .await?;
        let per_page: i64 = req
            .params
            .get("per_page")
            .and_then(|s| s.parse::<i64>().ok())
            .unwrap_or(10)
            .clamp(1, 100);
        let page_num: i64 = req
            .params
            .get("page")
            .and_then(|s| s.parse::<i64>().ok())
            .unwrap_or(1)
            .max(1);
        let offset = (page_num - 1) * per_page;
        let (mut rows, _total) =
            db::list_content_migrations(pool, "Course", cid, per_page, offset).await?;
        for r in &mut rows {
            check_pre_processing_timeout(pool, r, now).await?;
        }
        rows.retain(|m| {
            !parse_yaml_doc(m.migration_settings.as_deref())
                .is_some_and(|v| yval_truthy(v.get("hide_from_index")))
        });
        let origin = req.base_url();
        let migrations_json = serialize_content_migrations_core(
            &req.ctx.app,
            &fenv,
            shell.site_admin,
            shell.root.id,
            Some(shell.user.id),
            is_site_admin,
            &origin,
            now,
            &rows,
            None,
            &[],
        )
        .await?;
        let l = shell.locale.as_str();
        let mut select_options = vec![
            json!({ "label": crate::i18n::t(l, "course_copy_file_description", "Copy a Canvas Course", &[]), "id": "course_copy_importer" }),
            json!({ "label": crate::i18n::t(l, "canvas_cartridge_file_description", "Canvas Course Export Package", &[]), "id": "canvas_cartridge_importer" }),
            json!({ "label": crate::i18n::t(l, "zip_file_file_description", "Unzip .zip file into folder", &[]), "id": "zip_file_importer" }),
            json!({ "label": crate::i18n::t(l, "common_cartridge_file_description", "Common Cartridge 1.x Package", &[]), "id": "common_cartridge_importer" }),
            json!({ "label": crate::i18n::t(l, "m2c_file_description", "Moodle 1.9/2.x", &[]), "id": "moodle_converter" }),
            json!({ "label": crate::i18n::t(l, "qti_file_description", "QTI .zip file", &[]), "id": "qti_converter" }),
        ];
        for t in &tools {
            let s = canvas_policy::facts::Settings::parse(t.settings.as_deref());
            select_options.push(json!({
                "id": format!("context_external_tool_{}", t.id),
                "label": crate::page::rce::label_for_lang(t, &s, "migration_selection", l),
            }));
        }
        let external_tools = if tools.is_empty() {
            Vec::new()
        } else {
            // `external_tools_json(external_tools, @context, @current_user, session)`
            let call = crate::api::Call {
                ctx: req.ctx.clone(),
                params: req.params.clone(),
                enc: crate::api::Encoding::default(),
                origin: origin.clone(),
            };
            let e = crate::routes::lti::Env::new(&call).await?;
            let ids: Vec<i64> = tools.iter().map(|t| t.id).collect();
            let mut rows = canvas_db::lti_rows::find_external_tools_by_ids(pool, &ids).await?;
            rows.sort_by_key(|r| ids.iter().position(|&i| i == r.id));
            let mut placements: std::collections::HashMap<i64, Vec<String>> = std::collections::HashMap::new();
            for (tid, p) in canvas_db::lti_rows::placements_for_tools(pool, &ids).await? {
                placements.entry(tid).or_default().push(p);
            }
            crate::routes::lti::serialize_tools(&e, &rows, &placements, course.account_id, course.root_account_id)
                .await?
        };
        let select_options = Value::Array(select_options);
        env.insert("EXTERNAL_TOOLS".into(), Value::Array(external_tools));
        env.insert("UPLOAD_LIMIT".into(), json!(upload_limit));
        env.insert("SELECT_OPTIONS".into(), select_options);
        env.insert("QUESTION_BANKS".into(), Value::Array(question_banks));
        env.insert("COURSE_ID".into(), json!(cid));
        env.insert("CONTENT_MIGRATIONS".into(), Value::Array(migrations_json));
        env.insert("OLD_START_DATE".into(), json!(course.start_at.map(|dt| crate::i18n::datetime_string_verbose(l, zone.utc_to_local(dt)))));
        env.insert("OLD_END_DATE".into(), json!(course.conclude_at.map(|dt| crate::i18n::datetime_string_verbose(l, zone.utc_to_local(dt)))));
        env.insert("SHOW_SELECT".into(), json!(show_select));
        env.insert("CONTENT_MIGRATIONS_EXPIRE_DAYS".into(), json!(expire_days));
        env.insert("QUIZZES_NEXT_ENABLED".into(), json!(quizzes_next_enabled));
        env.insert("NEW_QUIZZES_IMPORT".into(), json!(quizzes_next));
        env.insert("NEW_QUIZZES_MIGRATION".into(), json!(nq_migration));
        env.insert("NEW_QUIZZES_MIGRATION_DEFAULT".into(), json!(migration_default));
        env.insert("NEW_QUIZZES_MIGRATION_REQUIRED".into(), json!(require_migration));
        env.insert("NEW_QUIZZES_UNATTACHED_BANK_MIGRATIONS".into(), json!(unattached_bank));
        env.insert("BLUEPRINT_ELIGIBLE_IMPORT".into(), json!(blueprint_eligible));
        env.insert("SHOW_BP_SETTINGS_IMPORT_OPTION".into(), json!(show_bp));
        env.insert("MISSING_POLICY_ENABLED".into(), json!(missing_policy));
        legacy_content(l)
    };

    insert_tutorial_js_env(&mut env, pool, &fenv, &shell, true, ctx.can("manage")).await?;
    env.insert("FOLDER_OPTIONS".into(), json!(folder_options));

    let l = shell.locale.as_str();
    let import_title = crate::i18n::t(l, "content_migrations.index.page_title", "Import Content", &[]);
    let title = crate::i18n::join_title(l, &[&import_title, course.name.as_deref().unwrap_or("")]);
    let page = ctx.page(Page {
        title: Some(title),
        deferred_js_bundles: vec!["content_migrations"],
        css_bundles: vec!["content_migrations"],
        env,
        raw_env_keys: vec!["QUESTION_BANKS"],
        context_in_env: true,
        content,
        ..Page::default()
    });
    crate::page::render(&req, &shell, page).await
}

/// `should_show_course_copy_dropdown`.
async fn show_course_copy_dropdown(pool: &PgPool, user_id: i64) -> Result<bool, Fallback> {
    let admin = db::user_has_adminable_accounts(pool, user_id).await?;
    if admin {
        return Ok(false);
    }
    // `manageable_courses(include_concluded: true).count`; with no active
    // admin row the account half of the union is empty.
    let count = db::enrollment_manageable_course_count(pool, user_id).await?;
    Ok(count <= 100)
}

/// `folders_as_options(root_folders, all_folders: @context.active_folders.by_position)`:
/// one `<option>` per folder, depth-first, joined into one string.
async fn folder_options(pool: &PgPool, cid: i64) -> Result<String, Fallback> {
    let rows = db::course_active_folders_by_name(pool, cid).await?;
    fn walk(rows: &[(i64, String, Option<i64>, Option<i32>)], parent: Option<i64>, depth: usize, out: &mut String) {
        for (id, name, _, _) in rows.iter().filter(|r| r.2 == parent) {
            out.push_str("<option value=\"");
            out.push_str(&id.to_string());
            out.push_str("\">");
            out.push_str(&"&nbsp;".repeat(3 * depth));
            if depth > 0 {
                out.push_str("- ");
            }
            out.push_str(&crate::redirect::html_escape(name));
            out.push_str("</option>");
            walk(rows, Some(*id), depth + 1, out);
        }
    }
    let mut out = String::new();
    walk(&rows, None, 0, &mut out);
    Ok(out)
}

async fn target(fenv: &Env<'_>, c: ContextRef) -> Result<Target, Fallback> {
    Ok(Target::existing(fenv, c).await?)
}
