//! Common Cartridge, QTI, and course content export/conversion/import pipeline.
pub mod academic_benchmark;
pub mod blueprint;
mod bx;
mod cc_assignment;
mod cc_course;
mod cc_qti;
mod cc_topic;
pub mod convert;
pub mod epub;
pub mod export;
mod import;
pub mod importer;
pub use import::{Asset, import_assets};
pub mod links;
mod manifest;
pub mod moodle;
#[cfg(test)]
mod moodle_ab_tests;
pub mod qti;
pub mod store;
pub use manifest::{Manifest, Resource, Version, key, key_on_shard};
use manifest::{attr, child};
use roxmltree::{Document, Node};
use serde_json::{Value as V, json};
use std::collections::BTreeMap;

fn parse(xml: &str) -> Result<Document<'_>, String> {
    Document::parse(xml).map_err(|e| e.to_string())
}
fn text<'a>(node: Node<'a, '_>, name: &str) -> Option<&'a str> {
    child(node, name).map(|n| n.text().unwrap_or_default().trim())
}
fn fields(node: Node<'_, '_>, strings: &str, flags: &str) -> V {
    let mut out = json!({});
    for name in strings.split_whitespace() {
        if let Some(s) = text(node, name) {
            out[name] = json!(s)
        }
    }
    for name in flags.split_whitespace() {
        if let Some(s) = text(node, name) {
            out[name] = json!(s == "true")
        }
    }
    out
}
fn policy(node: Node<'_, '_>, name: &str, out: &mut V) {
    if let Some(p) = child(node, name) {
        out[name] = json!({"post_manually":text(p,"post_manually")==Some("true")});
    }
}
fn course(node: Node<'_, '_>) -> Result<V, String> {
    let mut out=fields(node,
        "title course_code default_wiki_editing_roles turnitin_comments default_view license locale
        group_weighting_scheme storage_quota grading_standard_identifier_ref overridden_course_visibility
        root_account_uuid image_url image_identifier_ref banner_image_url banner_image_identifier_ref
        course_color alt_name time_zone default_due_time",
        "is_public is_public_to_auth_users public_syllabus public_syllabus_to_auth syllabus_course_summary
        indexed allow_student_wiki_edits allow_student_assignment_edits show_public_context_messages
        allow_student_forum_attachments allow_student_organized_groups lock_all_announcements open_enrollment
        allow_wiki_comments self_enrollment hide_final_grade filter_speed_grader_by_student_group
        grading_standard_enabled hide_distribution_graphs allow_student_discussion_topics
        allow_student_discussion_editing allow_student_discussion_reporting allow_student_anonymous_discussion_topics
        show_announcements_on_home_page usage_rights_required restrict_student_future_view restrict_student_past_view
        restrict_quantitative_data show_total_grade_as_points organize_epub_by_content_type enable_offline_web_export
        restrict_enrollments_to_course_dates homeroom_course allow_final_grade_override enable_course_paces
        conditional_release hide_sections_on_course_users_page");
    out["migration_id"] = json!(attr(node, "identifier")?);
    for k in ["start_at", "conclude_at"] {
        out[k] = json!(text(node, k).filter(|s| !s.is_empty()))
    }
    policy(node, "default_post_policy", &mut out);
    Ok(out)
}
fn group(node: Node<'_, '_>) -> Result<V, String> {
    let mut rules = vec![];
    if let Some(container) = child(node, "rules") {
        for rule in container.children().filter(Node::is_element) {
            rules.push(json!({"drop_type":text(rule,"drop_type"),"drop_count":text(rule,"drop_count").and_then(|s|s.parse::<i64>().ok()),"assignment_migration_id":text(rule,"identifierref")}));
        }
    }
    Ok(
        json!({"migration_id":attr(node,"identifier")?,"title":text(node,"title"),
        "position":text(node,"position").and_then(|s|s.parse::<i64>().ok()),
        "group_weight":text(node,"group_weight").and_then(|s|s.parse::<f64>().ok()),"rules":rules}),
    )
}

fn body<'a>(html: &'a str, node: Node<'_, '_>) -> Result<&'a str, String> {
    let body = child(node, "body").ok_or("missing body")?;
    let Some(first) = body.first_child() else {
        return Ok("");
    };
    Ok(html[first.range().start..body.last_child().unwrap().range().end].trim())
}

fn wiki(path: &str, html: &str) -> Result<V, String> {
    let doc = parse(html)?;
    let root = doc.root_element();
    let head = child(root, "head").ok_or("missing head")?;
    let meta = |name: &str| {
        head.children()
            .find(|n| n.attribute("name") == Some(name))
            .and_then(|n| n.attribute("content"))
    };
    if meta("assignment_identifier").is_some() {
        return Err("graded wiki page".into());
    }
    let mut state = meta("workflow_state");
    if meta("hide_from_students") == Some("true") && matches!(state, None | Some("active")) {
        state = Some("unpublished")
    }
    Ok(
        json!({"title":text(head,"title"),"migration_id":meta("identifier"),"editing_roles":meta("editing_roles"),
        "notify_of_update":meta("notify_of_update")==Some("true"),"workflow_state":state,"front_page":meta("front_page")==Some("true"),
        "text":body(html,root)?,"url_name":path.rsplit('/').next().unwrap().trim_end_matches(".html"),
        "assignment":null,"todo_date":meta("todo_date"),"publish_at":meta("publish_at"),"unlock_at":meta("unlock_at"),"lock_at":meta("lock_at")}),
    )
}

fn assignment(node: Node<'_, '_>, description: &str) -> Result<V, String> {
    if child(node, "assignment_overrides").is_some_and(|n| n.children().any(|n| n.is_element())) {
        return Err("assignment overrides".into());
    }
    let mut out=fields(node,
        "workflow_state title allowed_extensions grading_type submission_types external_tool_url
        external_tool_data_json external_tool_link_settings_json turnitin_settings time_zone_edited",
        "turnitin_enabled vericite_enabled peer_reviews automatic_peer_reviews anonymous_peer_reviews
        freeze_on_copy grade_group_students_individually external_tool_new_tab rubric_hide_points
        rubric_hide_outcome_results rubric_use_for_grading rubric_hide_score_total has_group_category
        omit_from_final_grade hide_in_gradebook intra_group_peer_reviews only_visible_to_overrides post_to_sis
        moderated_grading grader_comments_visible_to_graders anonymous_grading graders_anonymous_to_graders
        grader_names_visible_to_final_grader anonymous_instructor_annotations");
    out["migration_id"] = json!(attr(node, "identifier")?);
    out["description"] = json!(description);
    for (name, tag) in [
        (
            "assignment_group_migration_id",
            "assignment_group_identifierref",
        ),
        (
            "grading_standard_migration_id",
            "grading_standard_identifierref",
        ),
        ("group_category", "group_category"),
        (
            "grading_standard_id",
            "grading_standard_external_identifier",
        ),
        ("rubric_migration_id", "rubric_identifierref"),
        ("rubric_id", "rubric_external_identifier"),
        ("quiz_migration_id", "quiz_identifierref"),
    ] {
        out[name] = json!(text(node, tag));
    }
    for name in ["due_at", "lock_at", "unlock_at", "peer_reviews_due_at"] {
        out[name] = json!(text(node, name).filter(|s| !s.is_empty()));
    }
    for name in [
        "position",
        "allowed_attempts",
        "peer_review_count",
        "grader_count",
    ] {
        out[name] = json!(text(node, name).and_then(|s| s.parse::<i64>().ok()));
    }
    if let Some(v) = text(node, "points_possible") {
        out["points_possible"] = json!(v.parse::<f64>().map_err(|e| e.to_string())?);
    }
    policy(node, "post_policy", &mut out);
    Ok(out)
}

/// Input paths are archive member names, never host filesystem paths.
pub fn convert(files: &BTreeMap<String, String>, folder: &str) -> Result<(V, V), String> {
    let get = |name: &str| {
        files
            .get(name)
            .map(String::as_str)
            .ok_or_else(|| format!("missing {name}"))
    };
    let manifest = Manifest::parse(get("imsmanifest.xml")?)?;
    let settings = |name: &str| get(&format!("course_settings/{name}.xml"));
    let course = course(parse(settings("course_settings")?)?.root_element())?;
    let context = fields(
        parse(settings("context")?)?.root_element(),
        "course_id course_name root_account_id root_account_uuid root_account_name canvas_domain",
        "",
    );
    let groups = parse(settings("assignment_groups")?)?
        .root_element()
        .children()
        .filter(Node::is_element)
        .map(group)
        .collect::<Result<Vec<_>, _>>()?;
    let mut pages = vec![];
    let mut assignments = vec![];
    for r in &manifest.resources {
        if let Some((_, target)) = &r.variant {
            if !manifest
                .resources
                .iter()
                .any(|a| a.id == *target && a.kind == "assignment_xmlv1p0")
            {
                return Err(format!("unresolved assignment variant {target}"));
            }
            continue;
        }
        if r.kind == "assignment_xmlv1p0" {
            let doc = parse(get(&r.href)?)?;
            let root = doc.root_element();
            let extension = child(root, "extensions")
                .and_then(|n| child(n, "assignment"))
                .ok_or("missing Canvas assignment extension")?;
            // CC::Importer::Standard::AssignmentConverter emits the list
            // even for an empty Nokogiri NodeSet.
            let mut description = format!("{}\n<ul>", text(root, "text").unwrap_or_default());
            for attachment in root
                .descendants()
                .filter(|n| n.tag_name().name() == "attachment")
            {
                let url = canvas_web_core::redirect::html_escape(attr(attachment, "href")?);
                description.push_str(&format!(
                    "\n<li><a href=\"{url}\">{}</a>",
                    url.rsplit('/').next().unwrap()
                ));
            }
            description.push_str("\n</ul>");
            let mut item = assignment(extension, &description)?;
            item["migration_id"] = json!(r.id);
            item["instructor_description"] = json!(text(root, "instructor_text"));
            item["gradable"] = json!(text(root, "gradable").map(|v| v == "true"));
            assignments.push(item);
            continue;
        }
        if !r.dependencies.is_empty() {
            return Err(format!("dependencies on {}", r.id));
        }
        if r.href == "course_settings/canvas_export.txt" {
            continue;
        }
        if r.href.starts_with("wiki_content/") && r.href.ends_with(".html") {
            pages.push(wiki(&r.href, get(&r.href)?)?);
        } else if let Some(path) = r
            .files
            .iter()
            .find(|s| s.ends_with("/assignment_settings.xml"))
        {
            let html = get(&r.href)?;
            assignments.push(assignment(
                parse(get(path)?)?.root_element(),
                body(html, parse(html)?.root_element())?,
            )?);
        } else {
            return Err(format!("unsupported resource {}", r.href));
        }
    }
    pages.sort_by(|a, b| a["url_name"].as_str().cmp(&b["url_name"].as_str()));
    let mut full = json!({"file_map":{},"wikis":pages,"name":null,"export_folder_path":folder,"course":course,
        "assignment_groups":groups,"external_tools":[],"external_feeds":[],"grading_standards":[],"nav_menu_links":[],
        "learning_outcomes":[],"modules":[],"course_paces":[],"rubrics":[],"calendar_events":[],"late_policy":{},
        "blueprint_settings":{},"context_info":context,"assignments":assignments,"discussion_topics":[],"announcements":[],
        "lti_context_controls":[],"tool_profiles":[],"all_files_zip":format!("{folder}/all_files.zip"),"media_tracks":{},
        "lti_resource_links":[],"assessment_questions":{"assessment_questions":[],"preprocessed":true},
        "assessment_question_banks":[],"full_export_file_path":format!("{folder}/course_export.json"),
        "overview_file_path":format!("{folder}/overview.json")});
    if let Ok(xml) = settings("files_meta") {
        let doc = parse(xml)?;
        for flag in ["hidden", "locked"] {
            let mut paths = vec![];
            if let Some(folders) = child(doc.root_element(), "folders") {
                for f in folders.children().filter(Node::is_element) {
                    if text(f, flag) == Some("true") {
                        paths.push(attr(f, "path")?)
                    }
                }
            }
            full[format!("{flag}_folders")] = json!(paths);
        }
    }
    let mut overview = json!({"start_timestamp":null,"end_timestamp":null,"course":course,"role":null,
        "base_url":null,"name":null,"title":null,"run_times":null,"full_export_file_path":full["full_export_file_path"],
        "overview_file_path":full["overview_file_path"],"error_file_path":null,"file_map":{},"error_count":0,
        "assessment_question_banks":[],"calendar_events":[],"announcements":[],"rubrics":[],"modules":[],
        "discussion_topics":[],"external_tools":[],"tool_profiles":[],"learning_outcomes":[],"learning_outcome_groups":[],"scrape_errors":[]});
    for (name, items) in [
        ("wikis", pages),
        ("assignment_groups", groups),
        ("assignments", assignments),
    ] {
        overview[name] = V::Array(
            items
                .iter()
                .map(|item| {
                    let mut entry =
                        json!({"migration_id":item["migration_id"],"title":item["title"]});
                    if name == "assignments" {
                        entry["due_date"] = item["due_date"].clone();
                        entry["assignment_group_migration_id"] =
                            item["assignment_group_migration_id"].clone();
                    }
                    entry
                })
                .collect(),
        );
    }
    Ok((full, overview))
}

#[cfg(test)]
mod qti_tests;
#[cfg(test)]
mod tests;
