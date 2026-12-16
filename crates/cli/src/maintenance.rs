use crate::Result;
use std::{
    env, fs,
    io::{self, Write},
    path::Path,
    process::Command,
};

pub fn styleguide() -> Result<()> {
    println!("--> creating styleguide");
    if !Command::new("bin/dress_code")
        .arg("config/styleguide.yml")
        .status()?
        .success()
    {
        return Err("error running dress_code".into());
    }
    Ok(())
}

pub fn lint() -> Result<()> {
    let output = Command::new("script/render_json_lint")
        .stderr(std::process::Stdio::inherit())
        .output()?;
    io::stdout().write_all(&output.stdout)?;
    if !output.stdout.ends_with(b"\n") {
        println!();
    }
    if !output.status.success() {
        return Err("lint:render_json test failed".into());
    }
    println!("lint:render_json test succeeded");
    Ok(())
}

pub fn remove_signature() -> Result<()> {
    // Rake anchors the expression at both ends of the entire file.
    for (dir, ext) in [
        ("app/models", "rb"),
        ("spec/models", "rb"),
        ("spec/fixtures", "yml"),
    ] {
        if !Path::new(dir).is_dir() {
            continue;
        }
        for entry in fs::read_dir(dir)? {
            let path = entry?.path();
            if path.extension().is_none_or(|s| s != ext)
                || path
                    .file_name()
                    .unwrap()
                    .as_encoded_bytes()
                    .starts_with(b".")
            {
                continue;
            }
            let mut text = fs::read_to_string(&path)?;
            if text
                .strip_prefix("# Schema version: ")
                .is_some_and(|s| s.len() == 14 && s.bytes().all(|c| c.is_ascii_digit()))
            {
                text = "# ".to_owned();
            }
            if !text.ends_with('\n') {
                text.push('\n');
            }
            fs::write(path, text)?;
        }
    }
    Ok(())
}

pub fn spec_server(action: &str) -> Result<()> {
    let pid = env::current_dir()?.join("tmp/pids/spec_server.pid");
    match action {
        "restart" => {
            spec_server("stop")?;
            spec_server("start")?;
        }
        "start" if pid.exists() => eprintln!("spec_server is already running."),
        "start" => {
            eprintln!("Starting up spec_server ...");
            fs::create_dir_all("tmp/pids")?;
            if !Command::new("ruby")
                .args(["script/spec_server", "--daemon", "--pid"])
                .arg(pid)
                .status()?
                .success()
            {
                return Err("Could not start spec_server".into());
            }
        }
        "stop" if pid.exists() => {
            eprintln!("Shutting down spec_server ...");
            let number = fs::read_to_string(&pid)?.trim().parse::<u32>()?;
            if number > 1
                && Command::new("kill")
                    .args(["-s", "TERM", &number.to_string()])
                    .status()?
                    .success()
            {
                fs::remove_file(pid)?;
            }
        }
        "status" if pid.exists() => eprintln!(
            "spec_server is running (PID: {})",
            fs::read_to_string(pid)?.replace('\n', "")
        ),
        "stop" | "status" => eprintln!("No server running."),
        _ => return Err(format!("Unknown server action {action}").into()),
    }
    Ok(())
}

pub fn sentry(args: &str) -> Result<()> {
    let fields = ["auth_token", "url", "org", "project", "version"];
    let mut values = args.split(',').map(str::trim);
    let [token, url, org, project, version] = fields.map(|_| values.next().unwrap_or(""));
    let missing = fields
        .into_iter()
        .zip([token, url, org, project, version])
        .filter(|(_, v)| v.is_empty())
        .map(|(field, _)| format!(":{field}"))
        .collect::<Vec<_>>();
    if !missing.is_empty() {
        return Err(format!("Arguments missing: [{}]", missing.join(", ")).into());
    }
    let command = || {
        let mut c = if env::var("SENTRY_CLI_GLOBAL").as_deref() == Ok("1") {
            Command::new("sentry-cli")
        } else {
            let mut c = Command::new("yarn");
            c.args(["run", "sentry-cli"]);
            c
        };
        c.arg("sourcemaps");
        c
    };
    println!("--> Injecting Sentry debug IDs into source maps");
    command()
        .args(["inject", "public/dist/", "--ignore-file", ".sentryignore"])
        .status()?;
    println!("--> Uploading source maps to Sentry at {url}");
    command()
        .env("SENTRY_AUTH_TOKEN", token)
        .env("SENTRY_URL", url)
        .env("SENTRY_ORG", org)
        .args([
            "upload",
            "--project",
            project,
            "--release",
            version,
            "public/dist/",
            "--ignore-file",
            ".sentryignore",
            "--url-prefix",
            "~/dist/",
        ])
        .status()?;
    Ok(())
}
