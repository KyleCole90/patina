//! `Quizzes::QuizzesController#render_ams_service`: with the AMS integration
//! on (`ams_integration_enabled?`), `index` and `show` render the AMS mount
//! point instead of the quiz pages, without authorizing anything.

use axum::response::Response;
use canvas_db::feature_flags::ContextRef;
use canvas_flags::{Env as FlagEnv, Target};
use serde_json::{Map, Value, json};

use crate::api::Fallback;
use crate::page::{self, CourseShell, Crumb, Page, Req, Shell};

/// `ams_integration_enabled?`: the root account's `ams_root_account_integration`
/// and the course's `ams_course_integration`.
pub(super) async fn enabled(req: &Req, course_id: i64, root_account_id: i64) -> Result<bool, Fallback> {
    let pool = req.ctx.app.db.default_pool();
    let site_admin = canvas_db::accounts::special(pool, "site_admin").await?.map(|a| a.id);
    let fenv = FlagEnv {
        pool,
        registry: &req.ctx.app.flags,
        site_admin_id: site_admin,
        domain_root_account_id: Some(req.ctx.domain_root_account.id),
        local: req.ctx.app.test_mode,
    };
    let root = Target::existing(&fenv, ContextRef::Account(root_account_id)).await?;
    if !fenv.feature_enabled(&root, "ams_root_account_integration").await? {
        return Ok(false);
    }
    let course = Target::existing(&fenv, ContextRef::Course(course_id)).await?;
    Ok(fenv.feature_enabled(&course, "ams_course_integration").await?)
}

/// The before actions (`rce_js_env`, the crumb, the tab and, for `show`,
/// `set_download_submission_dialog_title`), then `render_ams_service`.
pub(super) async fn render(req: &Req, course_id: i64, show: bool) -> Result<Response, Fallback> {
    let shell = if req.ctx.login.is_some() { Shell::load(req).await? } else { Shell::load_anonymous(req).await? };
    let ctx = CourseShell::load_any_root(
        req,
        &shell,
        course_id,
        &["read", "manage_files_add", "manage_files_edit", "read_as_admin", "manage_assignments_edit", "manage_outcomes", "use_student_view"],
    )
    .await?;
    let pool = req.ctx.app.db.default_pool();
    let course_env = canvas_db::page_env_store::course_env(pool, course_id).await?.ok_or(Fallback::NOT_FOUND)?;
    let l = shell.locale.as_str();

    let mut env = Map::new();
    let account_chain = canvas_db::page_env_store::account_chain_settings(pool, ctx.course.account_id).await?;
    page::rce::insert_rce_js_env(
        &mut env,
        &page::rce::RceInputs {
            pool,
            test_mode: req.ctx.app.test_mode,
            domain: &req.host,
            has_user: req.ctx.login.is_some(),
            context: page::rce::RceContext::Course {
                account_id: ctx.course.account_id,
                can_upload_files: ctx.can("manage_files_add"),
                can_edit_files: ctx.can("manage_files_edit"),
                read_as_admin: ctx.can("read_as_admin"),
                files_tab_enabled: ctx.tab_enabled(page::nav::TAB_FILES),
            },
            account_chain: Some(&account_chain),
        },
    )
    .await?;
    if show {
        env.insert(
            "SUBMISSION_DOWNLOAD_DIALOG_TITLE".into(),
            json!(crate::i18n::t(
                l,
                "quizzes.download_all_quiz_file_upload_submissions",
                "Download All Quiz File Upload Submissions",
                &[]
            )),
        );
    }
    let quizzes_url = format!("/courses/{course_id}/quizzes");
    env.insert("context_url".into(), json!(quizzes_url));
    env.insert("PERMISSIONS".into(), json!({ "manage_rubrics": ctx.can("manage_assignments_edit") }));
    insert_enhanced_rubrics_context(req, &shell, &ctx, &course_env, &mut env).await?;

    let cfg = crate::routes::misc::private_yaml_config(pool, req.ctx.app.test_mode, "ams.yml").await;
    let get = |k: &str| cfg.get(k).cloned().unwrap_or(Value::Null);
    let student_view_button = (ctx.can("use_student_view") && !ctx.tab_hidden(page::nav::TAB_QUIZZES))
        .then(|| format!("/courses/{course_id}/student_view/1"));
    let p = ctx.page(Page {
        crumbs: vec![Crumb::link(crate::i18n::t(l, "crumbs.quizzes", "Quizzes", &[]), quizzes_url)],
        active_tab: Some("quizzes".into()),
        student_view_button,
        css_bundles: vec!["enhanced_rubrics"],
        body_classes: vec!["full-width padless-content"],
        remotes: Some(json!({ "ams": { "launch_url": get("launch_url"), "api_url": get("api_url") } })),
        env,
        content: r#"<div id="ams_container"></div>"#.into(),
        ..Page::default()
    });
    page::render(req, &shell, p).await
}

/// `enhanced_rubrics_context_js_env` without an assignment:
/// `Rubric.enhanced_rubrics_assignments_enabled?(@context)` (site admin's
/// `enhanced_rubrics_assignments` and the course's `enhanced_rubrics`).
async fn insert_enhanced_rubrics_context(
    req: &Req,
    shell: &Shell,
    ctx: &CourseShell,
    course_env: &canvas_db::page_env_store::CourseEnvRow,
    env: &mut Map<String, Value>,
) -> Result<(), Fallback> {
    let pool = req.ctx.app.db.default_pool();
    let fenv = FlagEnv {
        pool,
        registry: &req.ctx.app.flags,
        site_admin_id: Some(shell.site_admin),
        domain_root_account_id: Some(shell.root.id),
        local: req.ctx.app.test_mode,
    };
    let site_admin = Target::existing(&fenv, ContextRef::Account(shell.site_admin)).await?;
    let course = Target::existing(&fenv, ContextRef::Course(ctx.course.id)).await?;
    if !(fenv.feature_enabled(&site_admin, "enhanced_rubrics_assignments").await?
        && fenv.feature_enabled(&course, "enhanced_rubrics").await?)
    {
        return Ok(());
    }
    let root = Target::existing(&fenv, ContextRef::Account(course_env.root_account_id)).await?;
    let mastery_scales = fenv.feature_enabled(&root, "account_level_mastery_scales").await?;
    let ai_rubrics = fenv.feature_enabled(&course, "ai_rubrics").await?;
    let root_group = super::question_banks::root_outcome_group_json(
        req,
        "Course",
        ctx.course.id,
        course_env.name.as_deref().unwrap_or(""),
        course_env.root_account_id,
        ctx.can("manage_outcomes"),
    )
    .await?;
    env.insert("ACCOUNT_LEVEL_MASTERY_SCALES".into(), json!(mastery_scales));
    env.insert("COURSE_ID".into(), json!(ctx.course.id));
    env.insert("ai_rubrics_enabled".into(), json!(ai_rubrics));
    // no assignment: not a valid self-assessment type
    env.insert("rubric_self_assessment_ff_enabled".into(), json!(false));
    env.insert("ROOT_OUTCOME_GROUP".into(), root_group);
    Ok(())
}
