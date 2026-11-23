//! The selenium fixtures the course scan job must get right, with the
//! issues Ruby's HtmlChecker reports for them (see scripts/a11y/check_diff.sh).

use canvas_a11y::check_content;
use serde_json::json;

const FIXTURES: &str = "../../../spec/selenium/accessibility_checker/html/single_issues";

fn fixture(name: &str) -> String {
    let path = format!("{}/{FIXTURES}/{name}", env!("CARGO_MANIFEST_DIR"));
    std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{path}: {e}"))
}

#[test]
fn missing_alt_text() {
    let issues = check_content(&fixture("missing_alt_text.html")).expect("supported");
    assert_eq!(issues.len(), 1);
    let issue = &issues[0];
    assert_eq!(
        (issue.rule_id, issue.element.as_str(), issue.path.as_str()),
        ("img-alt", "img", "./article/section/figure/img")
    );
    assert_eq!(
        issue.form.to_string(),
        json!({
            "type": "checkbox_text_input", "undo_text": "Alt text updated", "label": "Alt text", "can_generate_fix": true,
            "checkbox_label": "This image is decorative",
            "checkbox_subtext": "Screen readers should skip purely decorative images.",
            "input_description": "Describe what this image is meant to convey.", "input_max_length": 200,
            "value": "", "generate_button_label": "Generate alt text", "is_canvas_image": false,
        })
        .to_string()
    );
}

#[test]
fn table_no_headers() {
    let issues = check_content(&fixture("table_no_headers.html")).expect("supported");
    assert_eq!(issues.len(), 1);
    let issue = &issues[0];
    assert_eq!(
        (issue.rule_id, issue.element.as_str(), issue.path.as_str()),
        ("table-header", "table", "./article/section/table")
    );
    assert_eq!(
        issue.form.to_string(),
        json!({
            "type": "radio_input_group", "undo_text": "Table headings are now set up",
            "label": "Which part of the table should contain the headings?", "can_generate_fix": false,
            "options": ["The top row", "The first column", "Both"], "value": "The top row", "action": "Set headings",
        })
        .to_string()
    );
}
