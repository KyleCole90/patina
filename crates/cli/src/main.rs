//! Opt-in Canvas tasks. Run from the application root.
mod maintenance;
mod schema;
mod seed;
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

fn run(task: &str) -> Result<()> {
    if let Some(action) = task.strip_prefix("spec:server:") {
        return maintenance::spec_server(action);
    }
    if let Some(args) = task
        .strip_prefix("canvas:upload_sentry_sourcemaps[")
        .and_then(|a| a.strip_suffix(']'))
    {
        return maintenance::sentry(args);
    }
    match task {
        "canvas:seed_consul" => seed::consul(),
        "canvas:seed_vault" => seed::vault(),
        "graphql:schema" => schema::generate(),
        "canvas:upload_sentry_sourcemaps" => maintenance::sentry(""),
        "css:styleguide" => maintenance::styleguide(),
        "lint:render_json" => maintenance::lint(),
        "remove_schema_signature" | "remove_schema_sig" => maintenance::remove_signature(),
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
    let [task] = args.as_slice() else {
        eprintln!("Usage: canvas TASK");
        return ExitCode::FAILURE;
    };
    match run(task) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("{e}");
            ExitCode::FAILURE
        }
    }
}
