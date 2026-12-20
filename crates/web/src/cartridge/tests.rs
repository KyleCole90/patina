use super::*;
use base64::{Engine, engine::general_purpose::STANDARD};
use std::io::{Cursor, Read};

pub(super) fn members(bytes: Vec<u8>) -> BTreeMap<String, String> {
    let mut zip = zip::ZipArchive::new(Cursor::new(bytes)).unwrap();
    let mut files = BTreeMap::new();
    for i in 0..zip.len() {
        let mut file = zip.by_index(i).unwrap();
        let name = file.name().unwrap().into_owned();
        if name.ends_with('/') || name == "all_files.zip" {
            continue;
        }
        let mut text = String::new();
        file.read_to_string(&mut text).unwrap();
        assert!(files.insert(name, text).is_none());
    }
    files
}

#[tokio::test]
#[ignore = "requires CANVAS_CARTRIDGE_ORACLE from rust/scripts/jobs-courses/cartridge.rb"]
async fn conversion_and_copy_match_rails() {
    let log = std::fs::read_to_string(std::env::var("CANVAS_CARTRIDGE_ORACLE").unwrap()).unwrap();
    let mut record = V::Null;
    let mut source = BTreeMap::new();
    let mut expected_overview = None;
    let mut paths = vec![];
    let mut assets = None;
    let mut imported = 0;
    for line in log.lines() {
        if let Some(row) = line.strip_prefix("RESULT ") {
            record = serde_json::from_str(row).unwrap();
        }
        if let Some(row) = line.strip_prefix("ASSETS ") {
            assets = Some(serde_json::from_str::<V>(row).unwrap());
        }
        let Some(data) = line.strip_prefix("BYTES ") else {
            continue;
        };
        let bytes = STANDARD.decode(data).unwrap();
        if !bytes.starts_with(b"PK") {
            assert_eq!(
                serde_json::from_slice::<V>(&bytes).unwrap(),
                expected_overview.take().unwrap()
            );
            continue;
        }
        let files = members(bytes);
        if let Some(xml) = files.get("imsmanifest.xml") {
            let m = Manifest::parse(xml).unwrap();
            assert_eq!(m.xml(), *xml);
            let context = parse(&files["course_settings/context.xml"]).unwrap();
            let asset = format!(
                "course_{}",
                text(context.root_element(), "course_id").unwrap()
            );
            assert_eq!(m.id, key(&asset, "common_cartridge_", true));
            let page = wiki(
                "wiki_content/reading.html",
                &files["wiki_content/reading.html"],
            )
            .unwrap();
            let assignment_path = files
                .keys()
                .find(|name| {
                    name.ends_with("/assignment_settings.xml") || name.ends_with("/assignment.xml")
                })
                .unwrap();
            let doc = parse(&files[assignment_path]).unwrap();
            let assignment = doc.root_element();
            let mut resources = vec![
                Resource::course_settings(
                    key(&asset, "", true),
                    &[
                        "course_settings.xml",
                        "assignment_groups.xml",
                        "files_meta.xml",
                        "context.xml",
                    ],
                ),
                Resource::page(
                    page["migration_id"].as_str().unwrap().into(),
                    page["url_name"].as_str().unwrap(),
                    false,
                ),
            ];
            resources.extend(Resource::assignment(
                m.version,
                attr(assignment, "identifier").unwrap().into(),
                text(assignment, "title").unwrap(),
            ));
            assert_eq!(m.resources, resources);
            source = files;
            continue;
        }
        let folder = format!("/tmp/cm_{}_user_id_{}_cc", record["id"], record["user_id"]);
        let (full, overview) = convert(&source, &folder).unwrap();
        assert_eq!(
            full,
            serde_json::from_str::<V>(&files["course_export.json"]).unwrap()
        );
        assert_eq!(
            overview,
            serde_json::from_str::<V>(&files["overview.json"]).unwrap()
        );
        if let Some(rows) = assets.take() {
            let expected = &record["migration_settings"];
            let mut settings = json!({"migration_ids_to_import":{"copy":{"everything":true}}});
            import_assets(&full, &mut settings, async |asset| {
                let (class, item) = match asset {
                    Asset::WikiPage(item) => ("WikiPage", item),
                    Asset::AssignmentGroup(item) => ("AssignmentGroup", item),
                    Asset::Assignment { data, group_id } => {
                        assert_eq!(group_id, rows["Assignment"][0][2].as_i64());
                        ("Assignment", data)
                    }
                };
                let row = rows[class]
                    .as_array()
                    .unwrap()
                    .iter()
                    .find(|r| r[0] == item["migration_id"])
                    .unwrap();
                Ok::<_, ()>(row[1].as_i64().unwrap())
            })
            .await
            .unwrap();
            assert_eq!(
                settings["migration_ids_to_import"],
                expected["migration_ids_to_import"]
            );
            assert_eq!(settings["imported_assets"], expected["imported_assets"]);
            imported += 1;
        }
        expected_overview = Some(overview);
        paths.push(record["migration_type"].clone());
    }
    assert_eq!(imported, 2);
    assert!(expected_overview.is_none());
    assert_eq!(
        paths,
        vec![
            "common_cartridge_importer",
            "common_cartridge_importer",
            "course_copy_importer"
        ]
    );
}

#[test]
fn manifest_preserves_escaped_references_and_rejects_modules() {
    let m = Manifest {
        version: Version::V11,
        id: "course".into(),
        title: "A < B & C".into(),
        rights: "CC".into(),
        date: "2026-01-01".into(),
        organizations: String::new(),
        resources: vec![Resource {
            id: "page".into(),
            kind: "webcontent".into(),
            href: "a&b.html".into(),
            files: vec!["a&b.html".into()],
            dependencies: vec!["other".into()],
            ..Default::default()
        }],
    };
    let xml = m.xml();
    assert_eq!(Manifest::parse(&xml).unwrap(), m);
    assert!(
        Manifest::parse(&xml.replace("</item>", "<item identifier=\"module\"/></item>")).is_err()
    );
}

#[tokio::test]
async fn selecting_an_assignment_brings_only_its_group() {
    let full = json!({"assignments":[{"migration_id":"123_a","assignment_group_migration_id":"g"},{"migration_id":"b","assignment_group_migration_id":"h"}],
    "assignment_groups":[{"migration_id":"h"},{"migration_id":"g"}],"wikis":[{"migration_id":"w"}]});
    let mut settings =
        json!({"id_prepender":123,"migration_ids_to_import":{"copy":{"assignments":{"a":"1"}}}});
    import_assets(&full, &mut settings, async |asset| match asset {
        Asset::AssignmentGroup(item) if item["migration_id"] == "g" => Ok(7),
        Asset::Assignment {
            data,
            group_id: Some(7),
        } if data["migration_id"] == "123_a" => Ok(8),
        other => Err(format!("unexpected callback {other:?}")),
    })
    .await
    .unwrap();
    assert_eq!(
        settings["imported_assets"],
        json!({"AssignmentGroup":"7","Assignment":"8"})
    );
}

#[test]
fn qti_packages_unlisted_files_from_the_package_root() {
    let manifest = r#"<manifest xmlns:qti="http://www.imsglobal.org/xsd/imsqti_v2p1"><resources/></manifest>"#;
    let mut archive = convert::ArchiveContents::from_bytes(manifest.as_bytes(), "imsmanifest.xml").unwrap();
    archive.files.insert("notes.txt".into(), b"outside".to_vec());
    for web in [false, true] {
        if web {
            archive.files.insert("web_resources/readme.txt".into(), b"inside".to_vec());
        }
        let output = convert::convert_archive(&archive, &convert::PackageType::Qti, &Default::default()).unwrap();
        let files = members(output.all_files_zip.unwrap());
        if web {
            assert_eq!(files, BTreeMap::from([("readme.txt".into(), "inside".into())]));
        } else {
            assert_eq!(files["notes.txt"], "outside");
            assert_eq!(files["imsmanifest.xml"], manifest);
        }
    }
}
