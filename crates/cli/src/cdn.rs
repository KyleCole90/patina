//! Upload immutable assets, publishing the tag manifest only after success.
use crate::{Result, seed::quoted};
use serde_json::Value;
use std::{
    collections::HashSet,
    env, fs,
    io::Write,
    path::Path,
    process::{Command, Stdio},
};

pub struct Cdn {
    cfg: Value,
    manifest: Option<String>,
    previous: HashSet<String>,
}

enum Request<'a> {
    Head,
    Read,
    Asset(&'a Path),
    Manifest(&'a str),
}

impl Cdn {
    pub async fn new() -> Result<Self> {
        let environment = env::var("RAILS_ENV").unwrap_or_else(|_| "development".into());
        let mut cdn = Self {
            cfg: canvas_migrate::cdn::config(&environment).await.map_err(|e| e.to_string())?,
            manifest: env::var("MANIFEST_TAG")
                .ok()
                .map(|tag| format!("manifests/{tag}.json")),
            previous: HashSet::new(),
        };
        if cdn.enabled()
            && let Some(key) = &cdn.manifest
            && cdn.exists(key)?
        {
            cdn.previous = serde_json::from_slice(&cdn.request(key, Request::Read)?)?;
        }
        Ok(cdn)
    }
    /// `new` for the tasks that run outside the database runtime.
    pub fn blocking() -> Result<Self> {
        tokio::runtime::Builder::new_current_thread().enable_all().build()?.block_on(Self::new())
    }
    pub fn host(&self) -> &str {
        self.cfg["host"]
            .as_str()
            .unwrap_or("")
            .trim_end_matches('/')
    }
    pub fn enabled(&self) -> bool {
        self.cfg["bucket"].is_string()
    }
    fn exists(&self, key: &str) -> Result<bool> {
        match self.request(key, Request::Head)?.as_slice() {
            b"200" => Ok(true),
            b"404" => Ok(false),
            status => {
                Err(format!("S3 HEAD {key} returned {}", String::from_utf8_lossy(status)).into())
            }
        }
    }
    fn request(&self, key: &str, op: Request<'_>) -> Result<Vec<u8>> {
        let option = |key: &str, var: &str| {
            self.cfg[key]
                .as_str()
                .map(str::to_owned)
                .or_else(|| env::var(var).ok())
                .ok_or_else(|| format!("missing {key}"))
        };
        let region = option("region", "AWS_REGION")?;
        let bucket = self.cfg["bucket"].as_str().ok_or("missing bucket")?;
        let url = match env::var("AWS_ENDPOINT_URL_S3").or_else(|_| env::var("AWS_ENDPOINT_URL")) {
            Ok(base) => format!("{}/{bucket}", base.trim_end_matches('/')),
            Err(_) => format!("https://{bucket}.s3.{region}.amazonaws.com"),
        };
        let mut cmd = Command::new("curl");
        cmd.args([
            "-q",
            "--silent",
            "--show-error",
            "--globoff",
            "--proto",
            "=http,https",
            "--config",
            "-",
            "--aws-sigv4",
            &format!("aws:amz:{region}:s3"),
        ]);
        let access = option("aws_access_key_id", "AWS_ACCESS_KEY_ID")?;
        let secret = option("aws_secret_access_key", "AWS_SECRET_ACCESS_KEY")?;
        let mut input = format!("user = \"{}:{}\"\n", quoted(&access), quoted(&secret));
        if let Ok(token) = env::var("AWS_SESSION_TOKEN") {
            input.push_str(&format!(
                "header = \"x-amz-security-token: {}\"\n",
                quoted(&token)
            ));
        }
        match op {
            Request::Head => {
                cmd.args([
                    "--head",
                    "--output",
                    "/dev/null",
                    "--write-out",
                    "%{http_code}",
                ]);
            }
            Request::Read => {
                cmd.arg("--fail");
            }
            Request::Asset(path) => {
                cmd.args(["--fail", "--upload-file"]).arg(path).args([
                    "--header",
                    "x-amz-acl: public-read",
                    "--header",
                    &format!("Content-Type: {}", mime(path)),
                ]);
                let stem = path.file_stem().and_then(|s| s.to_str()).unwrap_or("");
                if stem.rsplit_once('-').is_some_and(|(_, s)| {
                    (10..=32).contains(&s.len()) && s.bytes().all(|c| c.is_ascii_hexdigit())
                }) {
                    cmd.args(["--header", "Cache-Control: public, max-age=31556952"]);
                }
            }
            Request::Manifest(body) => {
                cmd.args([
                    "--fail",
                    "--request",
                    "PUT",
                    "--header",
                    "Content-Type: application/octet-stream",
                ]);
                input.push_str(&format!("data-raw = \"{}\"\n", quoted(body)));
            }
        }
        let key = key
            .bytes()
            .map(|b| match b {
                b'a'..=b'z' | b'A'..=b'Z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' | b'/' => {
                    char::from(b).to_string()
                }
                _ => format!("%{b:02X}"),
            })
            .collect::<String>();
        let mut child = cmd
            .arg("--url")
            .arg(format!("{url}/{key}"))
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()?;
        let sent = child.stdin.take().unwrap().write_all(input.as_bytes());
        let out = child.wait_with_output()?;
        sent?;
        if !out.status.success() {
            return Err(format!("S3 request failed for {key}").into());
        }
        Ok(out.stdout)
    }
    pub fn upload(&self, key: &str) -> Result<()> {
        let path = Path::new("public").join(key);
        if self.previous.contains(key)
            || key.ends_with(".gz")
            || path.is_dir()
            || self.exists(key)?
        {
            return Ok(());
        }
        self.request(key, Request::Asset(&path))?;
        Ok(())
    }
}

fn mime(path: &Path) -> &'static str {
    match path.extension().and_then(|s| s.to_str()).unwrap_or("") {
        "css" => "text/css; charset=utf-8",
        "js" | "mjs" => "text/javascript",
        "json" => "application/json",
        "html" => "text/html",
        "txt" => "text/plain",
        "xml" => "application/xml",
        "svg" => "image/svg+xml",
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "ico" => "image/x-icon",
        "eot" => "application/vnd.ms-fontobject",
        "woff" => "font/woff",
        "woff2" => "font/woff2",
        "ttf" => "font/ttf",
        "otf" => "font/otf",
        "wasm" => "application/wasm",
        "mp3" => "audio/mpeg",
        "mp4" => "video/mp4",
        "pdf" => "application/pdf",
        _ => "application/octet-stream",
    }
}

fn list(dir: &Path, files: &mut Vec<String>) -> Result<()> {
    let mut entries = fs::read_dir(dir)?.collect::<std::io::Result<Vec<_>>>()?;
    entries.sort_by_key(|e| e.file_name());
    for e in entries {
        if e.file_name().as_encoded_bytes().starts_with(b".") {
            continue;
        }
        files.push(
            e.path()
                .strip_prefix("public")?
                .to_str()
                .ok_or("invalid asset filename")?
                .to_owned(),
        );
        if e.file_type()?.is_dir() {
            list(&e.path(), files)?;
        }
    }
    Ok(())
}

pub fn push() -> Result<()> {
    let cdn = Cdn::blocking()?;
    let dir = Path::new("public/dist");
    if !cdn.enabled() || !dir.is_dir() {
        return Ok(());
    }
    let mut files = vec![];
    list(dir, &mut files)?;
    let pending = files
        .iter()
        .filter(|key| !cdn.previous.contains(*key))
        .collect::<Vec<_>>();
    if pending.is_empty() {
        return Ok(());
    }
    let cdn = &cdn;
    for chunk in pending.chunks(16) {
        std::thread::scope(|scope| {
            let handles = chunk
                .iter()
                .map(|key| scope.spawn(move || cdn.upload(key).map_err(|e| e.to_string())))
                .collect::<Vec<_>>();
            for handle in handles {
                handle.join().map_err(|_| "upload worker panicked")??;
            }
            Ok::<_, String>(())
        })?;
    }
    println!("\nuploading to S3: |{}|", "=".repeat(61));
    if let Some(key) = &cdn.manifest {
        cdn.request(key, Request::Manifest(&serde_json::to_string(&files)?))?;
    }
    Ok(())
}
