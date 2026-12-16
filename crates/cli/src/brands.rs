//! BrandableCSS variable files for the default theme and account themes.
use crate::{Result, cdn::Cdn};
use md5::{Digest, Md5};
use serde_json::{Value, json};
use sqlx::PgPool;
use std::{
    collections::{HashMap, HashSet},
    env, fs,
    path::Path,
    sync::OnceLock,
};

struct Theme {
    digest: String,
    defaults: Value,
    images: HashSet<String>,
}

fn shade(color: &str, percent: i32) -> String {
    static NAMES: OnceLock<Value> = OnceLock::new();
    let names = NAMES.get_or_init(|| {
        serde_json::from_str(include_str!(
            "../../web-accounts/src/routes/accounts/brand_named_colors.json"
        ))
        .unwrap()
    });
    let color = names[color].as_str().unwrap_or(color);
    let hex = color
        .split(|c: char| !c.is_ascii_hexdigit())
        .find(|x| x.len() >= 3)
        .unwrap_or("");
    let len = hex.len().min(8);
    let mut rgba = [255; 4];
    if matches!(len, 3 | 4 | 6 | 8) {
        let size = if len > 4 { 2 } else { 1 };
        for (i, part) in hex.as_bytes()[..len].chunks(size).enumerate() {
            let n = u8::from_str_radix(std::str::from_utf8(part).unwrap(), 16).unwrap();
            rgba[i] = if size == 1 { 17 * n } else { n };
        }
    }
    for channel in &mut rgba[..3] {
        let target = if percent < 0 { 0 } else { 255 };
        let delta = (target - i32::from(*channel)) * percent.abs() / 100;
        *channel = (i32::from(*channel) + delta) as u8;
    }
    let [r, g, b, a] = rgba;
    let mut result = format!("#{r:02X}{g:02X}{b:02X}");
    if a < 255 {
        result.push_str(&format!("{a:02X}"));
    }
    result
}

fn json_text(value: &Value) -> String {
    value
        .to_string()
        .replace('&', "\\u0026")
        .replace('<', "\\u003c")
        .replace('>', "\\u003e")
}

impl Theme {
    fn load(cdn: &Cdn) -> Result<Self> {
        let config = canvas_core::yaml::decode(&fs::read_to_string("config/brandable_css.yml")?)?
            .as_json()?;
        let path = config["paths"]["brandable_variables_json"]
            .as_str()
            .ok_or("missing variables path")?;
        let groups: Vec<Value> = serde_json::from_reader(fs::File::open(path)?)?;
        let manifest = Path::new("public/dist/rev-manifest.json");
        let rev: Value = if manifest.exists() {
            serde_json::from_reader(fs::File::open(manifest)?)?
        } else {
            if env::var("RAILS_ENV").as_deref() == Ok("production") {
                return Err("you must run gulp rev first".into());
            }
            json!({})
        };
        let mut defaults = json!({});
        let mut images = HashSet::new();
        for group in groups {
            for def in group["variables"]
                .as_array()
                .ok_or("missing brand variables")?
            {
                let key = def["variable_name"]
                    .as_str()
                    .ok_or("missing variable name")?;
                let mut value = def["default"].clone();
                if def["type"] == "image" {
                    images.insert(key.to_owned());
                    let path = value.as_str().unwrap_or("").trim_start_matches('/');
                    if let Some(new) = rev[path].as_str() {
                        value = format!("/dist/{new}").into();
                    }
                }
                defaults[key] = value;
            }
        }
        let digest = format!("{:x}", Md5::digest(json_text(&defaults)));
        for key in &images {
            if let Some(path) = defaults[key].as_str().filter(|p| p.starts_with("/dist/")) {
                defaults[key] = format!("{}{path}", cdn.host()).into();
            }
        }
        Ok(Self {
            digest,
            defaults,
            images,
        })
    }

    fn value(&self, key: &str, overrides: &Value, css: bool) -> Result<String> {
        let mut key = key;
        for _ in 0..=self.defaults.as_object().unwrap().len() {
            let value = if let Some(s) = overrides[key].as_str().filter(|v| !v.trim().is_empty()) {
                s
            } else {
                let default = self.defaults[key]
                    .as_str()
                    .ok_or_else(|| format!("missing brand variable {key}"))?;
                if let Some(target) = default.strip_prefix('$') {
                    if css {
                        return Ok(format!("var(--{target})"));
                    }
                    key = target;
                    continue;
                }
                if self.images.contains(key) {
                    default.strip_prefix("/images/").unwrap_or(default)
                } else {
                    default
                }
            };
            return Ok(if css && self.images.contains(key) && !value.is_empty() {
                format!("url('{value}')")
            } else {
                value.to_owned()
            });
        }
        Err("circular brand variable reference".into())
    }

    fn write(&self, dir: &str, vars: &Value, contrast: bool, cdn: &Cdn) -> Result<()> {
        let mut values = json!({});
        let mut declarations = vec![];
        for (key, steps) in [
            ("ic-brand-primary", &[-5, -10, -15, 5, 10, 15][..]),
            ("ic-brand-button--primary-bgd", &[-5, -15]),
            ("ic-brand-button--secondary-bgd", &[-5, -15]),
            ("ic-brand-font-color-dark", &[15, 28]),
            ("ic-link-color", &[-10, 10]),
        ] {
            let color = self.value(key, vars, false)?;
            for &step in steps {
                let op = if step < 0 { "darkened" } else { "lightened" };
                let name = format!("{key}-{op}-{}", i32::abs(step));
                let v = shade(&color, step);
                declarations.push(format!("--{name}: {v};"));
                values[name] = v.into();
            }
        }
        for key in self.defaults.as_object().unwrap().keys() {
            values[key] = self.value(key, vars, false)?.into();
            declarations.push(format!("--{key}: {};", self.value(key, vars, true)?));
        }
        let json = json_text(&values);
        let js = format!("CANVAS_ACTIVE_BRAND_VARIABLES = {json};");
        let css = format!(":root {{\n        {}\n      }}", declarations.join("\n"));
        let prefix = if contrast {
            "variables-high_contrast"
        } else {
            "variables"
        };
        let root = format!("dist/brandable_css/{dir}");
        fs::create_dir_all(Path::new("public").join(&root))?;
        let mut files = [("json", json), ("js", js), ("css", css)];
        if dir == "default" {
            files.rotate_left(1);
        }
        for (extension, text) in files {
            let key = format!("{root}/{prefix}-{}.{extension}", self.digest);
            let path = Path::new("public").join(&key);
            fs::write(&path, text)?;
            if cdn.enabled() {
                cdn.upload(&key)?;
                fs::remove_file(path)?;
            }
        }
        Ok(())
    }
    fn defaults(&self, cdn: &Cdn) -> Result<()> {
        self.write(
            "default",
            &json!({"ic-brand-primary":"#0A5A9E","ic-link-color":"#09508C"}),
            true,
            cdn,
        )?;
        self.write("default", &json!({}), false, cdn)
    }
}

pub fn save_defaults() -> Result<()> {
    let cdn = Cdn::new()?;
    Theme::load(&cdn)?.defaults(&cdn)
}

pub async fn generate(pool: &PgPool, all: bool) -> Result<()> {
    let cdn = Cdn::new()?;
    let theme = Theme::load(&cdn)?;
    if all {
        theme.defaults(&cdn)?;
    }
    let only = env::var("BRAND_CONFIG_MD5").ok();
    let schemas: Vec<(i64, String, String)> = sqlx::query_as(
        r#"SELECT id, COALESCE(name, 'public'),
                  CASE WHEN "default" THEN 'public' ELSE quote_ident(name) END
           FROM public.switchman_shards ORDER BY id"#,
    )
    .fetch_all(pool)
    .await?;
    let environment = env::var("RAILS_ENV").unwrap_or_else(|_| "development".into());
    let mut configs = HashMap::new();
    for (id, _, schema) in &schemas {
        if only.is_none() {
            sqlx::query(&format!("DELETE FROM {schema}.brand_configs b WHERE created_at < now()-interval '7 days'
                AND NOT EXISTS (SELECT FROM {schema}.accounts WHERE brand_config_md5=b.md5)
                AND NOT EXISTS (SELECT FROM {schema}.shared_brand_configs WHERE brand_config_md5=b.md5)")).execute(pool).await?;
        }
        let rows: Vec<(String, Option<String>, Option<String>)> = sqlx::query_as(&format!(
            "SELECT md5,parent_md5,variables FROM {schema}.brand_configs ORDER BY md5"
        ))
        .fetch_all(pool)
        .await?;
        configs.insert(
            *id,
            rows.into_iter()
                .map(|(md5, parent, vars)| (md5, (parent, vars)))
                .collect::<std::collections::BTreeMap<_, _>>(),
        );
    }
    for (id, name, _) in schemas {
        println!("{id}: {environment}:{name}");
        if let Some(key) = &only
            && !configs[&id].contains_key(key)
        {
            return Err(format!("BrandConfig {key} not found").into());
        }
        for key in configs[&id]
            .keys()
            .filter(|k| only.as_ref().is_none_or(|x| x == *k))
        {
            if key.len() != 32 || !key.bytes().all(|b| b.is_ascii_hexdigit()) {
                return Err("invalid brand digest".into());
            }
            let mut vars = json!({});
            let mut seen = HashSet::new();
            let mut next = Some((id, key.as_str()));
            while let Some((shard, digest)) = next {
                if !seen.insert((shard, digest)) {
                    return Err("circular brand inheritance".into());
                }
                let Some((parent, raw)) = configs.get(&shard).and_then(|m| m.get(digest)) else {
                    break;
                };
                if let Some(yaml) = raw {
                    let values = canvas_core::yaml::decode(yaml)?.as_json()?;
                    for (k, v) in values.as_object().ok_or("invalid brand variables")? {
                        if vars.get(k).is_none() {
                            vars[k] = v.clone();
                        }
                    }
                }
                next = match parent.as_deref() {
                    Some(s) => Some(if let Some((n, k)) = s.split_once('~') {
                        (n.parse()?, k)
                    } else {
                        (shard, s)
                    }),
                    None => None,
                };
            }
            theme.write(key, &vars, false, &cdn)?;
        }
    }
    Ok(())
}

#[test]
fn shade_expands_short_hex_and_preserves_alpha() {
    assert_eq!(shade("#0008", 10), "#19191988");
    assert_eq!(shade("#FFFFFF", -10), "#E6E6E6");
}
