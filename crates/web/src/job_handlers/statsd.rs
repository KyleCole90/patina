//! `InstStatsd.settings` (`config/initializers/inst_statsd.rb`): the
//! environment's `config/statsd.yml` section, else Consul's
//! `private/statsd.yml`. `present?` only when it is a non-empty hash.
use canvas_web_core::{api::outgoing_mail, dynamic_settings, routes::auth::otp_mail::config_file};
use yaml_rust2::{Yaml, YamlLoader};

pub(crate) async fn settings() -> Option<Yaml> {
    let settings = match config_file("statsd") {
        Some(file) => file,
        None => {
            // Rails' boot raises on a Consul error with no failsafe file;
            // here StatsD stays off.
            let raw = dynamic_settings::find(None)
                .tree("private")
                .failsafe_cache()
                .fetch(None, outgoing_mail::rails_env() == "test", "statsd.yml", None)
                .await
                .ok()
                .flatten()?;
            YamlLoader::load_from_str(&raw).ok()?.into_iter().next()?
        }
    };
    matches!(&settings, Yaml::Hash(h) if !h.is_empty()).then_some(settings)
}
