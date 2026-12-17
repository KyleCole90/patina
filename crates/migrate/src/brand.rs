//! BrandableCSS defaults and asset paths from the Canvas asset build.
use crate::Result;
use canvas_core::yaml::{self, Value};
use sqlx::PgConnection;
use std::{collections::HashMap, fs, path::PathBuf};

type Defaults = Vec<(String, String, String)>;

fn value(
    defaults: &Defaults,
    variables: &HashMap<String, String>,
    name: &str,
    css: bool,
) -> String {
    let (_, kind, default) = defaults.iter().find(|v| v.0 == name).unwrap();
    let raw = variables
        .get(name)
        .filter(|v| !v.is_empty())
        .unwrap_or(default);
    if let Some(key) = default.strip_prefix('$').filter(|_| raw == default) {
        return if css {
            format!("var(--{key})")
        } else {
            value(defaults, variables, key, false)
        };
    }
    if css && kind == "image" {
        if raw.is_empty() {
            String::new()
        } else {
            format!("url('{raw}')")
        }
    } else {
        raw.clone()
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
    let (digest, defaults): (String, Defaults) =
        serde_json::from_str(include_str!("../brand.json"))?;
    let root = PathBuf::from(
        std::env::var_os("CANVAS_BRAND_DIR").unwrap_or_else(|| "public/dist/brandable_css".into()),
    );
    if id.len() != 32 || !id.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err("Invalid brand digest".into());
    }
    let chain:Vec<String>=sqlx::query_scalar("WITH RECURSIVE configs AS (
        SELECT md5,parent_md5,variables FROM brand_configs WHERE md5=$1 UNION
        SELECT b.md5,b.parent_md5,b.variables FROM brand_configs b JOIN configs c ON b.md5=c.parent_md5)
        SELECT variables FROM configs WHERE variables IS NOT NULL").bind(id).fetch_all(&mut *db).await?;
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
