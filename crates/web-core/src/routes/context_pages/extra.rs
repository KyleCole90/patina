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
