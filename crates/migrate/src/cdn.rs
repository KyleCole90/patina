//! BrandConfig#save_all_files! uses the public dist/ path as its S3 key.
use crate::Result;
use canvas_core::yaml;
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

/// `Canvas::Cdn.config`: `Canvas.load_config_file_or_consul("canvas_cdn",
/// failsafe_cache: true)` (this environment's yml section, else Consul's private
/// `canvas_cdn.yml`, cached to `config/canvas_cdn.yml.cached`) with
/// `credentials.canvas_cdn_creds` merged over it. A JSON object, empty when unset.
pub async fn config(environment: &str) -> Result<serde_json::Value> {
    let test = environment == "test";
    let path = PathBuf::from(
        env::var_os("CANVAS_CDN_CONFIG").unwrap_or_else(|| {
            PathBuf::from(env::var_os("CANVAS_ROOT").unwrap_or_else(|| ".".into())).join("config/canvas_cdn.yml").into()
        }),
    );
    let file = match fs::read_to_string(&path) {
        Ok(text) => yaml::decode(&text).map_err(|_| "Cannot parse canvas_cdn.yml")?.as_json()?[environment].take(),
        Err(e)
            if e.kind() == std::io::ErrorKind::NotFound
                && env::var_os("CANVAS_CDN_CONFIG").is_none() =>
        {
            serde_json::Value::Null
        }
        Err(e) => return Err(e.into()),
    };
    let mut config = match file {
        serde_json::Value::Object(map) => map,
        // `load_config_from_consul` rescues a Consul error (or bad YAML) to `{}`.
        _ => canvas_web_core::dynamic_settings::find(None)
            .tree("private")
            .failsafe_cache()
            .get_failsafe(None, test, "canvas_cdn.yml")
            .await
            .and_then(|raw| yaml::decode(&raw).ok()?.as_json().ok())
            .and_then(|v| match v {
                serde_json::Value::Object(map) => Some(map),
                _ => None,
            })
            .unwrap_or_default(),
    };
    if let Some(serde_json::Value::Object(creds)) = canvas_web_core::vault::credential("canvas_cdn_creds", test)
        .ok()
        .flatten()
        .map(|c| canvas_web_core::routes::misc::yaml_to_json_simple(&c))
    {
        config.extend(creds);
    }
    Ok(serde_json::Value::Object(config))
}

/// `Canvas::Cdn.config.host`, empty when unset.
pub async fn host(environment: &str) -> Result<String> {
    Ok(config(environment).await?["host"].as_str().unwrap_or_default().to_owned())
}

impl Bucket {
    pub async fn load(environment: &str) -> Result<Option<Self>> {
        let config = config(environment).await?;
        // aws-sdk falls back to the environment for what the config lacks.
        let setting = |key: &str| config[key].as_str().map(str::to_owned);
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
