//! The part of `routes::assignments::groups_api` other areas use; the rest is in
//! rust/crates/web-assignments/src/routes/assignments/groups_api.rs.



/// Parse `PluginSetting` YAML for `assignment_freezer` and evaluate
/// `Canvas::Plugin.value_to_boolean(settings[attr])`.
pub fn freezer_attr_enabled(raw_yaml: &str, attr: &str) -> bool {
    let Ok(val) = canvas_core::yaml::decode(raw_yaml) else {
        return false;
    };
    match val.get(attr) {
        Some(canvas_core::yaml::Value::Bool(b)) => *b,
        Some(canvas_core::yaml::Value::Int(i)) => *i == 1,
        Some(canvas_core::yaml::Value::Str(s)) => matches!(
            s.trim().to_ascii_lowercase().as_str(),
            "yes" | "y" | "true" | "t" | "on" | "1"
        ),
        _ => false,
    }
}
