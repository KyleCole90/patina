//! ContextExternalTool#process_extended_configuration and the non-persisting
//! branch of Importers::ContextExternalToolImporter.import_from_migration.

use roxmltree::Node;
use serde_json::{Map, Value, json};

use super::{ALL_PLACEMENTS, str_to_bool};
use crate::api::Fallback;
use crate::canvas_http::{self, HttpError};

type Error = (&'static str, &'static str);

#[derive(Default)]
pub(super) struct Config {
    pub error: Option<Error>,
    pub settings: Option<Map<String, Value>>,
    pub name: Option<String>,
    pub description: Option<String>,
    pub url: Option<String>,
    pub domain: Option<String>,
    pub privacy: Option<String>,
    pub not_selectable: Option<bool>,
    pub tool_id: Option<String>,
    pub lti_version: Option<String>,
    pub key: Option<String>,
    pub secret: Option<String>,
}

pub(super) async fn load(kind: Option<String>, xml: Option<String>, url: Option<String>, test_mode: bool) -> Result<Config, Fallback> {
    let (field, value) = match kind.as_deref() {
        Some("by_xml") => ("config_xml", xml),
        Some("by_url") => ("config_url", url),
        _ => return Ok(Config::default()),
    };
    let error = |message| Config { error: Some((field, message)), ..Config::default() };
    let Some(raw) = value.filter(|s| !s.trim().is_empty()) else {
        return Ok(error("can't be blank"));
    };
    let body = if field == "config_url" {
        if let Some((scheme, host)) = raw.split_once("://")
            && !host.is_empty() && !matches!(scheme.to_ascii_lowercase().as_str(), "http" | "https")
        {
            return Err(Fallback::raised("ArgumentError", "ArgumentError".into()));
        }
        match canvas_http::get(&raw, 10, test_mode).await {
            Ok(response) => String::from_utf8_lossy(&response.body).into_owned(),
            Err(HttpError::ReadTimeout | HttpError::OpenTimeout) => {
                return Ok(error("could not retrieve configuration, the server response timed out"));
            }
            Err(_) => return Ok(error("Invalid URL")),
        }
    } else {
        raw
    };
    Ok(parse(&body).unwrap_or_else(error))
}

fn properties(node: Node) -> Map<String, Value> {
    let mut fields = Map::new();
    for child in node.children().filter(Node::is_element) {
        let name = child.attribute("name").unwrap_or_default();
        match child.tag_name().name() {
            "property" => fields.insert(name.into(), Value::String(content(child))),
            "options" => fields.insert(name.into(), Value::Object(properties(child))),
            "custom" => fields.insert("custom_fields".into(), Value::Object(properties(child))),
            _ => continue,
        };
    }
    fields
}

fn content(node: Node) -> String {
    node.descendants().filter(Node::is_text).filter_map(|d| d.text()).collect::<String>().trim().to_owned()
}

fn bad_url(url: &str) -> bool {
    url.split(['&', ';', '\n']).any(|pair| pair.matches('=').count() > 1)
}

fn check_urls(value: &Value) -> bool {
    match value {
        Value::Array(items) => items.iter().any(check_urls),
        Value::Object(fields) => fields.get("url").and_then(Value::as_str).is_some_and(bad_url)
            || fields.values().any(check_urls),
        _ => false,
    }
}

/// CC::Importer::BLTIConverter. Prefixes are arbitrary, but only properties
/// in the Basic LTI namespace belong to the cartridge.
fn parse(xml: &str) -> Result<Config, &'static str> {
    const INVALID: &str = "Invalid XML Configuration";
    const BLTI: &str = "http://www.imsglobal.org/xsd/imsbasiclti_v1p0";
    let document = roxmltree::Document::parse(xml).map_err(|_| INVALID)?;
    let root = document.root_element();
    if !root.namespaces().any(|n| n.uri().to_ascii_lowercase().contains("imsglobal")) {
        return Err(INVALID);
    }
    let namespace = root.namespaces().find(|n| n.name().is_some() && n.uri() == BLTI)
        .map(|n| n.uri()).or_else(|| root.lookup_namespace_uri(Some("blti")));
    let children = || root.children().filter(|n| {
        root.has_tag_name("cartridge_basiclti_link") && n.is_element() && n.tag_name().namespace() == namespace
    });
    let first = |name: &str| children().find(|n| n.tag_name().name() == name);
    let field = |name: &str| first(name).map(content);
    let mut config = Config {
        name: field("title"),
        description: field("description"),
        url: field("secure_launch_url").or_else(|| field("launch_url")).filter(|s| !s.is_empty()),
        ..Config::default()
    };
    let mut settings = Map::new();
    let mut vendors: Vec<Value> = vec![];
    let mut has_extensions = false;
    for extension in children().filter(|n| n.tag_name().name() == "extensions") {
        has_extensions = true;
        let platform = extension.attribute("platform");
        let mut fields = properties(extension);
        if platform == Some("canvas.instructure.com") {
            let mut take = |name| fields.remove(name).and_then(|v| v.as_str().map(str::to_string));
            config.privacy = take("privacy_level");
            config.not_selectable = take("not_selectable").as_deref().map(str_to_bool);
            config.domain = take("domain").filter(|s| !s.is_empty());
            config.key = take("consumer_key");
            config.secret = take("shared_secret");
            config.tool_id = take("tool_id");
            config.lti_version = take("lti_version");
            fields.remove("outcome");
            settings = fields;
        } else if let Some(vendor) = vendors.iter_mut().find(|v| v["platform"].as_str() == platform) {
            vendor["custom_fields"].as_object_mut().expect("vendor fields").extend(fields);
        } else {
            vendors.push(json!({"platform": platform, "custom_fields": fields}));
        }
    }
    if let Some(icon) = field("icon") {
        settings.insert("icon_url".into(), json!(icon));
    }
    if has_extensions {
        settings.insert("vendor_extensions".into(), Value::Array(vendors));
    }
    for &placement in ALL_PLACEMENTS {
        if let Some(Value::Object(options)) = settings.get_mut(placement) {
            if let Some(enabled) = options.get("enabled").and_then(Value::as_str) {
                options.insert("enabled".into(), json!(str_to_bool(enabled)));
            }
            if options.get("enabled") == Some(&Value::Bool(false)) {
                let inactive = settings.remove(placement).expect("present placement");
                if let Some(map) = settings.entry("inactive_placements").or_insert_with(|| json!({})).as_object_mut() {
                    map.insert(placement.into(), inactive);
                }
                if placement == "resource_selection" {
                    config.not_selectable = Some(true);
                }
            }
        }
    }
    let custom = first("custom").map(properties).unwrap_or_default();
    if let Some(map) = settings.entry("custom_fields").or_insert_with(|| json!({})).as_object_mut() {
        map.extend(custom);
    }
    if config.url.as_deref().is_some_and(bad_url) || settings.values().any(check_urls) {
        return Err("Invalid url in xml. Ampersands must be escaped.");
    }
    config.settings = Some(settings);
    Ok(config)
}
