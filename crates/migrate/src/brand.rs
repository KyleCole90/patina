//! BrandableCSS defaults and asset paths from the Canvas asset build.
//! `BrandConfig#save_all_files!` (job) and the `brand_configs` rake tasks
//! (canvas-cli) both render through [`Theme`].
use crate::Result;
use canvas_core::yaml::{self, Value};
use sqlx::PgConnection;
use std::{collections::HashMap, fs, path::PathBuf};

/// The NoMethodError `compute_asset_host` raises for a CDN host without a
/// scheme: `ActionController::Base.helpers` has no request to take it from.
pub const PROTOCOL_ERROR: &str = "undefined method 'protocol' for nil";

/// `BrandableCSS.high_contrast_overrides`.
pub const HIGH_CONTRAST: [(&str, &str); 2] = [("ic-brand-primary", "#0A5A9E"), ("ic-link-color", "#09508C")];

struct Variable {
    name: String,
    image: bool,
    /// `image_path(default, host: "")`: what `default_variables_md5` hashes.
    path: String,
    /// `image_url(default)`: `path` behind the `canvas_cdn.yml` host when
    /// the asset is fingerprinted (`Canvas::Cdn.asset_host_for`).
    url: String,
}

/// `BrandableCSS.variables_map`, `default_variables_md5` and the values
/// `all_brand_variable_values` renders.
pub struct Theme {
    pub digest: String,
    /// `BrandableCSS.variables_map`: each variable's definition by name.
    pub variables_map: serde_json::Map<String, serde_json::Value>,
    variables: Vec<Variable>,
    /// `compute_asset_host` outside a request: a host without a scheme
    /// takes `request.protocol`, which raises once an image is fingerprinted.
    url_error: Option<String>,
}

/// One theme's `variables-<digest>` files.
pub struct Files {
    pub json: String,
    pub js: String,
    pub css: String,
}

impl Theme {
    /// Image defaults resolve as the asset helpers do: fingerprinted through
    /// `public/dist/rev-manifest.json`, or unchanged where it is missing
    /// (`Canvas::Cdn::Registry::Gulp`, which raises only in production).
    /// `cdn_host` is `canvas_cdn.yml`'s `host`, empty when unset.
    pub fn load(environment: &str, cdn_host: &str) -> Result<Self> {
        let root = PathBuf::from(std::env::var_os("CANVAS_ROOT").unwrap_or_else(|| ".".into()));
        let config = yaml::decode(&fs::read_to_string(root.join("config/brandable_css.yml"))?)
            .map_err(|e| format!("{e:?}"))?
            .as_json()
            .map_err(|e| format!("{e:?}"))?;
        let path = config["paths"]["brandable_variables_json"]
            .as_str()
            .ok_or("missing brandable_variables_json")?;
        let groups: Vec<serde_json::Value> = serde_json::from_str(&fs::read_to_string(root.join(path))?)?;
        let manifest = match fs::read_to_string(root.join("public/dist/rev-manifest.json")) {
            Ok(text) => serde_json::from_str(&text)?,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound && environment != "production" => {
                serde_json::Value::Null
            }
            Err(_) => return Err("you must run \"gulp rev\" first".into()),
        };
        let host = cdn_host.trim_end_matches('/');
        // ActionView's URI_REGEXP: %r{^[-a-z]+://|^(?:cid|data):|^//}i
        let lower = cdn_host.to_ascii_lowercase();
        let schemed = lower.starts_with("//")
            || lower.starts_with("cid:")
            || lower.starts_with("data:")
            || lower.split_once("://").is_some_and(|(s, _)| !s.is_empty() && s.bytes().all(|b| b == b'-' || b.is_ascii_lowercase()));
        let mut url_error = None;
        let mut variables = Vec::new();
        let mut variables_map = serde_json::Map::new();
        for variable in groups.iter().flat_map(|g| g["variables"].as_array().into_iter().flatten()) {
            let name = variable["variable_name"].as_str().ok_or("missing variable name")?;
            variables_map.insert(name.to_owned(), variable.clone());
            let image = variable["type"].as_str() == Some("image");
            let mut path = variable["default"].as_str().unwrap_or("").to_owned();
            let mut url = path.clone();
            if image {
                let virt = path.trim_start_matches('/');
                let virt = virt.strip_prefix("dist/").unwrap_or(virt);
                if let Some(revved) = manifest[virt].as_str() {
                    path = format!("/dist/{revved}");
                    url = format!("{host}{path}");
                    if !host.is_empty() && !schemed {
                        url_error = Some(PROTOCOL_ERROR.to_owned());
                    }
                }
            }
            variables.push(Variable { name: name.to_owned(), image, path, url });
        }
        let json = variables
            .iter()
            .map(|v| Ok(format!("{}:{}", serde_json::to_string(&v.name)?, serde_json::to_string(&v.path)?)))
            .collect::<Result<Vec<_>>>()?;
        let digest = canvas_web_core::file_store::md5_hex(json_text(&format!("{{{}}}", json.join(","))).as_bytes());
        Ok(Self { digest, variables_map, variables, url_error })
    }

    /// `brand_variable_value` over `variables_map_with_image_urls`; `css`
    /// is `css_urls:`. `chosen` holds the explicit values.
    fn value(&self, chosen: &HashMap<String, String>, name: &str, css: bool) -> Result<String> {
        let mut name = name;
        for _ in 0..=self.variables.len() {
            let var = self
                .variables
                .iter()
                .find(|v| v.name == name)
                .ok_or_else(|| format!("missing brand variable {name}"))?;
            let raw = match chosen.get(name).filter(|v| !v.trim().is_empty()) {
                Some(explicit) => explicit.as_str(),
                None => {
                    if let Some(key) = var.url.strip_prefix('$') {
                        if css {
                            return Ok(format!("var(--{key})"));
                        }
                        name = key;
                        continue;
                    }
                    // the asset helpers want a default image without `/images/`
                    if var.image { var.url.strip_prefix("/images/").unwrap_or(&var.url) } else { &var.url }
                }
            };
            return Ok(if css && var.image && !raw.is_empty() { format!("url('{raw}')") } else { raw.to_owned() });
        }
        Err("circular brand variable reference".into())
    }

    /// `all_brand_variable_values_as_json` / `_as_js` / `_as_css`.
    pub fn render(&self, chosen: &HashMap<String, String>) -> Result<Files> {
        if let Some(e) = &self.url_error {
            return Err(e.clone().into());
        }
        let mut json = Vec::new();
        let mut css = Vec::new();
        let mut add = |key: &str, v: String, style: String| -> Result<()> {
            json.push(format!("{}:{}", serde_json::to_string(key)?, serde_json::to_string(&v)?));
            css.push(format!("--{key}: {style};"));
            Ok(())
        };
        for (name, steps) in [
            ("ic-brand-primary", &[-5, -10, -15, 5, 10, 15][..]),
            ("ic-brand-button--primary-bgd", &[-5, -15]),
            ("ic-brand-button--secondary-bgd", &[-5, -15]),
            ("ic-brand-font-color-dark", &[15, 28]),
            ("ic-link-color", &[-10, 10]),
        ] {
            let color = self.value(chosen, name, false)?;
            for &step in steps {
                let v = shade(&color, step);
                let kind = if step > 0 { "lightened" } else { "darkened" };
                add(&format!("{name}-{kind}-{}", step.abs()), v.clone(), v)?;
            }
        }
        for var in &self.variables {
            add(&var.name, self.value(chosen, &var.name, false)?, self.value(chosen, &var.name, true)?)?;
        }
        let json = json_text(&format!("{{{}}}", json.join(",")));
        Ok(Files {
            js: format!("CANVAS_ACTIVE_BRAND_VARIABLES = {json};"),
            css: format!(":root {{\n        {}\n      }}", css.join("\n")),
            json,
        })
    }
}

/// ActiveSupport's JSON escaping of `&`, `<` and `>`.
fn json_text(json: &str) -> String {
    json.replace('&', "\\u0026").replace('<', "\\u003c").replace('>', "\\u003e")
}

/// `CanvasColor::Color.new(color).darken/lighten(percent / 100.0).to_s`:
/// a named color or the first 3-8 hex digits; anything else is white.
pub fn shade(color: &str, percent: i32) -> String {
    static NAMES: std::sync::OnceLock<serde_json::Value> = std::sync::OnceLock::new();
    let names = NAMES.get_or_init(|| {
        serde_json::from_str(include_str!("../../web-accounts/src/routes/accounts/brand_named_colors.json")).unwrap()
    });
    let color = names[color].as_str().unwrap_or(color);
    let hex = color.split(|c: char| !c.is_ascii_hexdigit()).find(|x| x.len() >= 3).unwrap_or("");
    let len = hex.len().min(8);
    let mut rgba = [255u8; 4];
    if matches!(len, 3 | 4 | 6 | 8) {
        let size = if len > 4 { 2 } else { 1 };
        for (i, part) in hex.as_bytes()[..len].chunks(size).enumerate() {
            let n = u8::from_str_radix(std::str::from_utf8(part).unwrap(), 16).unwrap();
            rgba[i] = if size == 1 { 17 * n } else { n };
        }
    }
    let amt = f64::from(percent.abs()) / 100.0;
    for channel in &mut rgba[..3] {
        let c = f64::from(*channel);
        *channel = if percent < 0 { c - (c * amt).trunc() } else { c + ((255.0 - c) * amt).trunc() } as u8;
    }
    let [r, g, b, a] = rgba;
    let mut result = format!("#{r:02X}{g:02X}{b:02X}");
    if a < 255 {
        result.push_str(&format!("{a:02X}"));
    }
    result
}

#[cfg(test)]
mod tests {
    use super::shade;

    #[test]
    fn shade_matches_canvas_color() {
        assert_eq!(shade("#000", -10), "#000000");
        assert_eq!(shade("#000", 15), "#262626");
        assert_eq!(shade("#999", -10), "#8A8A8A");
        assert_eq!(shade("#999", 15), "#A8A8A8");
        assert_eq!(shade("#639", -10), "#5C2E8A");
        assert_eq!(shade("#639f", -10), "#5C2E8A");
        assert_eq!(shade("#0008", 10), "#19191988");
        assert_eq!(shade("#FFFFFF", -10), "#E6E6E6");
        assert_eq!(shade("#12", 10), "#FFFFFF");
        assert_eq!(shade("red", -10), "#E60000");
    }
}

/// The default (login) database, where `switchman_shards` lives.
fn login_pool() -> Result<sqlx::PgPool> {
    static POOL: std::sync::OnceLock<sqlx::PgPool> = std::sync::OnceLock::new();
    if let Some(pool) = POOL.get() {
        return Ok(pool.clone());
    }
    let url = std::env::var("CANVAS_DEFAULT_DATABASE_URL")
        .ok()
        .filter(|s| !s.is_empty())
        .or_else(|| std::env::var("DATABASE_URL").ok())
        .ok_or("DATABASE_URL required for a remote brand parent")?;
    let pool = sqlx::postgres::PgPoolOptions::new().max_connections(2).connect_lazy(&url)?;
    Ok(POOL.get_or_init(|| pool).clone())
}

/// `BrandConfig#chain_of_ancestor_configs` variables, nearest first. A
/// `shard~md5` parent lives on that shard, and its own unprefixed parents
/// are relative to it (`BrandConfig#parent_shard`).
async fn ancestor_variables(db: &mut PgConnection, id: &str) -> Result<Vec<String>> {
    const ROW: &str = "SELECT variables, parent_md5 FROM brand_configs WHERE md5=$1";
    let mut out = vec![];
    let mut remote: Option<(i64, sqlx::PgPool)> = None;
    let mut md5 = id.to_owned();
    let mut seen = std::collections::HashSet::new();
    while seen.insert((remote.as_ref().map(|r| r.0), md5.clone())) {
        let query = sqlx::query_as::<_, (Option<String>, Option<String>)>(ROW).bind(&md5);
        let row = match &remote {
            None => query.fetch_optional(&mut *db).await?,
            Some((_, pool)) => query.fetch_optional(pool).await?,
        };
        let Some((variables, parent)) = row else { break };
        out.extend(variables);
        let Some(parent) = parent else { break };
        match parent.split_once('~') {
            Some((shard, local)) => {
                let shard: i64 = shard.parse()?;
                let login = login_pool()?;
                // Shard.lookup: a missing shard has no parent.
                let exists: bool = sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM public.switchman_shards WHERE id=$1)")
                    .bind(shard)
                    .fetch_one(&login)
                    .await?;
                if !exists {
                    break;
                }
                let pool = canvas_db::shards::shard_pool(&login, shard).await?.unwrap_or(login);
                remote = Some((shard, pool));
                md5 = local.to_owned();
            }
            None => md5 = parent,
        }
    }
    Ok(out)
}

pub async fn regenerate(db: &mut PgConnection, environment: &str) -> Result<()> {
    let rows: Vec<String> = sqlx::query_scalar("SELECT md5 FROM brand_configs ORDER BY md5")
        .fetch_all(&mut *db)
        .await?;
    for id in rows {
        save_files(db, environment, &id).await?;
    }
    Ok(())
}

pub async fn save_files(db: &mut PgConnection, environment: &str, id: &str) -> Result<()> {
    let cdn = crate::cdn::Bucket::load(environment).await?;
    let theme = Theme::load(environment, &crate::cdn::host(environment).await?)?;
    let root = PathBuf::from(
        std::env::var_os("CANVAS_BRAND_DIR").unwrap_or_else(|| "public/dist/brandable_css".into()),
    );
    if id.len() != 32 || !id.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err("Invalid brand digest".into());
    }
    let chain = ancestor_variables(db, id).await?;
    let mut variables = HashMap::new();
    for raw in chain {
        let entries = match yaml::decode(&raw).map_err(|e| format!("{e:?}"))? {
            Value::Hash(h) | Value::HashWithIndifferentAccess(h) => h,
            _ => return Err("Invalid brand variables".into()),
        };
        for (k, v) in entries {
            if let (Value::Str(k), Value::Str(v)) = (k, v) {
                variables.entry(k).or_insert(v);
            }
        }
    }
    let files = theme.render(&variables)?;
    let dir = root.join(id);
    fs::create_dir_all(&dir)?;
    for (ext, mime, body) in [
        ("json", "application/json", files.json),
        ("js", "text/javascript", files.js),
        ("css", "text/css; charset=utf-8", files.css),
    ] {
        let path = dir.join(format!("variables-{}.{ext}", theme.digest));
        fs::write(&path, body)?;
        if let Some(bucket) = &cdn {
            bucket.upload(&path, id, mime)?;
        }
    }
    Ok(())
}
