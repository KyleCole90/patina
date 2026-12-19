//! The asset manifests and fixed config the layout reads, loaded once from
//! the Rails root (`CANVAS_ROOT`, default the working directory):
//! the webpack manifest (`Canvas::Cdn::Registry::Webpack`), the gulp
//! rev-manifest (`Registry::Gulp`), the brandable_css checksums and
//! handlebars index (`BrandableCSS`), and the JWT key in `config/security.yml`.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use serde_json::{Map, Value};
use sha2::{Digest, Sha256};

pub struct Assets {
    /// `dist/webpack-production` in production or with `USE_OPTIMIZED_JS`, else `dist/webpack-dev`.
    webpack_dir: &'static str,
    /// `Registry#include?`: every webpack and gulp file's real path.
    files: std::collections::HashSet<String>,
    webpack: Map<String, Value>,
    /// gulp `rev-manifest.json`: logical path to fingerprinted path, under `dist/`.
    rev: HashMap<String, String>,
    /// `"bundles/<name>.scss$$$$$$$$$$$<variant>"` to `(combinedChecksum, includesNoVariables)`.
    css: HashMap<String, (String, bool)>,
    /// `brandable_css_handlebars_index.json`, verbatim.
    pub handlebars_index: String,
    /// `BrandableCSS.default_variables_md5`, read off the default brand file name.
    pub default_brand_md5: String,
    /// `CanvasSecurity.jwt_encryption_key`.
    pub jwt_key: String,
    /// `Lti::PlatformStorageController.rev_fingerprint`.
    pub forwarding_rev: String,
}

static ASSETS: OnceLock<Result<Assets, String>> = OnceLock::new();

/// The process's assets. `Err` means a page can't be rendered here.
pub fn get() -> Result<&'static Assets, &'static str> {
    ASSETS
        .get_or_init(|| {
            let root = PathBuf::from(std::env::var("CANVAS_ROOT").unwrap_or_else(|_| ".".into()));
            // `Canvas::Cdn.registry`: production's environment sets
            // USE_OPTIMIZED_JS itself (config/environments/production.rb)
            let optimized = matches!(std::env::var("USE_OPTIMIZED_JS").as_deref(), Ok("1" | "True" | "true"))
                || crate::api::outgoing_mail::rails_env() == "production";
            let assets = Assets::load(&root, optimized);
            if let Err(e) = &assets {
                tracing::error!("page assets: {e}");
            }
            assets
        })
        .as_ref()
        .map_err(|_| "page assets did not load")
}

fn read(path: &Path) -> Result<String, String> {
    std::fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))
}

fn json(path: &Path) -> Result<Map<String, Value>, String> {
    match serde_json::from_str(&read(path)?) {
        Ok(Value::Object(m)) => Ok(m),
        _ => Err(format!("{}: not a JSON object", path.display())),
    }
}

impl Assets {
    pub fn load(root: &Path, optimized: bool) -> Result<Assets, String> {
        let dist = root.join("public/dist");
        let webpack_dir = if optimized { "dist/webpack-production" } else { "dist/webpack-dev" };
        let webpack = json(&root.join("public").join(webpack_dir).join("webpack-manifest.json"))?;
        let rev = json(&dist.join("rev-manifest.json"))?
            .into_iter()
            .filter_map(|(k, v)| Some((k, v.as_str()?.to_string())))
            .collect();
        let css = json(&dist.join("brandable_css/brandable_css_bundles_with_deps.json"))?
            .into_iter()
            .filter_map(|(k, v)| {
                let sum = v.get("combinedChecksum")?.as_str()?.to_string();
                let no_vars = v.get("includesNoVariables").and_then(Value::as_bool) == Some(true);
                Some((k, (sum, no_vars)))
            })
            .collect();
        let handlebars_index =
            read(&dist.join("brandable_css/brandable_css_handlebars_index.json"))?.trim_end().to_string();
        let default_brand_md5 = default_brand_md5(&dist.join("brandable_css/default"))?;
        let jwt_key = jwt_key(&read(&root.join("config/security.yml"))?)?;
        let forwarding_rev = forwarding_rev(root, &rev)?;
        let files = webpack
            .values()
            .filter_map(Value::as_str)
            .map(|f| format!("/{webpack_dir}/{f}"))
            .chain(rev.values().map(|p| format!("/dist/{p}")))
            .collect();
        Ok(Assets {
            webpack_dir,
            files,
            webpack,
            rev,
            css,
            handlebars_index,
            default_brand_md5,
            jwt_key,
            forwarding_rev,
        })
    }

    /// `Registry::Gulp#url_for`: `/dist/<fingerprinted>`, or `None` when the
    /// manifest lacks the path.
    pub fn url_for(&self, logical: &str) -> Option<String> {
        self.rev.get(logical.trim_start_matches('/')).map(|p| format!("/dist/{p}"))
    }

    /// `Canvas::Cdn::RevvedAssetUrls#path_to_asset`: the fingerprinted
    /// `/dist/...` URL from `rev-manifest.json`, or `/<logical>` when absent.
    pub fn path_to_asset(&self, logical: &str) -> String {
        self.url_for(logical)
            .unwrap_or_else(|| format!("/{}", logical.trim_start_matches('/')))
    }

    /// `path` as an asset tag helper writes it: `Canvas::Cdn.asset_host_for`
    /// puts the CDN host (`host`, from [`crate::cdn::asset_host`]) on the
    /// brandable_css files and the files the registry tracks.
    pub fn hosted(&self, host: Option<&str>, path: String) -> String {
        match host {
            Some(h) if path.starts_with("/dist/brandable_css") || self.files.contains(&path) => crate::cdn::join(h, &path),
            _ => path,
        }
    }

    /// `path_to_asset` as a view helper (`image_tag`, ...) calls it for a
    /// request over `scheme`: the fingerprinted path with the CDN host.
    pub fn tag_path(&self, scheme: &str, logical: &str) -> String {
        self.hosted(crate::cdn::asset_host(scheme).as_deref(), self.path_to_asset(logical))
    }

    /// [`Assets::url_for`] with the CDN host a view helper puts on it.
    pub fn url_for_tag(&self, scheme: &str, logical: &str) -> Option<String> {
        self.url_for(logical).map(|p| self.hosted(crate::cdn::asset_host(scheme).as_deref(), p))
    }

    /// `Registry::Webpack#scripts_for`.
    pub fn scripts_for(&self, bundle: &str) -> Vec<String> {
        match self.webpack.get(bundle).and_then(Value::as_str) {
            Some(f) => vec![format!("/{}/{f}", self.webpack_dir)],
            None => vec![],
        }
    }

    /// `Registry::Webpack#entries`: every `-entry-` chunk, `main-entry` last.
    pub fn entries(&self) -> Vec<String> {
        let all: Vec<String> = self
            .webpack
            .values()
            .filter_map(Value::as_str)
            .filter(|f| f.contains("-entry-") && f.ends_with(".js") && !f.ends_with(".map.js"))
            .map(|f| format!("/{}/{f}", self.webpack_dir))
            .collect();
        let (main, mut other): (Vec<String>, Vec<String>) =
            all.into_iter().partition(|f| f.contains("main-entry"));
        other.extend(main);
        let mut seen = std::collections::HashSet::new();
        other.retain(|f| seen.insert(f.clone()));
        other
    }

    /// `css_url_for(bundle)` for a variant (`css_variant`).
    pub fn css_url(&self, bundle: &str, variant: &str) -> Result<String, &'static str> {
        let path = format!("bundles/{bundle}");
        let key = format!("{path}.scss$$$$$$$$$$${variant}");
        let (sum, no_vars) = self.css.get(&key).ok_or("css bundle without a fingerprint")?;
        let dir = if *no_vars { "no_variables" } else { variant };
        Ok(format!("/dist/brandable_css/{dir}/{path}-{sum}.css"))
    }

    /// `BrandableCSS.public_default_path`, with the leading slash `active_brand_config_url` adds.
    pub fn default_brand_url(&self, kind: &str, high_contrast: bool) -> String {
        let hc = if high_contrast { "-high_contrast" } else { "" };
        format!("/dist/brandable_css/default/variables{hc}-{}.{kind}", self.default_brand_md5)
    }
}

/// The one `variables-<md5>.css` in `public/dist/brandable_css/default`.
fn default_brand_md5(dir: &Path) -> Result<String, String> {
    let mut found = vec![];
    for e in std::fs::read_dir(dir).map_err(|e| format!("{}: {e}", dir.display()))? {
        let name = e.map_err(|e| e.to_string())?.file_name().to_string_lossy().into_owned();
        if let Some(md5) = name.strip_prefix("variables-").and_then(|n| n.strip_suffix(".css")) {
            if !md5.starts_with("high_contrast") {
                found.push(md5.to_string());
            }
        }
    }
    match found.as_slice() {
        [one] => Ok(one.clone()),
        _ => Err(format!("{}: want one default variables css, found {found:?}", dir.display())),
    }
}

/// `config/security.yml`'s `jwt_encryption_keys`, the first key: a `test:`
/// block of its own, else the block it merges with `<<:`.
fn jwt_key(yml: &str) -> Result<String, String> {
    let docs = yaml_rust2::YamlLoader::load_from_str(yml).map_err(|e| format!("security.yml: {e}"))?;
    let doc = docs.first().ok_or("security.yml is empty")?;
    let env = if std::env::var("RAILS_ENV").as_deref() == Ok("production") { "production" } else { "test" };
    let mut block = &doc[env];
    for _ in 0..4 {
        if let Some(k) = block["jwt_encryption_keys"][0].as_str() {
            return Ok(k.to_string());
        }
        block = &block["<<"];
    }
    Err("security.yml: no jwt_encryption_keys".into())
}

/// `"#{js_rev}-#{RB_REV}"`: the forwarder script's fingerprint, then the
/// first 16 hex chars of SHA-256 over the controller and its view.
fn forwarding_rev(root: &Path, rev: &HashMap<String, String>) -> Result<String, String> {
    let js = rev
        .get("javascripts/lti_post_message_forwarding.js")
        .ok_or("rev-manifest lacks lti_post_message_forwarding.js")?;
    let js_rev = js.rsplit('-').next().and_then(|s| s.split('.').next()).unwrap_or_default();
    let mut code = read(&root.join("app/controllers/lti/platform_storage_controller.rb"))?;
    code.push_str(&read(&root.join("app/views/lti/platform_storage/post_message_forwarding.html.erb"))?);
    let rb: String = Sha256::digest(code.as_bytes()).iter().map(|b| format!("{b:02x}")).collect();
    Ok(format!("{js_rev}-{}", &rb[..16]))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn jwt_key_follows_the_merge_key() {
        let yml = "production: &default\n  jwt_encryption_keys:\n    - abc\ntest:\n  <<: *default\n";
        assert_eq!(jwt_key(yml).unwrap(), "abc");
    }

    #[test]
    fn path_to_asset_falls_back_to_unfingerprinted_path() {
        let mut rev = HashMap::new();
        rev.insert("timezone/Etc/UTC.js".into(), "timezone/Etc/UTC-abc.js".into());
        let a = Assets {
            webpack_dir: "dist/webpack-dev",
            files: Default::default(),
            webpack: Map::new(),
            rev,
            css: HashMap::new(),
            handlebars_index: String::new(),
            default_brand_md5: String::new(),
            jwt_key: String::new(),
            forwarding_rev: String::new(),
        };
        assert_eq!(a.path_to_asset("timezone/Etc/UTC.js"), "/dist/timezone/Etc/UTC-abc.js");
        assert_eq!(a.path_to_asset("/timezone/Etc/UTC.js"), "/dist/timezone/Etc/UTC-abc.js");
        assert_eq!(a.path_to_asset("timezone/Custom/Zone.js"), "/timezone/Custom/Zone.js");
        assert_eq!(a.path_to_asset("/timezone/Custom/Zone.js"), "/timezone/Custom/Zone.js");
    }
}
