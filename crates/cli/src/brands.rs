//! BrandableCSS variable files for the default theme and account themes,
//! rendered by the theme `BrandConfig#save_all_files!` uses
//! (`canvas_migrate::brand::Theme`).
use crate::{Result, cdn::Cdn};
use canvas_migrate::brand::{HIGH_CONTRAST, Theme};
use serde_json::Value;
use sqlx::PgPool;
use std::{
    collections::{HashMap, HashSet},
    env, fs,
    path::Path,
};

fn load(cdn: &Cdn) -> Result<Theme> {
    let environment = env::var("RAILS_ENV").unwrap_or_else(|_| "development".into());
    Ok(Theme::load(&environment, cdn.host()).map_err(|e| e.to_string())?)
}

/// `BrandConfig#save_all_files!` (json, js, css) and
/// `BrandableCSS.save_default!` (js, css, json), uploaded and removed
/// when the CDN is enabled.
fn write(theme: &Theme, dir: &str, vars: &HashMap<String, String>, contrast: bool, cdn: &Cdn) -> Result<()> {
    let files = theme.render(vars).map_err(|e| e.to_string())?;
    let prefix = if contrast { "variables-high_contrast" } else { "variables" };
    let root = format!("dist/brandable_css/{dir}");
    fs::create_dir_all(Path::new("public").join(&root))?;
    let mut files = [("json", files.json), ("js", files.js), ("css", files.css)];
    if dir == "default" {
        files.rotate_left(1);
    }
    for (extension, text) in files {
        let key = format!("{root}/{prefix}-{}.{extension}", theme.digest);
        let path = Path::new("public").join(&key);
        fs::write(&path, text)?;
        if cdn.enabled() {
            cdn.upload(&key)?;
            fs::remove_file(path)?;
        }
    }
    Ok(())
}

/// `BrandableCSS.save_default_files!`: high contrast first.
fn defaults(theme: &Theme, cdn: &Cdn) -> Result<()> {
    let contrast = HIGH_CONTRAST.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect();
    write(theme, "default", &contrast, true, cdn)?;
    write(theme, "default", &HashMap::new(), false, cdn)
}

pub fn save_defaults() -> Result<()> {
    let cdn = Cdn::blocking()?;
    defaults(&load(&cdn)?, &cdn)
}

pub async fn generate(pool: &PgPool, all: bool) -> Result<()> {
    let cdn = Cdn::new().await?;
    let theme = load(&cdn)?;
    if all {
        defaults(&theme, &cdn)?;
    }
    let only = env::var("BRAND_CONFIG_MD5").ok();
    let environment = env::var("RAILS_ENV").unwrap_or_else(|_| "development".into());
    // `Shard.with_each_shard`: every shard on every database server, in
    // Switchman's order, each read through its own server's connection.
    let shards: Vec<(i64, String, String)> = sqlx::query_as(
        r#"SELECT id, concat_ws(':', coalesce(database_server_id, $1), name),
                  CASE WHEN "default" THEN 'public' ELSE quote_ident(coalesce(name, 'public')) END
           FROM public.switchman_shards
           ORDER BY database_server_id IS NOT NULL, database_server_id, id"#,
    )
    .bind(&environment)
    .fetch_all(pool)
    .await?;
    let mut configs = HashMap::new();
    for (id, _, schema) in &shards {
        let db = canvas_db::shards::shard_pool(pool, *id).await?.unwrap_or_else(|| pool.clone());
        if only.is_none() {
            sqlx::query(&format!("DELETE FROM {schema}.brand_configs b WHERE created_at < now()-interval '7 days'
                AND NOT EXISTS (SELECT FROM {schema}.accounts WHERE brand_config_md5=b.md5)
                AND NOT EXISTS (SELECT FROM {schema}.shared_brand_configs WHERE brand_config_md5=b.md5)")).execute(&db).await?;
        }
        let rows: Vec<(String, Option<String>, Option<String>)> = sqlx::query_as(&format!(
            "SELECT md5,parent_md5,variables FROM {schema}.brand_configs ORDER BY md5"
        ))
        .fetch_all(&db)
        .await?;
        configs.insert(
            *id,
            rows.into_iter()
                .map(|(md5, parent, vars)| (md5, (parent, vars)))
                .collect::<std::collections::BTreeMap<_, _>>(),
        );
    }
    for (id, description, _) in shards {
        println!("{id}: {description}");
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
            let mut vars = HashMap::new();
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
                        if let Value::String(v) = v {
                            vars.entry(k.clone()).or_insert_with(|| v.clone());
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
            write(&theme, key, &vars, false, &cdn)?;
        }
    }
    Ok(())
}
