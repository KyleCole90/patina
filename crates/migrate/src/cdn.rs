//! BrandConfig#save_all_files! uses the public dist/ path as its S3 key.
use crate::Result;
use canvas_core::yaml::{self, Value};
use std::{
    env, fs,
    io::Write,
    path::{Path, PathBuf},
    process::{Command, Stdio},
};

pub struct Bucket {
    bucket: String,
    region: String,
    credentials: String,
}

fn get<'a>(value: &'a Value, key: &str) -> Option<&'a Value> {
    let Value::Hash(pairs) = value else {
        return None;
    };
    pairs
        .iter()
        .find(|(k, _)| matches!(k,Value::Str(s) if s==key))
        .map(|(_, v)| v)
}

/// This environment's `config/canvas_cdn.yml` section (or `CANVAS_CDN_CONFIG`).
fn section(environment: &str) -> Result<Value> {
    let path = PathBuf::from(
        env::var_os("CANVAS_CDN_CONFIG").unwrap_or_else(|| "config/canvas_cdn.yml".into()),
    );
    let config = match fs::read_to_string(&path) {
        Ok(text) => yaml::decode(&text).map_err(|_| "Cannot parse canvas_cdn.yml")?,
        Err(e)
            if e.kind() == std::io::ErrorKind::NotFound
                && env::var_os("CANVAS_CDN_CONFIG").is_none() =>
        {
            Value::Nil
        }
        Err(e) => return Err(e.into()),
    };
    Ok(get(&config, environment).cloned().unwrap_or(Value::Nil))
}

/// `Canvas::Cdn.config.host` (credentials over the yml), empty when unset.
pub fn host(environment: &str) -> Result<String> {
    let creds = canvas_web_core::vault::credential("canvas_cdn_creds", environment == "test").ok().flatten();
    if let Some(host) = creds.as_ref().and_then(|c| c["host"].as_str()) {
        return Ok(host.to_owned());
    }
    Ok(match get(&section(environment)?, "host") {
        Some(Value::Str(s)) => s.clone(),
        _ => String::new(),
    })
}

impl Bucket {
    pub fn load(environment: &str) -> Result<Option<Self>> {
        let config = section(environment)?;
        let section = &config;
        // Canvas::Cdn.config merges Rails.application.credentials.canvas_cdn_creds
        // over the yml; aws-sdk falls back to the environment for the rest.
        let creds = canvas_web_core::vault::credential("canvas_cdn_creds", environment == "test")
            .ok()
            .flatten();
        let setting = |key: &str| {
            creds
                .as_ref()
                .and_then(|c| c[key].as_str().map(str::to_owned))
                .or_else(|| match get(section, key) {
                    Some(Value::Str(s)) => Some(s.clone()),
                    _ => None,
                })
        };
        let Some(bucket) = setting("bucket") else {
            return Ok(None);
        };
        let region = setting("region")
            .or_else(|| env::var("AWS_REGION").ok())
            .unwrap_or_else(|| "us-east-1".into());
        if ![&bucket, &region].iter().all(|s| {
            !s.is_empty()
                && s.bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'.')
        }) {
            return Err("Invalid S3 bucket or region".into());
        }
        let key = setting("aws_access_key_id")
            .or_else(|| env::var("AWS_ACCESS_KEY_ID").ok())
            .ok_or("Missing CDN access key")?;
        let secret = setting("aws_secret_access_key")
            .or_else(|| env::var("AWS_SECRET_ACCESS_KEY").ok())
            .ok_or("Missing CDN secret key")?;
        let credentials = format!("{key}:{secret}");
        if credentials.contains(['"', '\\', '\n', '\r']) {
            return Err("Invalid CDN credentials".into());
        }
        Ok(Some(Self {
            bucket,
            region,
            credentials,
        }))
    }

    fn request(&self, url: &str, upload: Option<(&Path, &str)>) -> Result<u16> {
        let mut command = Command::new("curl");
        command.args([
            "-q",
            "--silent",
            "--show-error",
            "--proto",
            "=https,http",
            "--max-time",
            "90",
            "--output",
            "/dev/null",
            "--write-out",
            "%{http_code}",
            "--aws-sigv4",
            &format!("aws:amz:{}:s3", self.region),
            "--config",
            "-",
        ]);
        if let Some((path, mime)) = upload {
            command.arg("--upload-file").arg(path).args([
                "-H",
                "x-amz-acl: public-read",
                "-H",
                "Cache-Control: public, max-age=31556952",
                "-H",
                &format!("Content-Type: {mime}"),
            ]);
        } else {
            command.arg("--head");
        }
        let mut child = command
            .arg("--url")
            .arg(url)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()?;
        writeln!(
            child.stdin.take().unwrap(),
            "user = \"{}\"",
            self.credentials
        )?;
        let output = child.wait_with_output()?;
        if !output.status.success() {
            return Err("CDN request failed".into());
        }
        Ok(std::str::from_utf8(&output.stdout)?.parse()?)
    }

    pub fn upload(&self, path: &Path, id: &str, mime: &str) -> Result<()> {
        let key = format!(
            "dist/brandable_css/{id}/{}",
            path.file_name().unwrap().to_string_lossy()
        );
        let url = canvas_web_core::aws_sigv4::s3_object_url(&self.bucket, &self.region, &key);
        let mut status = self.request(&url, None)?;
        if status == 404 {
            status = self.request(&url, Some((path, mime)))?;
        }
        if !(200..300).contains(&status) {
            return Err(format!("CDN returned HTTP {status}").into());
        }
        match fs::remove_file(path) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e.into()),
            _ => Ok(()),
        }
    }
}
