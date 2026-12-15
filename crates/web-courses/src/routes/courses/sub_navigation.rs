//! `ContextExternalToolsHelper#external_tool_menu_item_tag` on course pages.

use crate::api::{Fallback, Param, Params};
use crate::page::nav::esc;
use serde_json::Value;

#[derive(Clone, Copy)]
pub(super) enum Placement {
    Home,
    Settings,
}

pub(super) fn links(tools: &[Value], placement: Placement) -> Result<String, Fallback> {
    let (key, attrs) = match placement {
        Placement::Home => (
            "course_home_sub_navigation",
            r#"id="import_from_commons_btn" class="btn button-sidebar-wide course-home-sub-navigation-lti""#,
        ),
        Placement::Settings => (
            "course_settings_sub_navigation",
            r#"class="Button Button--link Button--link--has-divider Button--course-settings course-settings-sub-navigation-lti""#,
        ),
    };
    let mut out = String::new();
    for tool in tools {
        // `external_tools_display_hashes` supplies the id, URL and label.
        // Extension settings can also be non-string YAML values.
        let fields = Params::from_query("").with_json(tool.as_object().expect("tool display hash").clone());
        let attr = |name| esc(fields.get(name).unwrap_or_default());
        let method = match fields.value("launch_method") {
            Some(Param::List(items)) => items.iter().map(Param::ruby_to_s).collect::<Vec<_>>().join(" "),
            Some(value) => value.ruby_to_s(),
            None => String::new(),
        };
        let present = |name| fields.value(name).filter(|v| !matches!(v, Param::Null | Param::Bool(false)));
        let icon = if let Some(class) = present("canvas_icon_class") {
            format!("  <i class=\"{}\"></i>\n", esc(&class.ruby_to_s()))
        } else if let Some(url) = present("icon_url") {
            format!("  <img class=\"icon lti_tool_icon\" alt=\"\" src=\"{}\" />\n", esc(&url.ruby_to_s()))
        } else {
            String::new()
        };
        let icon = match placement {
            Placement::Home => format!("\n\n\n{icon}"),
            Placement::Settings => crate::user_content::sanitize(&icon.split_whitespace().collect::<Vec<_>>().join(" "))?,
        };
        out.push_str(&format!(
            r#"<a href="{}" data-tool-id="{}" data-tool-launch-type="{key}" data-tool-launch-method="{}" {attrs}>{icon}{}</a>"#,
            attr("base_url"), attr("id"), esc(&method), attr("title"),
        ));
    }
    Ok(out)
}
