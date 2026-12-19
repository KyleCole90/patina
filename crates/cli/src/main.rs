//! Opt-in Canvas tasks. Run from the application root.
mod admin;
mod assets;
mod audit;
mod brands;
mod cdn;
mod columns;
mod counts;
mod maintenance;
mod partitions;
mod quizzes;
mod schema;
mod seed;
mod setup;
mod spec;
mod styleguide;
mod translations;

use std::{
    env,
    process::{Command, ExitCode},
};

type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;

fn yarn(script: &str) -> Result<()> {
    if !Command::new("yarn")
        .args(["run", script])
        .status()?
        .success()
    {
        return Err(format!("{script} failed").into());
    }
    Ok(())
}

fn database(task: &str, arg: Option<&str>) -> Result<()> {
    let environment = env::var("RAILS_ENV").unwrap_or_else(|_| "development".into());
    let cfg = canvas_db::DbConfig::from_lookup(|key| {
        if key == "CANVAS_DATABASE_TEST" {
            env::var(format!("CANVAS_DATABASE_{}", environment.to_uppercase()))
                .ok()
                .or_else(|| Some(format!("canvas_{environment}")))
        } else {
            env::var(key).ok()
        }
    })?;
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?
        .block_on(async {
            let pool = sqlx::PgPool::connect(&cfg.url).await?;
            match task {
                "lti:local_vs_binding_diffs" => audit::report(&pool, arg).await,
                "brand_configs:write" | "brand_configs:generate_and_upload_all" => {
                    brands::generate(&pool, task == "brand_configs:generate_and_upload_all").await
                }
                "db:initial_setup" => setup::initial(&pool, &cfg.url, &environment).await,
                "db:create_user" => setup::create_user(&pool).await,
                "canvas:quizzes:generate_events_from_snapshots" => {
                    quizzes::generate(&pool, arg).await
                }
                "db:nuke" => setup::nuke(&pool).await,
                "canvas:quizzes:dump_events" => quizzes::dump(&pool, arg.unwrap_or_default()).await,
                "canvas:quizzes:create_event_partitions" => partitions::create(&pool).await,
                "get" | "set" | "clear" => columns::run(&pool, task, arg.unwrap_or_default()).await,
                _ => setup::run(&pool, &cfg.url, task).await,
            }
        })
}

fn ruby_tool(script: &str, mode: &str, args: &[String]) -> Result<()> {
    let status = Command::new("bundle")
        .args(["exec", "ruby", "-e", script, "--", mode])
        .args(args)
        .status()?;
    if !status.success() {
        return Err(format!("{mode} failed").into());
    }
    Ok(())
}

fn run(task: &str) -> Result<()> {
    if let Some(args) = task.strip_suffix(']').and_then(|s| s.split_once('[')) {
        let (name, values) = args;
        if let Some(action @ ("get" | "set" | "clear")) = name
            .strip_prefix("db:")
            .and_then(|s| s.strip_suffix("_ignored_columns"))
        {
            return database(action, Some(values));
        }
        if matches!(
            name,
            "canvas:quizzes:dump_events" | "canvas:quizzes:generate_events_from_snapshots"
        ) {
            return database(name, Some(values));
        }
        if name == "doc:openapi" {
            let path = (!values.is_empty()).then(|| std::path::Path::new(values));
            return Ok(canvas_docs::run_doc_openapi(&env::current_dir()?, path)?);
        }
        if matches!(name, "i18n:import" | "i18n:autoimport") {
            let params = values.split(',').map(str::to_owned).collect::<Vec<_>>();
            return translations::import(&params, name == "i18n:autoimport");
        }
    }
    if let Some(path) = task
        .strip_prefix("lti:local_vs_binding_diffs[")
        .and_then(|s| s.strip_suffix(']'))
    {
        return database(
            "lti:local_vs_binding_diffs",
            Some(path).filter(|p| !p.is_empty()),
        );
    }
    if let Some(action) = task.strip_prefix("spec:server:") {
        return maintenance::spec_server(action);
    }
    if let Some(args) = task
        .strip_prefix("canvas:upload_sentry_sourcemaps[")
        .and_then(|a| a.strip_suffix(']'))
    {
        return maintenance::sentry(args);
    }
    if let Some(dir) = task
        .strip_prefix("coverage:report[")
        .and_then(|a| a.strip_suffix(']'))
    {
        return spec::coverage(dir);
    }
    if task == "coverage:report" {
        return spec::coverage("tmp/coverage/canvas__*/**");
    }
    if matches!(task, "spec" | "default") {
        return spec::run(task, None);
    }
    if task == "spec:statsetup" {
        return spec::stats();
    }
    if let Some(selector) = task.strip_prefix("spec:") {
        if let Some(files) = selector
            .strip_prefix("selenium_non_parallel[")
            .and_then(|a| a.strip_suffix(']'))
        {
            return spec::run("selenium_non_parallel", Some(files));
        }
        return spec::run(selector, None);
    }
    match task {
        "canvas:compile_assets" | "canvas:compile_assets_dev" => {
            assets::compile(task.ends_with("_dev"))
        }
        "doc:api" => Ok(canvas_docs::run_doc_api(&env::current_dir()?)?),
        "doc:openapi" => Ok(canvas_docs::run_doc_openapi(&env::current_dir()?, None)?),
        "i18n:import" => translations::import(&[], false),
        "i18n:autoimport" => translations::import(&[], true),
        "i18n:lock" => translations::lock(&[]),
        "i18n:generate_lolz" => {
            translations::extract("extract")?;
            translations::generate_lolz_from_en_yml()
        }
        "db:generate_security_key" => setup::generate_security_key(),
        "db:initial_setup"
        | "db:configure_admin"
        | "db:create_user"
        | "canvas:quizzes:generate_events_from_snapshots"
        | "db:nuke"
        | "db:configure_account_name"
        | "db:configure_statistics_collection"
        | "db:load_initial_data"
        | "db:load_environment"
        | "db:reset_encryption_key_hash"
        | "db:create_default_accounts"
        | "db:load_notifications"
        | "db:evaluate_notification_templates"
        | "db:configure_default_settings"
        | "db:generate_data"
        | "ci:discard_past_quiz_event_partitions"
        | "canvas:quizzes:create_event_partitions" => database(task, None),
        "canvas:seed_consul" => seed::consul(),
        "canvas:seed_vault" => seed::vault(),
        "brand_configs:write"
        | "brand_configs:generate_and_upload_all"
        | "lti:local_vs_binding_diffs" => database(task, None),
        "canvas:cdn:upload_to_s3" => cdn::push(),
        "css:compile" => {
            brands::save_defaults()?;
            yarn("build:css")
        }
        "graphql:schema" => schema::generate(),
        "canvas:upload_sentry_sourcemaps" => maintenance::sentry(""),
        "css:styleguide" => styleguide::run(),
        "lint:render_json" => maintenance::lint(),
        "remove_schema_signature" | "remove_schema_sig" => maintenance::remove_signature(),
        "i18n:i18n_environment" => translations::extract("environment"),
        "i18n:export" => translations::export(),
        "i18n:check_rb" => translations::extract("check"),
        "i18n:check" => translations::check(),
        "i18n:extract" | "i18n:generate" => translations::extract("extract"),
        "i18n:check_js" => {
            println!("JS/HBS...");
            yarn("i18n:check")
        }
        "i18n:extract_js" => yarn("i18n:extract"),
        "i18n:generate_js" => {
            if env::var("I18N_JS_PRECOMPILED").as_deref() != Ok("1") {
                run("i18n:extract_js")?;
            }
            translations::generate()
        }
        _ => Err(format!("Unknown task {task}").into()),
    }
}

fn main() -> ExitCode {
    let args: Vec<_> = env::args().skip(1).collect();
    if let [task, separator, keys @ ..] = args.as_slice()
        && task == "i18n:lock"
        && separator == "--"
    {
        return finish(translations::lock(keys));
    }
    let [task] = args.as_slice() else {
        eprintln!("Usage: canvas TASK");
        return ExitCode::FAILURE;
    };
    finish(run(task))
}

fn finish(result: Result<()>) -> ExitCode {
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("{e}");
            ExitCode::FAILURE
        }
    }
}
