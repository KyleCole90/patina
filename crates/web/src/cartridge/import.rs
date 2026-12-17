//! Selection and dependency ordering shared by the Canvas conversion and
//! direct copy paths. Callers supply the persistence callback for each asset.
use canvas_web_core::routes::migrations::value_to_boolean;
use indexmap::IndexMap;
use serde_json::{Value, json};

fn enabled(value: &Value) -> bool {
    value
        .as_bool()
        .unwrap_or_else(|| value.as_i64() == Some(1) || value_to_boolean(value.as_str()))
}

fn selected(copy: &Value, kind: &str, id: &str, prepender: Option<i64>) -> bool {
    if copy.is_null()
        || copy.as_object().is_some_and(|o| o.is_empty())
        || enabled(&copy["everything"])
        || enabled(&copy[format!("all_{kind}")])
    {
        return true;
    }
    enabled(&copy[kind][id])
        || prepender.is_some_and(|n| {
            id.strip_prefix(&format!("{n}_"))
                .is_some_and(|original| enabled(&copy[kind][original]))
        })
}

#[derive(Debug)]
pub enum Asset<'a> {
    AssignmentGroup(&'a Value),
    WikiPage(&'a Value),
    Assignment {
        data: &'a Value,
        group_id: Option<i64>,
    },
}

/// Run group imports before pages and assignments. Resolve each foreign key
/// using the destination ID returned by the corresponding group callback.
pub async fn import_assets<E>(
    data: &Value,
    settings: &mut Value,
    mut save: impl AsyncFnMut(Asset<'_>) -> Result<i64, E>,
) -> Result<(), E> {
    let prepender = settings["id_prepender"].as_i64();
    let copy = &mut settings["migration_ids_to_import"]["copy"];
    let items = |name: &str| {
        data[name]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|item| Some((item["migration_id"].as_str()?, item)))
    };
    let assignments: Vec<_> = items("assignments")
        .filter(|(id, _)| selected(copy, "assignments", id, prepender))
        .collect();
    if copy.as_object().is_some_and(|o| !o.is_empty()) {
        if copy["assignment_groups"].is_null() {
            copy["assignment_groups"] = json!({});
        }
        for (_, a) in &assignments {
            if let Some(id) = a["assignment_group_migration_id"].as_str() {
                copy["assignment_groups"][id] = json!(true);
            }
        }
    }
    let mut groups = IndexMap::new();
    let mut pages = IndexMap::new();
    let mut saved = IndexMap::new();
    for (id, item) in items("assignment_groups") {
        if selected(copy, "assignment_groups", id, prepender) {
            groups.insert(id, save(Asset::AssignmentGroup(item)).await?);
        }
    }
    for (id, item) in items("wikis") {
        if selected(copy, "wiki_pages", id, prepender) || selected(copy, "wikis", id, prepender) {
            pages.insert(id, save(Asset::WikiPage(item)).await?);
        }
    }
    for (id, item) in assignments {
        let group_id = item["assignment_group_migration_id"]
            .as_str()
            .and_then(|key| groups.get(key))
            .copied();
        saved.insert(
            id,
            save(Asset::Assignment {
                data: item,
                group_id,
            })
            .await?,
        );
    }
    let mut assets = json!({});
    for (class, entries) in [
        ("AssignmentGroup", groups),
        ("WikiPage", pages),
        ("Assignment", saved),
    ] {
        if !entries.is_empty() {
            assets[class] = Value::String(
                entries
                    .values()
                    .map(i64::to_string)
                    .collect::<Vec<_>>()
                    .join(","),
            );
        }
    }
    settings["imported_assets"] = assets;
    Ok(())
}
