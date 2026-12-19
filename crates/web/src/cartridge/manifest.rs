//! CC::Manifest for Canvas cartridges without module organization.
use canvas_web_core::{file_store::md5_hex, redirect::html_escape};
use roxmltree::{Document, Node};
use std::fmt::Write;

pub fn key(asset_string: &str, prefix: &str, global: bool) -> String {
    key_on_shard(asset_string, prefix, global, 0)
}

pub fn key_on_shard(asset_string: &str, prefix: &str, global: bool, shard_id: i64) -> String {
    let scope = if global { 'g' } else { 'i' };
    let globalized;
    let body = if global && shard_id > 0 {
        if let Some((head, tail)) = asset_string.rsplit_once('_')
            && let Ok(id) = tail.parse::<i64>()
            && id < canvas_core::id::IDS_PER_SHARD
        {
            globalized = format!("{head}_{}", shard_id * canvas_core::id::IDS_PER_SHARD + id);
            globalized.as_str()
        } else {
            asset_string
        }
    } else {
        asset_string
    };
    format!("{scope}{}", md5_hex(format!("{prefix}{body}").as_bytes()))
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Version {
    V11,
    V13,
}

impl Version {
    fn metadata(self) -> (&'static str, &'static str) {
        match self {
            Self::V11 => (
                "1.1.0",
                r#""http://www.imsglobal.org/xsd/imsccv1p1/imscp_v1p1" xmlns:lom="http://ltsc.ieee.org/xsd/imsccv1p1/LOM/resource" xmlns:lomimscc="http://ltsc.ieee.org/xsd/imsccv1p1/LOM/manifest" xmlns:xsi="http://www.w3.org/2001/XMLSchema-instance" xsi:schemaLocation="http://www.imsglobal.org/xsd/imsccv1p1/imscp_v1p1 http://www.imsglobal.org/profile/cc/ccv1p1/ccv1p1_imscp_v1p2_v1p0.xsd http://ltsc.ieee.org/xsd/imsccv1p1/LOM/resource http://www.imsglobal.org/profile/cc/ccv1p1/LOM/ccv1p1_lomresource_v1p0.xsd http://ltsc.ieee.org/xsd/imsccv1p1/LOM/manifest http://www.imsglobal.org/profile/cc/ccv1p1/LOM/ccv1p1_lommanifest_v1p0.xsd""#,
            ),
            Self::V13 => (
                "1.3.0",
                r#""http://www.imsglobal.org/xsd/imsccv1p3/imscp_v1p1" xmlns:lom="http://ltsc.ieee.org/xsd/imsccv1p3/LOM/resource" xmlns:lomimscc="http://ltsc.ieee.org/xsd/imsccv1p3/LOM/manifest" xmlns:cpx="http://www.imsglobal.org/xsd/imsccv1p3/imscp_extensionv1p2" xmlns:xsi="http://www.w3.org/2001/XMLSchema-instance" xsi:schemaLocation="http://ltsc.ieee.org/xsd/imsccv1p3/LOM/resource http://www.imsglobal.org/profile/cc/ccv1p3/LOM/ccv1p3_lomresource_v1p0.xsd http://www.imsglobal.org/xsd/imsccv1p3/imscp_v1p1 http://www.imsglobal.org/profile/cc/ccv1p3/ccv1p3_imscp_v1p2_v1p0.xsd http://ltsc.ieee.org/xsd/imsccv1p3/LOM/manifest http://www.imsglobal.org/profile/cc/ccv1p3/LOM/ccv1p3_lommanifest_v1p0.xsd http://www.imsglobal.org/xsd/imsccv1p3/imscp_extensionv1p2 http://www.imsglobal.org/profile/cc/ccv1p3/ccv1p3_cpextensionv1p2_v1p0.xsd""#,
            ),
        }
    }
}

#[derive(Debug, PartialEq, Default)]
pub struct Resource {
    pub id: String,
    pub kind: String,
    pub href: String,
    pub files: Vec<String>,
    pub dependencies: Vec<String>,
    pub variant: Option<(String, String)>,
    /// `type` before `identifier` (how `add_file_to_manifest` orders them)
    pub type_first: bool,
    pub intendeduse: Option<String>,
    /// raw `<metadata>` block, already indented
    pub metadata: Option<String>,
}

#[derive(Debug, PartialEq)]
pub struct Manifest {
    pub version: Version,
    pub id: String,
    pub title: String,
    pub date: String,
    pub rights: String,
    /// module `<item>`s under `LearningModules`, already indented
    pub organizations: String,
    pub resources: Vec<Resource>,
}

pub(super) fn attr<'a>(n: Node<'a, '_>, name: &str) -> Result<&'a str, String> {
    n.attribute(name)
        .ok_or_else(|| format!("missing {name} on {}", n.tag_name().name()))
}

pub(super) fn child<'a, 'b>(n: Node<'a, 'b>, name: &str) -> Option<Node<'a, 'b>> {
    n.children().find(|c| c.tag_name().name() == name)
}

impl Manifest {
    pub fn parse(xml: &str) -> Result<Self, String> {
        let doc = Document::parse(xml).map_err(|e| e.to_string())?;
        let root = doc.root_element();
        let version = match (root.tag_name().name(), root.tag_name().namespace()) {
            ("manifest", Some("http://www.imsglobal.org/xsd/imsccv1p1/imscp_v1p1")) => Version::V11,
            ("manifest", Some("http://www.imsglobal.org/xsd/imsccv1p3/imscp_v1p1")) => Version::V13,
            _ => return Err("expected Common Cartridge 1.1 or 1.3".into()),
        };
        let path = |names: &str| {
            names
                .split('/')
                .try_fold(root, child)
                .ok_or_else(|| format!("missing {names}"))
        };
        if path("organizations/organization/item")?
            .children()
            .any(|n| n.is_element())
        {
            return Err("module organization requires module conversion".into());
        }
        let mut resources = Vec::new();
        for node in path("resources")?.children().filter(Node::is_element) {
            let mut r = Resource {
                id: attr(node, "identifier")?.into(),
                kind: attr(node, "type")?.into(),
                href: node.attribute("href").unwrap_or_default().into(),
                ..Default::default()
            };
            for item in node.children().filter(Node::is_element) {
                match item.tag_name().name() {
                    "file" => r.files.push(attr(item, "href")?.into()),
                    "variant" if version == Version::V13 => {
                        r.variant = Some((
                            attr(item, "identifier")?.into(),
                            attr(item, "identifierref")?.into(),
                        ))
                    }
                    "dependency" => r.dependencies.push(attr(item, "identifierref")?.into()),
                    tag => return Err(format!("unsupported resource child {tag}")),
                }
            }
            if r.href.is_empty() && r.variant.is_none() {
                return Err("missing resource href".into());
            }
            resources.push(r);
        }
        Ok(Self {
            version,
            id: attr(root, "identifier")?.into(),
            title: path("metadata/lom/general/title/string")?
                .text()
                .unwrap_or_default()
                .into(),
            date: path("metadata/lom/lifeCycle/contribute/date/dateTime")?
                .text()
                .unwrap_or_default()
                .into(),
            organizations: String::new(),
            rights: path("metadata/lom/rights/description/string")?
                .text()
                .unwrap_or_default()
                .into(),
            resources,
        })
    }

    pub fn xml(&self) -> String {
        let mut resources = String::new();
        for r in &self.resources {
            if r.type_first {
                write!(resources, r#"    <resource type="{}" identifier="{}""#, html_escape(&r.kind), html_escape(&r.id)).unwrap();
            } else {
                write!(resources, r#"    <resource identifier="{}" type="{}""#, html_escape(&r.id), html_escape(&r.kind)).unwrap();
            }
            if !r.href.is_empty() {
                write!(resources, r#" href="{}""#, html_escape(&r.href)).unwrap();
            }
            if let Some(u) = &r.intendeduse {
                write!(resources, r#" intendeduse="{}""#, html_escape(u)).unwrap();
            }
            resources.push_str(">\n");
            if let Some(m) = &r.metadata {
                resources.push_str(m);
            }
            if let Some((id, target)) = &r.variant {
                writeln!(
                    resources,
                    r#"      <cpx:variant identifier="{}" identifierref="{}">
        <cpx:metadata/>
      </cpx:variant>"#,
                    html_escape(id),
                    html_escape(target)
                )
                .unwrap();
            }
            for file in &r.files {
                writeln!(resources, r#"      <file href="{}"/>"#, html_escape(file)).unwrap();
            }
            for dep in &r.dependencies {
                writeln!(
                    resources,
                    r#"      <dependency identifierref="{}"/>"#,
                    html_escape(dep)
                )
                .unwrap();
            }
            resources.push_str("    </resource>\n");
        }
        let (version, namespaces) = self.version.metadata();
        format!(
            include_str!("manifest.xml"),
            version = version,
            namespaces = namespaces,
            id = html_escape(&self.id),
            title = html_escape(&self.title),
            date = html_escape(&self.date),
            rights = html_escape(&self.rights),
            organizations = self.organizations,
            resources = resources
        )
    }
}

const LOR: &str = "associatedcontent/imscc_xmlv1p1/learning-application-resource";

impl Resource {
    pub fn course_settings(id: String, settings: &[&str]) -> Self {
        let href = "course_settings/canvas_export.txt".to_owned();
        let mut files: Vec<_> = settings
            .iter()
            .map(|file| format!("course_settings/{file}"))
            .collect();
        files.push(href.clone());
        Self {
            id,
            kind: LOR.into(),
            href,
            files,
            dependencies: vec![],
            variant: None,
            ..Default::default()
        }
    }

    pub fn page(id: String, url: &str, block_editor: bool) -> Self {
        let extension = if block_editor { "json" } else { "html" };
        let href = format!("wiki_content/{url}.{extension}");
        Self {
            id,
            kind: "webcontent".into(),
            files: vec![href.clone()],
            href,
            dependencies: vec![],
            variant: None,
            ..Default::default()
        }
    }

    pub fn assignment(version: Version, id: String, title: &str) -> Vec<Self> {
        let href = format!("{id}/{}.html", canvas_web_core::stringex::to_url(title));
        if version == Version::V13 {
            let xml = format!("{id}/assignment.xml");
            return vec![
                Self {
                    id: id.clone(),
                    kind: "assignment_xmlv1p0".into(),
                    href: xml.clone(),
                    files: vec![xml],
                    dependencies: vec![],
                    variant: None,
                    ..Default::default()
                },
                Self {
                    id: format!("{id}_fallback"),
                    kind: "webcontent".into(),
                    href: String::new(),
                    files: vec![href],
                    dependencies: vec![],
                    variant: Some((format!("{id}_variant"), id)),
                    ..Default::default()
                },
            ];
        }
        let files = vec![href.clone(), format!("{id}/assignment_settings.xml")];
        vec![Self {
            id,
            kind: LOR.into(),
            href,
            files,
            dependencies: vec![],
            variant: None,
            ..Default::default()
        }]
    }
}
