//! `Accessibility::Rule.registry`: each rule's `test` (does the element
//! have the issue) and `form(elem).to_h`, in registry order.

use std::sync::LazyLock;

use regex::Regex;
use serde_json::{Value, json};

use crate::dom::{Dom, Id, Kind};
use crate::{Unsupported, css, ruby_blank, ruby_strip};

pub(crate) struct Rule {
    pub id: &'static str,
    pub test: fn(&Dom, Id) -> Result<bool, Unsupported>,
    pub form: fn(&Dom, Id) -> Result<Value, Unsupported>,
}

pub(crate) const REGISTRY: &[Rule] = &[
    Rule {
        id: "adjacent-links",
        test: adjacent_links,
        form: |_, _| Ok(button("Merge links", "Links merged")),
    },
    Rule {
        id: "headings-sequence",
        test: headings_sequence,
        form: |_, _| Ok(headings_sequence_form()),
    },
    Rule {
        id: "headings-start-at-h2",
        test: |d, e| Ok(d.tag_name(e) == "h1"),
        form: |_, _| Ok(h2_form()),
    },
    Rule {
        id: "img-alt-filename",
        test: img_alt_filename,
        form: |d, e| Ok(img_form(d, e, DECORATIVE_SKIP)),
    },
    Rule {
        id: "img-alt-length",
        test: img_alt_length,
        form: |d, e| Ok(img_form(d, e, DECORATIVE_ONLY)),
    },
    Rule {
        id: "img-alt",
        test: img_alt,
        form: |d, e| Ok(img_form(d, e, DECORATIVE_SKIP)),
    },
    Rule {
        id: "large-text-contrast",
        test: |d, e| contrast_test(d, e, &LARGE),
        form: |d, e| contrast_form(d, e, &LARGE),
    },
    Rule {
        id: "list-structure",
        test: list_structure,
        form: |_, _| Ok(button("Reformat", "List is now formatted correctly.")),
    },
    Rule {
        id: "paragraphs-for-headings",
        test: |d, e| Ok(h_tag(d, e) && d.text(e).chars().count() > 120),
        form: |_, _| Ok(button("Change to paragraph", "Formatted as paragraph")),
    },
    Rule {
        id: "small-text-contrast",
        test: |d, e| contrast_test(d, e, &SMALL),
        form: |d, e| contrast_form(d, e, &SMALL),
    },
    Rule {
        id: "table-caption",
        test: table_caption,
        form: |_, _| Ok(table_caption_form()),
    },
    Rule {
        id: "table-header",
        test: |d, e| Ok(d.tag_name(e) == "table" && first_descendant(d, e, "th").is_none()),
        form: |_, _| Ok(table_header_form()),
    },
    Rule {
        id: "table-header-scope",
        test: table_header_scope,
        form: |_, _| Ok(table_header_scope_form()),
    },
];

// Forms, as `FormField#to_h` orders and compacts them.

fn button(label: &str, undo_text: &str) -> Value {
    json!({"type": "button", "undo_text": undo_text, "label": label, "can_generate_fix": false, "value": "false"})
}

fn radio(label: &str, undo_text: &str, options: &[&str], value: &str, action: &str) -> Value {
    json!({
        "type": "radio_input_group", "undo_text": undo_text, "label": label, "can_generate_fix": false,
        "options": options, "value": value, "action": action,
    })
}

fn headings_sequence_form() -> Value {
    radio(
        "How would you like to proceed?",
        "Heading hierarchy is now correct",
        &["Fix heading level", "Turn into a paragraph"],
        "Fix heading level",
        "Reformat",
    )
}

fn h2_form() -> Value {
    radio(
        "How would you like to proceed?",
        "Reformatted",
        &["Change heading level to Heading 2", "Turn into a paragraph"],
        "Change heading level to Heading 2",
        "Reformat",
    )
}

fn table_header_form() -> Value {
    radio(
        "Which part of the table should contain the headings?",
        "Table headings are now set up",
        &["The top row", "The first column", "Both"],
        "The top row",
        "Set headings",
    )
}

fn table_header_scope_form() -> Value {
    radio(
        "Which part of the table does this heading apply to?",
        "Heading scope is now set up.",
        &[
            "The column it's in",
            "The row it's in",
            "The column group",
            "The row group",
        ],
        "The column it's in",
        "Set heading scope",
    )
}

fn table_caption_form() -> Value {
    json!({
        "type": "textinput", "undo_text": "Caption added", "label": "Table caption", "can_generate_fix": true,
        "value": "", "action": "Add caption", "generate_button_label": "Generate",
    })
}

const DECORATIVE_SKIP: &str = "Screen readers should skip purely decorative images.";
const DECORATIVE_ONLY: &str =
    "This image is for visual decoration only and screen readers can skip it.";

fn img_form(dom: &Dom, e: Id, checkbox_subtext: &str) -> Value {
    json!({
        "type": "checkbox_text_input", "undo_text": "Alt text updated", "label": "Alt text", "can_generate_fix": true,
        "checkbox_label": "This image is decorative", "checkbox_subtext": checkbox_subtext,
        "input_description": "Describe what this image is meant to convey.", "input_max_length": IMG_ALT_MAX_LENGTH,
        "value": dom.attr(e, "alt").unwrap_or(""), "generate_button_label": "Generate alt text",
        "is_canvas_image": canvas_file_id(dom.attr(e, "src")),
    })
}

// Adjacent links

fn adjacent_links(dom: &Dom, e: Id) -> Result<bool, Unsupported> {
    if dom.tag_name(e) != "a" {
        return Ok(false);
    }
    Ok(dom
        .next_element_sibling(e)
        .is_some_and(|n| dom.tag_name(n) == "a" && dom.attr(e, "href") == dom.attr(n, "href")))
}

// Headings

pub(crate) fn h_tag(dom: &Dom, e: Id) -> bool {
    let t = dom.tag_name(e);
    t.len() == 2 && t.starts_with('h') && (b'1'..=b'6').contains(&t.as_bytes()[1])
}

pub(crate) fn headings_sequence(dom: &Dom, e: Id) -> Result<bool, Unsupported> {
    let tag = dom.tag_name(e);
    if !matches!(tag.as_str(), "h2" | "h3" | "h4" | "h5" | "h6") {
        return Ok(false);
    }
    let level = tag.as_bytes()[1] - b'0';
    let Some(prior) = prior_heading(dom, e)? else {
        return Ok(false);
    };
    let prior_level = dom.tag_name(prior).as_bytes()[1] - b'0';
    Ok(prior_level < level - 1)
}

/// `walk_up_tree`: the nearest heading before `e`, searching earlier
/// siblings (and their last nested heading), then up the ancestors.
pub(crate) fn prior_heading(dom: &Dom, e: Id) -> Result<Option<Id>, Unsupported> {
    if let Some(h) = search_prev_siblings(dom, e)? {
        return Ok(Some(h));
    }
    let mut cur = dom.node(e).parent;
    while let Some(a) = cur {
        if a == dom.body {
            return Ok(None);
        }
        if h_tag(dom, a) {
            return Ok(Some(a));
        }
        if let Some(h) = search_prev_siblings(dom, a)? {
            return Ok(Some(h));
        }
        cur = dom.node(a).parent;
    }
    Ok(None)
}

fn search_prev_siblings(dom: &Dom, e: Id) -> Result<Option<Id>, Unsupported> {
    for sib in dom.previous_siblings(e) {
        match dom.node(sib).kind {
            // Ruby calls the DOM adapter on a comment it never extended,
            // raises NoMethodError, and swallows it.
            Kind::Comment => return Err(Unsupported("headings-sequence-comment-sibling")),
            Kind::Text(_) => {}
            Kind::Element(_) => {
                if let Some(h) = dom
                    .descendants(sib)
                    .into_iter()
                    .rev()
                    .find(|&d| h_tag(dom, d))
                {
                    return Ok(Some(h));
                }
                if h_tag(dom, sib) {
                    return Ok(Some(sib));
                }
            }
        }
    }
    Ok(None)
}

// Images

pub(crate) const IMG_ALT_MAX_LENGTH: usize = 200;

pub(crate) static IMAGE_FILENAME: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?im)[^\t\n\x0B\x0C\r ]+(.*?)\.(jpg|jpeg|png|gif|svg|bmp|webp)$").unwrap()
});

fn img_alt(dom: &Dom, e: Id) -> Result<bool, Unsupported> {
    Ok(dom.tag_name(e) == "img"
        && dom.attr(e, "alt").is_none()
        && dom.attr(e, "role") != Some("presentation"))
}

/// The present, non-blank alt that `img-alt-filename` and
/// `img-alt-length` inspect.
fn inspected_alt(dom: &Dom, e: Id) -> Option<&str> {
    if dom.tag_name(e) != "img" {
        return None;
    }
    let alt = dom.attr(e, "alt")?;
    if alt.is_empty() && dom.attr(e, "role") == Some("presentation") || ruby_blank(alt) {
        return None;
    }
    Some(alt)
}

fn img_alt_filename(dom: &Dom, e: Id) -> Result<bool, Unsupported> {
    Ok(inspected_alt(dom, e).is_some_and(|alt| IMAGE_FILENAME.is_match(alt)))
}

fn img_alt_length(dom: &Dom, e: Id) -> Result<bool, Unsupported> {
    Ok(inspected_alt(dom, e).is_some_and(|alt| alt.chars().count() > IMG_ALT_MAX_LENGTH))
}

/// `AiGenerationService::FILE_LINK_REGEX`
/// (`\A(?!//).*?/files/(\d+)(?:[/?]|$)`) matched against `src`.
static FILE_LINK: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"\A.*?/files/[0-9]+(?:[/?]|(?m:$))").unwrap());

fn canvas_file_id(src: Option<&str>) -> bool {
    src.is_some_and(|s| !ruby_blank(s) && !s.starts_with("//") && FILE_LINK.is_match(s))
}

// Contrast

struct Contrast {
    threshold: f64,
    option: &'static str,
    /// Whether `large_text?` (or `small_text?`) holds for this size.
    applies: fn(f64, bool) -> bool,
}

const LARGE: Contrast = Contrast {
    threshold: 3.0,
    option: "large",
    applies: |size, bold| size >= if bold { 14.0 } else { 18.5 },
};
const SMALL: Contrast = Contrast {
    threshold: 4.5,
    option: "normal",
    applies: |size, bold| size < if bold { 14.0 } else { 18.5 },
};

const NOT_TEXT: &[&str] = &[
    "img", "br", "hr", "input", "select", "textarea", "button", "script", "style", "svg", "canvas",
    "iframe",
];

fn contrast_test(dom: &Dom, e: Id, rule: &Contrast) -> Result<bool, Unsupported> {
    if NOT_TEXT.contains(&dom.tag_name(e).as_str()) {
        return Ok(false);
    }
    let text = dom.text(e);
    if ruby_strip(&text).chars().count() < 3 {
        return Ok(false);
    }
    let style = dom.attr(e, "style").unwrap_or("");
    if style.contains("display: none") || style.contains("visibility: hidden") {
        return Ok(false);
    }
    let size = css::font_size(style)?.unwrap_or(16.0);
    let weight = css::font_weight(style)?.unwrap_or_else(|| "normal".into());
    let bold = ["bold", "bolder", "700", "800", "900"].contains(&weight.to_lowercase().as_str());
    if !(rule.applies)(size, bold) {
        return Ok(false);
    }
    let foreground = css::color(style, "color")?.unwrap_or_else(|| "#000000".into());
    let Some(background) = css::background_color(style)? else {
        return Ok(false);
    };
    Ok(css::contrast_ratio(&foreground, &background)? < rule.threshold)
}

fn contrast_form(dom: &Dom, e: Id, rule: &Contrast) -> Result<Value, Unsupported> {
    let style = dom.attr(e, "style").unwrap_or("");
    let background =
        css::background_color(style)?.ok_or(Unsupported("contrast-form-without-background"))?;
    let foreground = if css::contrast_ratio("000000", &background)? >= rule.threshold {
        "#000000"
    } else {
        "#FFFFFF"
    };
    Ok(json!({
        "type": "colorpicker", "undo_text": "Color changed", "label": "Change text color", "can_generate_fix": false,
        "options": [rule.option], "input_label": "New text color", "title_label": "Contrast Ratio",
        "background_color": background, "value": foreground,
        "contrast_ratio": oj_float(css::contrast_ratio(foreground, &background)?), "action": "Change text color",
    }))
}

/// A float as Canvas's `Oj.optimize_rails` writes it: `%.1f` when
/// integral, else `%0.16g`, except that a 17-character result ending in
/// `0001` or `9999` falls back to `Float#to_s`. Returned as the f64 whose
/// shortest form is that text. Contrast ratios lie in [1, 21].
fn oj_float(d: f64) -> Value {
    assert!((1.0..1e15).contains(&d), "contrast ratio out of range: {d}");
    if d.fract() == 0.0 {
        return json!(d);
    }
    let sci = format!("{d:.15e}");
    let exp: usize = sci
        .split_once('e')
        .expect("exponent")
        .1
        .parse()
        .expect("non-negative exponent");
    let fixed = format!("{d:.*}", 15 - exp);
    let g = fixed.trim_end_matches('0').trim_end_matches('.');
    if g.len() >= 17 && (g.ends_with("0001") || g.ends_with("9999")) {
        return json!(d);
    }
    json!(g.parse::<f64>().expect("formatted float"))
}

// Lists

/// Ruby's `\s` is ASCII and its `^` is a line start.
const S: &str = r"[\t\n\x0B\x0C\r ]";
pub(crate) static LIST_LIKE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(&format!(
        r"(?m)^{S}*(?:[*|\-]){S}+|^{S}*(?:([A-Z]{{1,4}}|[a-z]{{1,4}}|[0-9]{{1,4}})[.|)]){S}+"
    ))
    .unwrap()
});
static ROMAN: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)\A(i{1,3}|iv|v|vi{1,3}|ix|x{1,3}|xi{1,3}|xiv|xv|xvi{1,3}|xix|xx)\z").unwrap()
});

pub(crate) fn is_list(dom: &Dom, e: Id) -> bool {
    dom.tag_name(e) == "p" && LIST_LIKE.is_match(&dom.text(e))
}

/// `determine_list_type(elem).first(2)`: ordered, and its marker type.
pub(crate) fn list_type(dom: &Dom, e: Id) -> (bool, Option<&'static str>) {
    let text = dom.text(e);
    let Some(start) = LIST_LIKE.captures(&text).and_then(|c| c.get(1)) else {
        return (false, None);
    };
    let v = start.as_str();
    let marker = if v.bytes().all(|b| b.is_ascii_digit()) {
        "1"
    } else if v.bytes().all(|b| b.is_ascii_lowercase()) {
        if ROMAN.is_match(v) { "i" } else { "a" }
    } else if v.bytes().all(|b| b.is_ascii_uppercase()) {
        if ROMAN.is_match(v) { "I" } else { "A" }
    } else {
        "1"
    };
    (true, Some(marker))
}

fn list_structure(dom: &Dom, e: Id) -> Result<bool, Unsupported> {
    if !is_list(dom, e) {
        return Ok(false);
    }
    let continues = dom
        .previous_element_sibling(e)
        .is_some_and(|p| is_list(dom, p) && list_type(dom, p) == list_type(dom, e));
    Ok(!continues)
}

// Tables

fn first_descendant(dom: &Dom, e: Id, name: &str) -> Option<Id> {
    dom.descendants(e).into_iter().find(|&d| {
        dom.element(d)
            .is_some_and(|el| el.prefix.is_none() && el.name == name)
    })
}

fn table_caption(dom: &Dom, e: Id) -> Result<bool, Unsupported> {
    if dom.tag_name(e) != "table" {
        return Ok(false);
    }
    Ok(first_descendant(dom, e, "caption")
        .is_none_or(|c| dom.text(c).chars().all(char::is_whitespace)))
}

fn table_header_scope(dom: &Dom, e: Id) -> Result<bool, Unsupported> {
    if dom.tag_name(e) != "th" {
        return Ok(false);
    }
    Ok(!dom
        .attr(e, "scope")
        .is_some_and(|s| ["row", "col", "rowgroup", "colgroup"].contains(&s)))
}

#[cfg(test)]
mod tests {
    use super::oj_float;

    #[test]
    fn floats_print_like_oj() {
        assert_eq!(
            oj_float(18.099852162484677).to_string(),
            "18.09985216248468"
        );
        assert_eq!(oj_float(21.0).to_string(), "21.0");
        assert_eq!(oj_float(4.5).to_string(), "4.5");
    }
}
