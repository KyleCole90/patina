//! `ContextExternalTool` settings, placements, visibility, URL matching,
//! identity hash, and `Api::V1::ExternalTools#external_tool_json`.

pub use canvas_web_core::routes::lti::settings::*;


/// `ContextExternalTool::STANDARD_EXTENSION_KEYS`.
pub const STANDARD_EXTENSION_KEYS: &[&str] = &[
    "canvas_icon_class",
    "custom_fields",
    "default",
    "display_type",
    "enabled",
    "icon_svg_path_64",
    "icon_url",
    "message_type",
    "prefer_sis_email",
    "required_permissions",
    "launch_height",
    "launch_width",
    "launch_method",
    "selection_height",
    "selection_width",
    "text",
    "labels",
    "windowTarget",
    "url",
    "target_link_uri",
    "root_account_only",
    "visibility",
];

pub fn extension_keys_for_placement(placement: &str) -> Vec<&'static str> {
    let mut keys = STANDARD_EXTENSION_KEYS.to_vec();
    match placement {
        "file_menu" => keys.push("accept_media_types"),
        "editor_button" => keys.push("use_tray"),
        "submission_type_selection" => {
            keys.push("description");
            keys.push("require_resource_selection");
        }
        _ => {}
    }
    keys
}
