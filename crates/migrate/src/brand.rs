//! BrandableCSS defaults and asset paths from the Canvas asset build.
use crate::Result;
use canvas_core::yaml::{self, Value};
use sqlx::PgConnection;
use std::{collections::HashMap, fs, path::PathBuf};

type Defaults = Vec<(String, String, String)>;

/// `BrandableCSS.default_variables_md5` and `variables_map` defaults, with
/// image defaults as the asset helpers resolve them: fingerprinted through
/// `public/dist/rev-manifest.json`, or unchanged where it is missing
/// (`Canvas::Cdn::Registry::Gulp`, which raises only in production).
fn theme(environment: &str) -> Result<(String, Defaults)> {
    let config = yaml::decode(&fs::read_to_string("config/brandable_css.yml")?)
        .map_err(|e| format!("{e:?}"))?
        .as_json()
        .map_err(|e| format!("{e:?}"))?;
    let path = config["paths"]["brandable_variables_json"]
        .as_str()
        .ok_or("missing brandable_variables_json")?;
    let groups: Vec<serde_json::Value> = serde_json::from_str(&fs::read_to_string(path)?)?;
    let manifest = match fs::read_to_string("public/dist/rev-manifest.json") {
        Ok(text) => serde_json::from_str(&text)?,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound && environment != "production" => {
            serde_json::Value::Null
        }
        Err(_) => return Err("you must run \"gulp rev\" first".into()),
    };
    let mut defaults = Defaults::new();
    for variable in groups.iter().flat_map(|g| g["variables"].as_array().into_iter().flatten()) {
        let name = variable["variable_name"].as_str().ok_or("missing variable name")?;
        let kind = variable["type"].as_str().unwrap_or("");
        let mut default = variable["default"].as_str().unwrap_or("").to_owned();
        if kind == "image" {
            let virt = default.trim_start_matches('/');
            let virt = virt.strip_prefix("dist/").unwrap_or(virt);
            if let Some(revved) = manifest[virt].as_str() {
                default = format!("/dist/{revved}");
            }
        }
        defaults.push((name.to_owned(), kind.to_owned(), default));
    }
    let json = defaults
        .iter()
        .map(|(k, _, v)| Ok(format!("{}:{}", serde_json::to_string(k)?, serde_json::to_string(v)?)))
        .collect::<Result<Vec<_>>>()?;
    let json = format!("{{{}}}", json.join(","))
        .replace('&', "\\u0026")
        .replace('<', "\\u003c")
        .replace('>', "\\u003e");
    Ok((canvas_web_core::file_store::md5_hex(json.as_bytes()), defaults))
}

fn value(
    defaults: &Defaults,
    variables: &HashMap<String, String>,
    name: &str,
    css: bool,
) -> String {
    let (_, kind, default) = defaults.iter().find(|v| v.0 == name).unwrap();
    let raw = match variables.get(name).filter(|v| !v.trim().is_empty()) {
        Some(explicit) => explicit.as_str(),
        None => {
            if let Some(key) = default.strip_prefix('$') {
                return if css {
                    format!("var(--{key})")
                } else {
                    value(defaults, variables, key, false)
                };
            }
            // the asset helpers want a default image without `/images/`
            match kind.as_str() {
                "image" => default.strip_prefix("/images/").unwrap_or(default),
                _ => default,
            }
        }
    };
    if css && kind == "image" {
        if raw.is_empty() {
            String::new()
        } else {
            format!("url('{raw}')")
        }
    } else {
        raw.to_owned()
    }
}

fn shade(color: &str, percent: i32) -> Result<String> {
    let raw = color.trim().trim_start_matches('#');
    let expanded;
    let hex = if raw.is_ascii() && matches!(raw.len(), 3 | 4) {
        expanded = raw
            .bytes()
            .flat_map(|b| [b as char, b as char])
            .collect::<String>();
        expanded.as_str()
    } else {
        raw
    };
    if !hex.is_ascii() || !matches!(hex.len(), 6 | 8) {
        return Err(format!("Invalid brand color {color}").into());
    }
    let mut result = String::from("#");
    for i in [0, 2, 4] {
        let c = i32::from_str_radix(&hex[i..i + 2], 16)?;
        let delta = if percent > 0 { 255 - c } else { c };
        result.push_str(&format!("{:02X}", c + delta * percent / 100));
    }
    if hex.len() == 8 {
        result.push_str(&hex[6..].to_ascii_uppercase());
    }
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::shade;

    #[test]
    fn shade_expands_short_hex_colors() {
        assert_eq!(shade("#000", -10).unwrap(), "#000000");
        assert_eq!(shade("#000", 15).unwrap(), "#262626");
        assert_eq!(shade("#999", -10).unwrap(), "#8A8A8A");
        assert_eq!(shade("#999", 15).unwrap(), "#A8A8A8");
        assert_eq!(shade("#639", -10).unwrap(), "#5C2E8A");
        assert_eq!(shade("#639f", -10).unwrap(), "#5C2E8AFF");
        assert!(shade("#12", 10).is_err());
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
    let cdn = crate::cdn::Bucket::load(environment)?;
    let (digest, defaults) = theme(environment)?;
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
    let mut json = Vec::new();
    let mut css = Vec::new();
    let mut add = |key: &str, v: String, style: String| -> Result<()> {
        json.push(format!(
            "{}:{}",
            serde_json::to_string(key)?,
            serde_json::to_string(&v)?
        ));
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
        for &step in steps {
            let v = shade(&value(&defaults, &variables, name, false), step)?;
            let kind = if step > 0 { "lightened" } else { "darkened" };
            add(&format!("{name}-{kind}-{}", step.abs()), v.clone(), v)?;
        }
    }
    for (name, _, _) in &defaults {
        add(
            name,
            value(&defaults, &variables, name, false),
            value(&defaults, &variables, name, true),
        )?;
    }
    let dir = root.join(id);
    fs::create_dir_all(&dir)?;
    let json = format!("{{{}}}", json.join(","))
        .replace('&', "\\u0026")
        .replace('<', "\\u003c")
        .replace('>', "\\u003e");
    let file = |ext: &str| dir.join(format!("variables-{digest}.{ext}"));
    let js = format!("CANVAS_ACTIVE_BRAND_VARIABLES = {json};");
    let css = format!(":root {{\n        {}\n      }}", css.join("\n"));
    for (ext, mime, body) in [
        ("json", "application/json", json),
        ("js", "text/javascript", js),
        ("css", "text/css; charset=utf-8", css),
    ] {
        let path = file(ext);
        fs::write(&path, body)?;
        if let Some(bucket) = &cdn {
            bucket.upload(&path, id, mime)?;
        }
    }
    Ok(())
}
