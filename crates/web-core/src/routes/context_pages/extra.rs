//! The part of `routes::context_pages::extra` other areas use; the rest is in
//! rust/crates/web-courses/src/routes/context_pages/extra.rs.



/// `config/domain.yml`'s section for the Rails env (`ConfigFile.load("domain")`):
/// its `domain` and `files_domain`, read once.
pub fn domain_config(test_mode: bool) -> &'static (Option<String>, Option<String>) {
    static CFG: std::sync::OnceLock<(Option<String>, Option<String>)> = std::sync::OnceLock::new();
    CFG.get_or_init(|| {
        let root = std::env::var("CANVAS_ROOT").unwrap_or_else(|_| ".".into());
        let text = std::fs::read_to_string(std::path::Path::new(&root).join("config/domain.yml")).unwrap_or_default();
        let doc = yaml_rust2::YamlLoader::load_from_str(&text).ok().and_then(|d| d.into_iter().next());
        let env = crate::dynamic_settings::rails_env(test_mode);
        let get = |k: &str| {
            let v = &doc.as_ref()?[env.as_str()][k];
            match v {
                yaml_rust2::Yaml::String(s) => Some(s.clone()),
                yaml_rust2::Yaml::Integer(i) => Some(i.to_string()),
                yaml_rust2::Yaml::Real(r) => Some(r.clone()),
                _ => None,
            }
        };
        (get("domain"), get("files_domain"))
    })
}

/// `HostUrl.default_host`: the test harness's host (`X-Canvas-Test-Host`),
/// else domain.yml's `domain`, else `RAILS_HOST_WITH_PORT`.
pub fn default_host(test_mode: bool, test_host: Option<&str>) -> String {
    match test_host {
        Some(h) => h.to_string(),
        None => domain_config(test_mode).0.clone().unwrap_or_else(crate::routes::files::default_canvas_host),
    }
}

/// `HostUrl.file_host`: domain.yml's `files_domain`, else [`default_host`].
pub fn file_host(test_mode: bool, test_host: Option<&str>) -> String {
    match (test_host, &domain_config(test_mode).1) {
        (None, Some(files)) => files.clone(),
        _ => default_host(test_mode, test_host),
    }
}

/// `HostUrl.protocol`: domain.yml's `ssl`, else `file_store.yml`'s `secure`,
/// else https in production only. Read once.
pub fn protocol(test_mode: bool) -> &'static str {
    static P: std::sync::OnceLock<&'static str> = std::sync::OnceLock::new();
    P.get_or_init(|| {
        let env = crate::dynamic_settings::rails_env(test_mode);
        let root = std::path::PathBuf::from(std::env::var("CANVAS_ROOT").unwrap_or_else(|_| ".".into()));
        let section = |file: &str, key: &str| {
            let text = std::fs::read_to_string(root.join("config").join(file)).ok()?;
            let doc = yaml_rust2::YamlLoader::load_from_str(&text).ok()?.into_iter().next()?;
            let v = &doc[env.as_str()][key];
            (!v.is_badvalue() && !v.is_null()).then(|| matches!(v, yaml_rust2::Yaml::Boolean(true)) || v.as_str() == Some("true"))
        };
        let secure = section("domain.yml", "ssl")
            .or_else(|| section("file_store.yml", "secure"))
            .unwrap_or(env == "production");
        if secure { "https" } else { "http" }
    })
}
