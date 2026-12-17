//! CC::Manifest for Canvas cartridges without module organization.
use canvas_web_core::{file_store::md5_hex, redirect::html_escape};
use roxmltree::{Document, Node};
use std::fmt::Write;

pub fn key(asset_string: &str, prefix: &str, global: bool) -> String {
    let scope = if global { 'g' } else { 'i' };
    format!(
        "{scope}{}",
        md5_hex(format!("{prefix}{asset_string}").as_bytes())
    )
}

#[derive(Debug, PartialEq)]
pub struct Resource {
    pub id: String,
    pub kind: String,
    pub href: String,
    pub files: Vec<String>,
    pub dependencies: Vec<String>,
}

#[derive(Debug, PartialEq)]
pub struct Manifest {
    pub id: String,
    pub title: String,
    pub date: String,
    pub rights: String,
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
        if !root.has_tag_name((
            "http://www.imsglobal.org/xsd/imsccv1p1/imscp_v1p1",
            "manifest",
        )) {
            return Err("expected Common Cartridge 1.1".into());
        }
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
                href: attr(node, "href")?.into(),
                files: vec![],
                dependencies: vec![],
            };
            for item in node.children().filter(Node::is_element) {
                match item.tag_name().name() {
                    "file" => r.files.push(attr(item, "href")?.into()),
                    "dependency" => r.dependencies.push(attr(item, "identifierref")?.into()),
                    tag => return Err(format!("unsupported resource child {tag}")),
                }
            }
            resources.push(r);
        }
        Ok(Self {
            id: attr(root, "identifier")?.into(),
            title: path("metadata/lom/general/title/string")?
                .text()
                .unwrap_or_default()
                .into(),
            date: path("metadata/lom/lifeCycle/contribute/date/dateTime")?
                .text()
                .unwrap_or_default()
                .into(),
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
            writeln!(
                resources,
                r#"    <resource identifier="{}" type="{}" href="{}">"#,
                html_escape(&r.id),
                html_escape(&r.kind),
                html_escape(&r.href)
            )
            .unwrap();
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
        format!(
            include_str!("manifest.xml"),
            id = html_escape(&self.id),
            title = html_escape(&self.title),
            date = html_escape(&self.date),
            rights = html_escape(&self.rights),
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
        }
    }

    pub fn assignment(id: String, title: &str) -> Self {
        let href = format!("{id}/{}.html", canvas_web_core::stringex::to_url(title));
        let files = vec![href.clone(), format!("{id}/assignment_settings.xml")];
        Self {
            id,
            kind: LOR.into(),
            href,
            files,
            dependencies: vec![],
        }
    }
}
