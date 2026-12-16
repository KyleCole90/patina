//! Dependencies and build switches from canvas:compile_assets.
use crate::{Result, run, yarn};
use std::{env, process::Command, time::Instant};

fn install() -> Result<()> {
    for tool in ["node", "yarn"] {
        let version = Command::new(tool).arg("-v").output()?;
        let path = Command::new("which").arg(tool).output()?;
        println!(
            "{tool} is: {} ({})",
            String::from_utf8(version.stdout)?.trim(),
            String::from_utf8(path.stdout)?.trim()
        );
    }
    let mut cmd = Command::new("yarn");
    cmd.args(["install", "--frozen-lockfile", "--production=false"]);
    if cmd.status()?.success() || cmd.args(["--network-concurrency", "1"]).status()?.success() {
        return Ok(());
    }
    Err("error running yarn install".into())
}

fn step(name: &str) -> Result<f64> {
    println!("--> Starting: '{name}'");
    let start = Instant::now();
    match name {
        "js:yarn_install" => install()?,
        "js:gulp_rev" => {
            if !Command::new("yarn")
                .args(["run", "gulp", "rev"])
                .status()?
                .success()
            {
                return Err("error running gulp rev".into());
            }
        }
        "js:webpack_development" | "js:webpack_production" => {
            let mode = name.trim_start_matches("js:webpack_");
            println!("--> Building {} webpack bundles", mode.to_uppercase());
            // The final webpack invocation determines the task status.
            let _ = yarn("graphql:codegen");
            let _ = yarn("build:packages");
            yarn(&format!("webpack-{mode}"))?;
        }
        _ => run(name)?,
    }
    let seconds = start.elapsed().as_secs_f64();
    println!("--> Finished: '{name}' in {}s", rounded(seconds));
    Ok(seconds)
}

fn rounded(value: f64) -> String {
    format!("{:?}", (value * 100.0).round() / 100.0)
}

fn batches(dev: bool) -> Vec<Vec<&'static str>> {
    let enabled = |var| env::var(var).as_deref() != Ok("0");
    let mut chain = Vec::new();
    if !dev && enabled("COMPILE_ASSETS_NPM_INSTALL") {
        chain.push(vec!["js:yarn_install"]);
    }
    if enabled("RAILS_LOAD_ALL_LOCALES") {
        chain.push(vec!["i18n:generate_js"]);
    }
    chain.push(vec!["js:gulp_rev"]);
    let mut last = Vec::new();
    if !dev && enabled("COMPILE_ASSETS_BRAND_CONFIGS") {
        last.push("brand_configs:write");
    }
    if enabled("COMPILE_ASSETS_CSS") {
        last.push("css:compile");
    }
    // TaskGraph visits the brand and CSS prerequisites before independent
    // tasks, then visits the explicit gulp node if neither depends on it.
    let first = &mut chain[0];
    let rev = first.pop().unwrap();
    if !last.is_empty() {
        first.push(rev);
    }
    if !dev && enabled("COMPILE_ASSETS_STYLEGUIDE") {
        first.push("css:styleguide");
    }
    if !dev && enabled("COMPILE_ASSETS_API_DOCS") {
        first.push("doc:api");
    }
    if last.is_empty() {
        first.push(rev);
    }
    if enabled("COMPILE_ASSETS_BUILD_JS") {
        let prod = env::var("RAILS_ENV").as_deref() == Ok("production")
            || matches!(env::var("USE_OPTIMIZED_JS").as_deref(), Ok("true" | "True"));
        if env::var("JS_BUILD_NO_FALLBACK").as_deref() != Ok("1")
            && (!prod || env::var("SKIP_SOURCEMAPS").as_deref() != Ok("1"))
        {
            last.push("js:webpack_development");
        }
        if prod {
            last.push("js:webpack_production");
        }
    }
    if !last.is_empty() {
        chain.push(last);
    }
    chain
}

pub fn compile(dev: bool) -> Result<()> {
    let workers = env::var("CANVAS_BUILD_CONCURRENCY")
        .map(|s| s.parse().unwrap_or(0))
        .unwrap_or_else(|_| std::thread::available_parallelism().map_or(1, usize::from));
    let start = Instant::now();
    let mut total = 0.0;
    for batch in batches(dev) {
        println!("working in {workers} processes");
        for group in batch.chunks(workers.max(1)) {
            let jobs = group
                .iter()
                .map(|&task| std::thread::spawn(move || step(task).map_err(|e| e.to_string())))
                .collect::<Vec<_>>();
            let results = jobs.into_iter().map(|job| job.join()).collect::<Vec<_>>();
            for result in results {
                total += result.map_err(|_| "asset worker panicked")??;
            }
        }
    }
    let elapsed = start.elapsed().as_secs_f64();
    println!(
        "Finished compiling assets in {}s. Parallelism saved {}s ({}%)",
        rounded(elapsed),
        rounded(total - elapsed),
        rounded(elapsed / total * 100.0)
    );
    Ok(())
}
