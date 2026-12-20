//! The part of `routes::groups_collab::conf_writes` other areas use; the rest is in
//! rust/crates/web-groups/src/routes/groups_collab/conf_writes.rs.

use canvas_core::yaml::{self, RubyValue};
use crate::api::Fallback;

/// A conference plugin the port models.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Plugin {
    Wimba,
    BigBlueButton,
    /// `conference_type = "LtiConference"` sets the class with or without a
    /// configured tool; `lti_tool_valid` checks the tool.
    Lti,
}

impl Plugin {
    pub fn from_type(t: &str) -> Option<Plugin> {
        match t {
            "Wimba" => Some(Plugin::Wimba),
            "BigBlueButton" => Some(Plugin::BigBlueButton),
            "LtiConference" => Some(Plugin::Lti),
            _ => None,
        }
    }
    pub fn conference_type(self) -> &'static str {
        match self {
            Self::Wimba => "Wimba",
            Self::BigBlueButton => "BigBlueButton",
            Self::Lti => "LtiConference",
        }
    }
    /// `conference_type=` finds the type: LtiConference always, a plugin's
    /// type only while the plugin is enabled.
    pub fn assignable(self, enabled: &[String]) -> bool {
        match self {
            Plugin::Lti => true,
            p => enabled.iter().any(|n| n == p.plugin_name()),
        }
    }
    pub fn plugin_name(self) -> &'static str {
        match self {
            Plugin::Wimba => "wimba",
            Plugin::BigBlueButton => "big_blue_button",
            Plugin::Lti => "",
        }
    }
    pub fn class_name(self) -> &'static str {
        match self {
            Plugin::Wimba => "WimbaConference",
            Plugin::BigBlueButton => "BigBlueButtonConference",
            Plugin::Lti => "LtiConference",
        }
    }
    /// `has_advanced_settings`: `respond_to?(:admin_settings_url)`.
    pub fn has_advanced_settings(self) -> i64 {
        match self {
            Plugin::Wimba => 1,
            Plugin::BigBlueButton | Plugin::Lti => 0,
        }
    }
    /// `user_setting_fields`, in declaration order, with `type: :boolean` or not.
    pub fn user_setting_fields(self) -> &'static [(&'static str, bool)] {
        match self {
            Plugin::Wimba | Plugin::Lti => &[],
            Plugin::BigBlueButton => &[
                ("record", true),
                ("scheduled_date", false),
                ("create_time", false),
                ("share_webcam", true),
                ("share_microphone", true),
                ("send_public_chat", true),
                ("send_private_chat", true),
                ("enable_waiting_room", true),
                ("share_other_webcams", true),
            ],
        }
    }
}

/// `cast_setting(value, type)` for one user setting field.
pub fn cast_user_setting(value: RubyValue, boolean: bool) -> RubyValue {
    if !boolean {
        return value;
    }
    let text = match &value {
        RubyValue::Str(s) | RubyValue::Symbol(s) => s.clone(),
        RubyValue::Bool(b) => b.to_string(),
        RubyValue::Int(n) => n.to_string(),
        RubyValue::BigInt(n) => n.to_string(),
        RubyValue::Nil => String::new(),
        _ => "x".into(),
    };
    RubyValue::Bool(matches!(text.as_str(), "1" | "on" | "true"))
}

/// `merge_user_settings` on a `settings` hash: each field of `plugin` (the
/// `type` column's class) set to the cast of `user`'s value (the given user
/// settings, else the stored ones).
pub fn merge_user_settings(settings: &mut Vec<(RubyValue, RubyValue)>, plugin: Plugin, user: Option<&[(String, RubyValue)]>) {
    for (name, boolean) in plugin.user_setting_fields() {
        let key = RubyValue::Symbol((*name).to_string());
        let current = match user {
            Some(u) => u.iter().find(|(k, _)| k == name).map_or(RubyValue::Nil, |(_, v)| v.clone()),
            None => settings.iter().find(|(k, _)| *k == key).map_or(RubyValue::Nil, |(_, v)| v.clone()),
        };
        let v = cast_user_setting(current, *boolean);
        match settings.iter_mut().find(|(k, _)| *k == key) {
            Some(entry) => entry.1 = v,
            None => settings.push((key, v)),
        }
    }
}

pub fn merge_bbb_settings(
    entries: &mut Vec<(RubyValue, RubyValue)>,
    given: Option<&[(String, RubyValue)]>,
) {
    merge_user_settings(entries, Plugin::BigBlueButton, given);
}

/// The Ruby class of a decoded YAML scalar or object.
pub fn ruby_class(v: &yaml::Value) -> String {
    match v {
        yaml::Value::Float(_) => "Float".into(),
        yaml::Value::BigDecimal(_) => "BigDecimal".into(),
        yaml::Value::Date(_) => "Date".into(),
        yaml::Value::Time(_) => "Time".into(),
        yaml::Value::DateTime(_) => "DateTime".into(),
        yaml::Value::Object { class, .. } => class.clone(),
        _ => "Object".into(),
    }
}

pub fn decode_settings(raw: Option<&str>) -> Result<Vec<(RubyValue, RubyValue)>, Fallback> {
    let Some(raw) = raw.filter(|r| !r.trim().is_empty()) else { return Ok(vec![]) };
    match crate::api::raised::yaml(raw)? {
        yaml::Value::Hash(entries) => Ok(entries.into_iter().map(|(k, v)| (k.into(), v.into())).collect()),
        // indifferent access: its string keys answer the symbol lookups
        yaml::Value::HashWithIndifferentAccess(entries) => Ok(entries
            .into_iter()
            .map(|(k, v)| match k {
                yaml::Value::Str(k) => (RubyValue::Symbol(k), v.into()),
                k => (k.into(), v.into()),
            })
            .collect()),
        yaml::Value::Nil => Ok(vec![]),
        // `settings[key]` on what the column holds
        yaml::Value::Str(_) | yaml::Value::Binary(_) | yaml::Value::Symbol(_) | yaml::Value::Array(_) | yaml::Value::Int(_) | yaml::Value::BigInt(_) => {
            Err(Fallback::raised("TypeError", "no implicit conversion of Symbol into Integer".into()))
        }
        yaml::Value::Bool(b) => Err(Fallback::raised("NoMethodError", format!("undefined method '[]' for {b}"))),
        other => Err(Fallback::raised("NoMethodError", format!("undefined method '[]' for an instance of {}", ruby_class(&other)))),
    }
}
