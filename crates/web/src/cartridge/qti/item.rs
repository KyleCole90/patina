//! Full QTI 2.x AssessmentItemConverter covering all interaction types,
//! scoring rules (responseProcessing / responseCondition / correctResponse),
//! modalFeedback, instructureMetadata, and flavors.
use super::html::{
    clear_html, collapse_ws, collect_text, detect_html, inner_xml, sanitize_html_str,
    unescape_html_entities,
};
use super::{ItemOpts, answer_id, parse_xml};
use roxmltree::Node;
use serde_json::{Map, Value, json};
use std::collections::{BTreeMap, HashMap, HashSet};

const DEFAULT_CORRECT_WEIGHT: i64 = 100;
const DEFAULT_INCORRECT_WEIGHT: i64 = 0;
const DEFAULT_ANSWER_TEXT: &str = "No answer text provided.";
const UNSUPPORTED_TYPES: &[&str] = &["File Upload", "Hot Spot", "Quiz Bowl", "WCT_JumbledSentence"];
const ALL_QUESTION_TYPES: &[&str] = &[
    "calculated_question",
    "essay_question",
    "file_upload_question",
    "fill_in_multiple_blanks_question",
    "matching_question",
    "multiple_answers_question",
    "multiple_choice_question",
    "multiple_dropdowns_question",
    "numerical_question",
    "short_answer_question",
    "text_only_question",
    "true_false_question",
];

fn is_allowed_inline_html_tag(name: &str) -> bool {
    matches!(
        name.to_ascii_lowercase().as_str(),
        "div"
            | "p"
            | "span"
            | "br"
            | "a"
            | "img"
            | "b"
            | "i"
            | "u"
            | "strong"
            | "em"
            | "ul"
            | "ol"
            | "li"
            | "table"
            | "tr"
            | "td"
            | "th"
            | "thead"
            | "tbody"
            | "h1"
            | "h2"
            | "h3"
            | "h4"
            | "h5"
            | "h6"
            | "pre"
            | "code"
            | "blockquote"
            | "sub"
            | "sup"
            | "hr"
    )
}

fn ruby_to_i(s: &str) -> i64 {
    let s = s.trim_start();
    let mut end = 0;
    for (i, c) in s.char_indices() {
        if (i == 0 && (c == '-' || c == '+')) || c.is_ascii_digit() {
            end = i + c.len_utf8();
        } else {
            break;
        }
    }
    s[..end].parse::<i64>().unwrap_or(0)
}

fn ruby_to_f(s: &str) -> f64 {
    let s = s.trim_start();
    let mut end = 0;
    let mut dot = false;
    for (i, c) in s.char_indices() {
        if (i == 0 && (c == '-' || c == '+')) || c.is_ascii_digit() {
            end = i + c.len_utf8();
        } else if c == '.' && !dot {
            dot = true;
            end = i + 1;
        } else {
            break;
        }
    }
    s[..end].parse::<f64>().unwrap_or(0.0)
}

fn inst_field<'a>(node: Node<'a, '_>, name: &str) -> Option<&'a str> {
    node.descendants()
        .find(|n| n.tag_name().name() == "instructureField" && n.attribute("name") == Some(name))
        .and_then(|n| n.attribute("value"))
}

fn has_descendant(node: Node<'_, '_>, tag: &str) -> bool {
    node.descendants().any(|n| n.is_element() && n.tag_name().name() == tag)
}

fn find_descendant<'a, 'b>(node: Node<'a, 'b>, tag: &str) -> Option<Node<'a, 'b>> {
    node.descendants()
        .find(|n| n.is_element() && n.tag_name().name() == tag)
}

fn child_elem<'a, 'b>(node: Node<'a, 'b>, tag: &str) -> Option<Node<'a, 'b>> {
    node.children()
        .find(|n| n.is_element() && n.tag_name().name() == tag)
}

fn guess_type(root: Node<'_, '_>) -> (Option<String>, Option<String>) {
    let choices: Vec<_> = root
        .descendants()
        .filter(|n| n.tag_name().name() == "choiceInteraction")
        .collect();
    if !choices.is_empty() {
        if choices.len() > 1 {
            if root.descendants().any(|n| {
                n.tag_name().name() == "outcomeDeclaration"
                    && n.attribute("identifier")
                        .is_some_and(|id| id.starts_with("RESPONDUS"))
            }) {
                return (
                    Some("choiceInteraction".into()),
                    Some("respondus_matching".into()),
                );
            }
            return (Some("choiceInteraction".into()), Some("matching".into()));
        }
        return (Some("choiceInteraction".into()), None);
    }
    if has_descendant(root, "associateInteraction") {
        return (Some("associateinteraction".into()), Some("matching".into()));
    }
    if has_descendant(root, "extendedTextInteraction") {
        return (Some("extendedTextInteraction".into()), None);
    }
    if has_descendant(root, "textEntryInteraction") {
        return (
            Some("textEntryInteraction".into()),
            Some("text_entry_interaction".into()),
        );
    }
    if has_descendant(root, "matchInteraction") {
        return (Some("matchInteraction".into()), Some("matching".into()));
    }
    if let Some(body) = find_descendant(root, "itemBody") {
        if has_descendant(body, "inlineChoiceInteraction") {
            return (
                Some("multiple_dropdowns_question".into()),
                Some("inline_choice".into()),
            );
        }
    }
    (None, None)
}

struct ItemConverter<'a> {
    xml: &'a str,
    root: Node<'a, 'a>,
    flavor: Option<&'a str>,
    path_map: &'a BTreeMap<String, String>,
    sorted_paths: &'a [String],
    migration_type: Option<String>,
    custom_type: Option<String>,
    original_answer_ids: Vec<String>,
    has_original_answer_ids: bool,
    used_ids: HashSet<u32>,
    question: Map<String, Value>,
}

impl<'a> ItemConverter<'a> {
    fn new(xml: &'a str, root: Node<'a, 'a>, opts: &'a ItemOpts) -> Self {
        let mut question = Map::new();
        question.insert("answers".into(), json!([]));
        question.insert("correct_comments".into(), json!(""));
        question.insert("incorrect_comments".into(), json!(""));
        question.insert("question_text".into(), json!(""));
        Self {
            xml,
            root,
            flavor: opts.flavor.as_deref(),
            path_map: &opts.file_path_map,
            sorted_paths: &opts.sorted_paths,
            migration_type: opts.interaction_type.clone(),
            custom_type: opts.custom_type.clone(),
            original_answer_ids: Vec::new(),
            has_original_answer_ids: false,
            used_ids: HashSet::new(),
            question,
        }
    }

    fn unique_id(&mut self) -> u32 {
        answer_id(&mut self.used_ids).unwrap_or(1)
    }

    fn get_or_generate_answer_id(&mut self, response_id: Option<&str>) -> u32 {
        if self.flavor == Some("canvas") {
            let id_str = if self.has_original_answer_ids {
                if !self.original_answer_ids.is_empty() {
                    self.original_answer_ids.remove(0)
                } else {
                    String::new()
                }
            } else {
                let raw = response_id.unwrap_or_default();
                if let Some(pos) = raw.to_ascii_lowercase().find("response_") {
                    format!("{}{}", &raw[..pos], &raw[pos + 9..])
                } else {
                    raw.to_string()
                }
            };
            let n = ruby_to_i(&id_str);
            if n == 0 || id_str.chars().any(|c| c.is_ascii_alphabetic()) {
                self.unique_id()
            } else {
                n as u32
            }
        } else {
            self.unique_id()
        }
    }

    fn sanitize(&self, html: &str, remove_extraneous: bool) -> String {
        sanitize_html_str(html, self.path_map, self.sorted_paths, remove_extraneous)
    }

    fn detect(&self, node: Node<'a, 'a>) -> (String, Option<String>) {
        detect_html(self.xml, node, self.flavor, self.path_map, self.sorted_paths)
    }

    fn parse_instructure_metadata(&mut self) {
        let Some(meta) = find_descendant(self.root, "instructureMetadata") else {
            return;
        };
        if let Some(bank) = inst_field(meta, "question_bank") {
            self.question.insert("question_bank_name".into(), json!(bank));
        }
        if let Some(bank_id) = inst_field(meta, "question_bank_iden") {
            self.question.insert("question_bank_id".into(), json!(bank_id));
            if let Some(bb) = inst_field(meta, "bb_question_bank_iden") {
                self.question.insert("bb_question_bank_id".into(), json!(bb));
            }
        }
        if let Some(score) = inst_field(meta, "max_score") {
            self.question
                .insert("points_possible".into(), json!(ruby_to_f(score).max(0.0)));
        }
        if let Some(score) = inst_field(meta, "points_possible") {
            self.question
                .insert("points_possible".into(), json!(ruby_to_f(score).max(0.0)));
        }
        if let Some(r) = inst_field(meta, "assessment_question_identifierref") {
            self.question
                .insert("assessment_question_migration_id".into(), json!(r));
        }
        if let Some(ids) = inst_field(meta, "original_answer_ids") {
            self.original_answer_ids = ids.split(',').map(str::to_string).collect();
            self.has_original_answer_ids = true;
        }
        if inst_field(meta, "cc_profile") == Some("cc.pattern_match.v0p1") {
            self.question.insert("is_cc_pattern_match".into(), json!(true));
        }
        if let Some(bb_type) = inst_field(meta, "bb_question_type") {
            self.migration_type = Some(bb_type.to_string());
            match bb_type {
                "True/False" => {
                    self.question.insert("question_type".into(), json!("true_false_question"));
                }
                "Short Response" | "Essay" => {
                    self.question.insert("question_type".into(), json!("essay_question"));
                }
                "Fill in the Blank Plus" => {
                    self.question.insert(
                        "question_type".into(),
                        json!("fill_in_multiple_blanks_question"),
                    );
                }
                "WCT_FillInTheBlank" => {
                    self.question.insert(
                        "question_type".into(),
                        json!("fill_in_multiple_blanks_question"),
                    );
                    self.question.insert("is_vista_fib".into(), json!(true));
                }
                "WCT_ShortAnswer" => {
                    let count = self
                        .root
                        .descendants()
                        .filter(|n| {
                            n.tag_name().name() == "responseDeclaration"
                                && n.attribute("baseType") == Some("string")
                        })
                        .count();
                    if count > 1 {
                        self.question.insert(
                            "question_type".into(),
                            json!("fill_in_multiple_blanks_question"),
                        );
                        self.question.insert("is_vista_fib".into(), json!(true));
                    }
                }
                "Jumbled Sentence" => {
                    self.question
                        .insert("question_type".into(), json!("multiple_dropdowns_question"));
                }
                "Presentation Only" => {
                    self.question.insert("question_type".into(), json!("text_only_question"));
                }
                _ => {}
            }
        } else if let Some(qtype) = inst_field(meta, "question_type") {
            let low = qtype.to_ascii_lowercase();
            let mapped = if low.contains("matching") {
                "matching_question"
            } else if low.contains("text information")
                || low.contains("textinformation")
                || low.contains("image")
            {
                "text_only_question"
            } else if qtype == "trueFalse" || low.contains("true/false") {
                "true_false_question"
            } else if qtype == "multiple_dropdowns" {
                "multiple_dropdowns_question"
            } else {
                qtype
            };
            self.migration_type = Some(mapped.to_string());
            if ALL_QUESTION_TYPES.contains(&mapped) {
                self.question.insert("question_type".into(), json!(mapped));
            }
        }
    }

    fn extract_question_text(&mut self, is_text_entry: bool) {
        let Some(body) = find_descendant(self.root, "itemBody") else {
            return;
        };
        let eff_type = self
            .custom_type
            .as_deref()
            .or(self.migration_type.as_deref())
            .unwrap_or("");
        let include_prompts = !matches!(
            eff_type,
            "fill_in_multiple_blanks_question"
                | "canvas_matching"
                | "matching_question"
                | "multiple_dropdowns_question"
                | "respondus_matching"
        );

        let mut text_nodes: Vec<Node<'a, 'a>> = Vec::new();
        for ch in body.children().filter(Node::is_element) {
            let name = ch.tag_name().name();
            if name == "div" || name == "p" {
                text_nodes.push(ch);
            } else if include_prompts && name == "extendedTextInteraction" {
                if let Some(p) = child_elem(ch, "prompt") {
                    text_nodes.push(p);
                }
            }
        }
        if include_prompts {
            for ci in body
                .descendants()
                .filter(|n| n.tag_name().name() == "choiceInteraction")
            {
                if let Some(p) = child_elem(ci, "prompt") {
                    text_nodes.push(p);
                }
            }
        }

        text_nodes.retain(|node| {
            let raw = self.render_node_inner(*node, is_text_entry);
            if raw.trim().is_empty() {
                return false;
            }
            if let Some(cls) = node.attribute("class") {
                if cls.eq_ignore_ascii_case("RESPONSE_BLOCK")
                    || cls.eq_ignore_ascii_case("RIGHT_MATCH_BLOCK")
                {
                    return false;
                }
            }
            !has_descendant(*node, "choiceInteraction")
                && !has_descendant(*node, "associateInteraction")
        });

        if !text_nodes.is_empty() {
            let mut out = String::new();
            for (i, node) in text_nodes.iter().enumerate() {
                if i > 0 {
                    out.push_str("\n<br/>\n");
                }
                if node.attribute("class") == Some("html") {
                    let txt = collect_text(*node);
                    out.push_str(&self.sanitize(&txt, false));
                } else {
                    let raw = self.render_node_inner(*node, is_text_entry);
                    out.push_str(&self.sanitize(&raw, false));
                }
            }
            self.question.insert("question_text".into(), json!(out));
        } else if body
            .descendants()
            .any(|n| n.tag_name().name() == "associateInteraction" && has_descendant(n, "prompt"))
        {
            self.question.insert("question_text".into(), json!(""));
        } else if let Some(node) = body
            .children()
            .find(|n| n.is_element() && matches!(n.tag_name().name(), "div" | "p"))
            .or_else(|| {
                body.descendants()
                    .find(|n| n.is_element() && matches!(n.tag_name().name(), "div" | "p"))
            })
        {
            let raw = self.render_node_inner(node, is_text_entry);
            self.question
                .insert("question_text".into(), json!(self.sanitize(&raw, false)));
        } else if let Some(txt) = body
            .children()
            .filter_map(|c| c.text())
            .find(|t| !t.trim().is_empty())
        {
            self.question
                .insert("question_text".into(), json!(self.sanitize(txt, false)));
        }
    }

    fn render_node_inner(&self, node: Node<'a, 'a>, replace_text_entry: bool) -> String {
        if !replace_text_entry || !has_descendant(node, "textEntryInteraction") {
            return inner_xml(self.xml, node).to_string();
        }
        let mut out = String::new();
        for ch in node.children() {
            if ch.is_element() && ch.tag_name().name() == "textEntryInteraction" {
                let rid = ch.attribute("responseIdentifier").unwrap_or_default();
                out.push_str(&format!("[{rid}]"));
            } else if ch.is_element() {
                let name = ch.tag_name().name();
                out.push('<');
                out.push_str(name);
                for attr in ch.attributes() {
                    out.push_str(&format!(
                        " {}=\"{}\"",
                        attr.name(),
                        canvas_web_core::redirect::html_escape(attr.value())
                    ));
                }
                out.push('>');
                out.push_str(&self.render_node_inner(ch, true));
                out.push_str(&format!("</{name}>"));
            } else if let Some(t) = ch.text() {
                out.push_str(&canvas_web_core::redirect::html_escape(t));
            }
        }
        out
    }

    fn get_feedback_id(&self, cond: Node<'a, 'a>) -> Option<String> {
        let fb = cond.descendants().find(|n| {
            n.tag_name().name() == "setOutcomeValue" && n.attribute("identifier") == Some("FEEDBACK")
        })?;
        let has_var = fb.descendants().any(|n| {
            n.tag_name().name() == "variable" && n.attribute("identifier") == Some("FEEDBACK")
        });
        if !has_var {
            return None;
        }
        let bv = fb.descendants().find(|n| {
            n.tag_name().name() == "baseValue" && n.attribute("baseType") == Some("identifier")
        })?;
        let id = collect_text(bv).trim().to_string();
        let low = id.to_ascii_lowercase();
        if low.contains("general_")
            || low.contains("_all")
            || low.contains("wrong")
            || low.contains("incorrect")
            || low.contains("correct")
            || low.ends_with("_ic")
            || low.ends_with("_c")
        {
            None
        } else {
            Some(id)
        }
    }

    fn attach_feedback_values(&self, answers: &mut [Map<String, Value>]) {
        let mut fb_map: HashMap<String, Node<'a, 'a>> = HashMap::new();
        for fb in self
            .root
            .descendants()
            .filter(|n| n.tag_name().name() == "modalFeedback")
        {
            if let Some(id) = fb.attribute("identifier") {
                if let Some(node) = find_descendant(fb, "p").or_else(|| find_descendant(fb, "div"))
                {
                    fb_map.insert(id.to_string(), node);
                }
            }
        }
        for ans in answers.iter_mut() {
            if let Some(fid) = ans.remove("feedback_id").and_then(|v| v.as_str().map(str::to_string)) {
                if let Some(&node) = fb_map.get(&fid) {
                    let (txt, html) = self.detect(node);
                    ans.insert("comments".into(), json!(txt));
                    if let Some(h) = html {
                        ans.insert("comments_html".into(), json!(h));
                    }
                }
            }
        }
    }

    fn get_feedback(&mut self) {
        let mut answers: Vec<Map<String, Value>> = self
            .question
            .get("answers")
            .and_then(Value::as_array)
            .map(|a| a.iter().filter_map(|v| v.as_object().cloned()).collect())
            .unwrap_or_default();
        for fb in self
            .root
            .descendants()
            .filter(|n| n.tag_name().name() == "modalFeedback")
        {
            let id = fb.attribute("identifier").unwrap_or_default();
            let low = id.to_ascii_lowercase();
            if low.contains("wrong") || low.contains("incorrect") || low.ends_with("_ic") {
                let (txt, html) = self.detect(fb);
                self.question.insert("incorrect_comments".into(), json!(txt));
                if let Some(h) = html {
                    self.question.insert("incorrect_comments_html".into(), json!(h));
                }
            } else if low.contains("correct") || low.ends_with("_c") {
                if fb
                    .descendants()
                    .any(|n| n.tag_name().name() == "div" && n.attribute("class") == Some("solution"))
                {
                    let sol = clear_html(&collapse_ws(collect_text(fb).trim()));
                    self.question.insert("example_solution".into(), json!(sol));
                } else {
                    let (txt, html) = self.detect(fb);
                    self.question.insert("correct_comments".into(), json!(txt));
                    if let Some(h) = html {
                        self.question.insert("correct_comments_html".into(), json!(h));
                    }
                }
            } else if low.contains("solution") {
                let sol = clear_html(&collapse_ws(collect_text(fb).trim()));
                self.question.insert("example_solution".into(), json!(sol));
            } else if (self.flavor == Some("d2l") && !collect_text(fb).trim().is_empty())
                || low.contains("general_")
                || low.contains("_all")
            {
                let (txt, html) = self.detect(fb);
                self.question.insert("neutral_comments".into(), json!(txt));
                if let Some(h) = html {
                    self.question.insert("neutral_comments_html".into(), json!(h));
                }
            } else if let Some(rest) = low.strip_prefix("feedback_") {
                if let Some(num) = rest.strip_suffix("_fb") {
                    if num.bytes().all(|b| b.is_ascii_digit()) {
                        let target = format!("RESPONSE_{num}");
                        if let Some(ans) = answers
                            .iter_mut()
                            .find(|a| a.get("migration_id").and_then(Value::as_str) == Some(&target))
                        {
                            let (txt, html) = self.detect(fb);
                            ans.insert("comments".into(), json!(txt));
                            if let Some(h) = html {
                                ans.insert("comments_html".into(), json!(h));
                            }
                        }
                    }
                }
            }
        }
        self.question.insert(
            "answers".into(),
            Value::Array(answers.into_iter().map(Value::Object).collect()),
        );
    }

    fn get_response_weight(&self, cond: Node<'a, 'a>) -> i64 {
        let find_base = |pred: &dyn Fn(Node<'a, 'a>) -> bool, sum_only: bool, direct_only: bool| -> Option<Node<'a, 'a>> {
            for sov in cond
                .descendants()
                .filter(|n| n.tag_name().name() == "setOutcomeValue" && pred(*n))
            {
                if sum_only {
                    if let Some(sum) = find_descendant(sov, "sum") {
                        if let Some(bv) = sum
                            .descendants()
                            .find(|n| n.tag_name().name() == "baseValue" && n.attribute("baseType").is_some())
                        {
                            return Some(bv);
                        }
                    }
                } else if direct_only {
                    if let Some(bv) = sov
                        .children()
                        .find(|n| n.tag_name().name() == "baseValue" && n.attribute("baseType").is_some())
                    {
                        return Some(bv);
                    }
                } else if let Some(bv) = sov
                    .descendants()
                    .find(|n| n.tag_name().name() == "baseValue" && n.attribute("baseType").is_some())
                {
                    return Some(bv);
                }
            }
            None
        };

        let base = find_base(&|n| n.attribute("identifier") == Some("SCORE"), true, false)
            .or_else(|| find_base(&|n| n.attribute("identifier") == Some("D2L_CORRECT"), true, false))
            .or_else(|| find_base(&|n| n.attribute("identifier") == Some("SCORE"), false, true))
            .or_else(|| {
                find_base(
                    &|n| n.attribute("identifier").is_some_and(|s| s.starts_with("SCORE")),
                    false,
                    false,
                )
            })
            .or_else(|| {
                find_base(
                    &|n| n.attribute("identifier").is_some_and(|s| s.ends_with("SCORE")),
                    false,
                    false,
                )
            });

        let Some(node) = base else {
            return DEFAULT_INCORRECT_WEIGHT;
        };
        let txt = collect_text(node);
        match node.attribute("baseType").unwrap_or_default() {
            "float" => {
                if txt.to_ascii_lowercase().contains("score.max") || ruby_to_f(&txt) > 0.0 {
                    DEFAULT_CORRECT_WEIGHT
                } else {
                    DEFAULT_INCORRECT_WEIGHT
                }
            }
            "integer" => {
                if ruby_to_i(&txt) > 0 {
                    DEFAULT_CORRECT_WEIGHT
                } else {
                    DEFAULT_INCORRECT_WEIGHT
                }
            }
            "boolean" => {
                if txt.trim().eq_ignore_ascii_case("true") {
                    DEFAULT_CORRECT_WEIGHT
                } else {
                    DEFAULT_INCORRECT_WEIGHT
                }
            }
            _ => DEFAULT_INCORRECT_WEIGHT,
        }
    }

    fn parse_choice(&mut self, is_likert: bool) {
        let mut answers: Vec<Map<String, Value>> = Vec::new();
        let mut idx_map: HashMap<String, usize> = HashMap::new();
        let is_multi_dd = self.question.get("question_type").and_then(Value::as_str)
            == Some("multiple_dropdowns_question");

        for ci in self
            .root
            .descendants()
            .filter(|n| n.tag_name().name() == "choiceInteraction")
        {
            for choice in ci
                .descendants()
                .filter(|n| n.tag_name().name() == "simpleChoice")
            {
                let mut ans = Map::new();
                ans.insert("weight".into(), json!(DEFAULT_INCORRECT_WEIGHT));
                let mid = choice.attribute("identifier").unwrap_or_default().to_string();
                ans.insert("migration_id".into(), json!(mid));
                let aid = self.get_or_generate_answer_id(Some(&mid));
                ans.insert("id".into(), json!(aid));

                if let Some(fi) = find_descendant(choice, "feedbackInline") {
                    let first_text = choice
                        .first_child()
                        .and_then(|c| c.text())
                        .unwrap_or_default()
                        .trim()
                        .to_string();
                    ans.insert("text".into(), json!(first_text));
                    ans.insert("comments".into(), json!(collect_text(fi).trim()));
                } else {
                    let raw_text = collect_text(choice);
                    let mut text = collapse_ws(clear_html(&raw_text).trim());
                    if choice
                        .descendants()
                        .any(|n| n.tag_name().name() == "div" && n.attribute("class") == Some("text"))
                    {
                        text = raw_text.trim().to_string();
                    } else {
                        let html_div = choice
                            .descendants()
                            .find(|n| n.tag_name().name() == "div" && n.attribute("class") == Some("html"));
                        let raw_for_san = if html_div.is_some() {
                            raw_text.clone()
                        } else {
                            inner_xml(self.xml, choice).to_string()
                        };
                        let sanitized = self.sanitize(&raw_for_san, true);
                        let escaped = canvas_web_core::redirect::html_escape(&text);
                        if !sanitized.is_empty() && sanitized != escaped {
                            ans.insert("html".into(), json!(sanitized));
                        }
                    }
                    ans.insert("text".into(), json!(text));
                }

                if ans.get("text").and_then(Value::as_str).unwrap_or_default().is_empty() {
                    let low_mid = mid.to_ascii_lowercase();
                    let fallback = if low_mid.contains("true") || low_mid.contains("false") {
                        clear_html(&mid)
                    } else {
                        DEFAULT_ANSWER_TEXT.to_string()
                    };
                    ans.insert("text".into(), json!(fallback));
                }
                if self.flavor == Some("bblearn")
                    && self.question.get("question_type").and_then(Value::as_str)
                        == Some("true_false_question")
                    && (mid.to_ascii_lowercase().contains("true")
                        || mid.to_ascii_lowercase().contains("false"))
                {
                    ans.insert("text".into(), json!(mid));
                }

                let idx = answers.len();
                if let Some(rid) = ci.attribute("responseIdentifier").filter(|_| is_multi_dd) {
                    ans.insert("blank_id".into(), json!(rid));
                    idx_map.insert(format!("{rid}_{mid}"), idx);
                } else {
                    idx_map.insert(mid, idx);
                }
                answers.push(ans);
            }
        }

        if is_likert {
            for cc in self
                .root
                .descendants()
                .filter(|n| n.tag_name().name() == "choiceTableColumn")
            {
                if let Some(label) = cc.attribute("label") {
                    let id = self.unique_id();
                    let mut ans = Map::new();
                    ans.insert("weight".into(), json!(DEFAULT_CORRECT_WEIGHT));
                    ans.insert("id".into(), json!(id));
                    ans.insert(
                        "migration_id".into(),
                        cc.attribute("id").map(|s| json!(s)).unwrap_or(Value::Null),
                    );
                    ans.insert("text".into(), json!(label));
                    answers.push(ans);
                }
            }
        }

        let is_either_or = self
            .migration_type
            .as_deref()
            .is_some_and(|s| s.to_ascii_lowercase().contains("either/or"));
        let use_set_var_zero = self.flavor == Some("respondus");

        // Process responseProcessing responseCondition
        for rp in self
            .root
            .descendants()
            .filter(|n| n.tag_name().name() == "responseProcessing")
        {
            for cond in rp
                .descendants()
                .filter(|n| n.tag_name().name() == "responseCondition")
            {
                if is_multi_dd {
                    for m in cond.descendants().filter(|n| n.tag_name().name() == "match") {
                        if let (Some(bid), Some(bv)) = (
                            find_descendant(m, "variable").and_then(|v| v.attribute("identifier")),
                            find_descendant(m, "baseValue"),
                        ) {
                            let key = format!("{bid}_{}", collect_text(bv));
                            if let Some(&idx) = idx_map.get(&key) {
                                answers[idx].insert("weight".into(), json!(self.get_response_weight(cond)));
                            }
                        }
                    }
                } else if self.root.descendants().any(|n| {
                    n.tag_name().name() == "instructureField"
                        && n.attribute("name") == Some("bb_question_type")
                        && n.attribute("value") == Some("Multiple Answer")
                }) && cond
                    .descendants()
                    .any(|n| {
                        n.tag_name().name() == "responseIf"
                            && child_elem(n, "and").is_some_and(|a| child_elem(a, "match").is_some())
                    })
                {
                    if let Some(rif) = cond.descendants().find(|n| n.tag_name().name() == "responseIf") {
                        if let Some(and_node) = child_elem(rif, "and") {
                            let matches: Vec<String> = and_node
                                .children()
                                .filter(|n| n.tag_name().name() == "match")
                                .filter_map(|m| {
                                    m.descendants()
                                        .find(|b| b.tag_name().name() == "baseValue" && b.attribute("baseType") == Some("identifier"))
                                        .map(|b| collect_text(b).trim().to_string())
                                })
                                .collect();
                            let not_matches: Vec<String> = and_node
                                .children()
                                .filter(|n| n.tag_name().name() == "not")
                                .flat_map(|n| n.descendants().filter(|m| m.tag_name().name() == "match"))
                                .filter_map(|m| {
                                    m.descendants()
                                        .find(|b| b.tag_name().name() == "baseValue" && b.attribute("baseType") == Some("identifier"))
                                        .map(|b| collect_text(b).trim().to_string())
                                })
                                .collect();
                            let mut actual_ids: Vec<String> = idx_map.keys().cloned().collect();
                            actual_ids.sort();
                            actual_ids.dedup();
                            let mut putative: Vec<String> = matches.iter().chain(&not_matches).cloned().collect();
                            putative.sort();
                            putative.dedup();
                            let real_matches: Vec<String> = if putative.iter().all(|p| actual_ids.contains(p)) {
                                matches
                            } else {
                                matches
                                    .iter()
                                    .filter_map(|bad| {
                                        putative
                                            .iter()
                                            .position(|p| p == bad)
                                            .and_then(|pos| actual_ids.get(pos).cloned())
                                    })
                                    .collect()
                            };
                            let w = self.get_response_weight(rif);
                            let fid = self.get_feedback_id(rif);
                            for mid in real_matches {
                                if let Some(&idx) = idx_map.get(&mid) {
                                    answers[idx].insert("weight".into(), json!(w));
                                    if !answers[idx].contains_key("feedback_id") {
                                        if let Some(ref f) = fid {
                                            answers[idx].insert("feedback_id".into(), json!(f));
                                        }
                                    }
                                }
                            }
                        }
                    }
                } else if cond.descendants().any(|n| {
                    n.tag_name().name() == "match"
                        && n.descendants().any(|v| {
                            v.tag_name().name() == "variable"
                                && matches!(v.attribute("identifier"), Some("RESP_MC" | "response"))
                        })
                }) {
                    if let Some(bv) = cond
                        .descendants()
                        .filter(|n| n.tag_name().name() == "match")
                        .find_map(|m| {
                            m.descendants().find(|b| {
                                b.tag_name().name() == "baseValue"
                                    && b.attribute("baseType") == Some("identifier")
                            })
                        })
                    {
                        let mut mid = collect_text(bv).trim().to_string();
                        if is_either_or {
                            mid = mid.replacen('.', "_", 1);
                        }
                        let idx = idx_map.get(&mid).copied().or_else(|| {
                            answers
                                .iter()
                                .position(|a| a.get("text").and_then(Value::as_str) == Some(&mid))
                        });
                        if let Some(idx) = idx {
                            answers[idx].insert("weight".into(), json!(self.get_response_weight(cond)));
                            if !answers[idx].contains_key("feedback_id") {
                                if let Some(f) = self.get_feedback_id(cond) {
                                    answers[idx].insert("feedback_id".into(), json!(f));
                                }
                            }
                        }
                    }
                } else if cond.descendants().any(|n| {
                    n.tag_name().name() == "member"
                        && n.descendants().any(|v| {
                            v.tag_name().name() == "variable"
                                && v.attribute("identifier") == Some("RESP_MC")
                        })
                }) {
                    if let Some(bv) = cond
                        .descendants()
                        .filter(|n| n.tag_name().name() == "member")
                        .find_map(|m| {
                            m.descendants().find(|b| {
                                b.tag_name().name() == "baseValue"
                                    && b.attribute("baseType") == Some("identifier")
                            })
                        })
                    {
                        let mid = collect_text(bv);
                        if let Some(&idx) = idx_map.get(mid.trim()) {
                            answers[idx].insert("weight".into(), json!(self.get_response_weight(cond)));
                            if !answers[idx].contains_key("feedback_id") {
                                if let Some(f) = self.get_feedback_id(cond) {
                                    answers[idx].insert("feedback_id".into(), json!(f));
                                }
                            }
                        }
                    }
                } else if cond.descendants().any(|n| {
                    n.tag_name().name() == "match"
                        && n.descendants().any(|v| {
                            v.tag_name().name() == "variable"
                                && v.attribute("identifier").is_some_and(|s| s.starts_with("TF"))
                        })
                }) {
                    if let Some(bv) = cond
                        .descendants()
                        .filter(|n| n.tag_name().name() == "match")
                        .find_map(|m| {
                            m.descendants().find(|b| {
                                b.tag_name().name() == "baseValue"
                                    && b.attribute("baseType") == Some("identifier")
                            })
                        })
                    {
                        let mid = collect_text(bv);
                        if let Some(&idx) = idx_map.get(mid.trim()) {
                            answers[idx].insert("weight".into(), json!(self.get_response_weight(cond)));
                            if !answers[idx].contains_key("feedback_id") {
                                if let Some(f) = self.get_feedback_id(cond) {
                                    answers[idx].insert("feedback_id".into(), json!(f));
                                }
                            }
                        }
                        self.question
                            .insert("question_type".into(), json!("true_false_question"));
                    }
                } else if let Some(and_node) = cond
                    .descendants()
                    .find(|n| n.tag_name().name() == "responseIf")
                    .and_then(|rif| child_elem(rif, "and"))
                    .filter(|a| child_elem(*a, "member").is_some())
                {
                    let all_resp_ids: Vec<String> = and_node
                        .descendants()
                        .filter(|b| b.tag_name().name() == "baseValue" && b.attribute("baseType") == Some("identifier"))
                        .map(|b| collect_text(b).trim().to_string())
                        .collect();
                    let fid = self.get_feedback_id(cond);
                    for mem in and_node.children().filter(|n| n.tag_name().name() == "member") {
                        if let Some(bv) = mem.descendants().find(|b| {
                            b.tag_name().name() == "baseValue" && b.attribute("baseType") == Some("identifier")
                        }) {
                            let mid = collect_text(bv).trim().to_string();
                            let idx = idx_map.get(&mid).copied().or_else(|| {
                                if all_resp_ids.len() == answers.len() {
                                    all_resp_ids.iter().position(|x| x == &mid)
                                } else {
                                    None
                                }
                            });
                            if let Some(idx) = idx {
                                answers[idx].insert("weight".into(), json!(DEFAULT_CORRECT_WEIGHT));
                                if !answers[idx].contains_key("feedback_id") {
                                    if let Some(ref f) = fid {
                                        answers[idx].insert("feedback_id".into(), json!(f));
                                    }
                                }
                            }
                        }
                    }
                } else {
                    for r_if in cond
                        .descendants()
                        .filter(|n| matches!(n.tag_name().name(), "responseIf" | "responseElseIf"))
                    {
                        let bv = r_if
                            .descendants()
                            .filter(|n| n.tag_name().name() == "match")
                            .find_map(|m| {
                                m.descendants().find(|b| {
                                    b.tag_name().name() == "baseValue"
                                        && b.attribute("baseType") == Some("identifier")
                                })
                            })
                            .or_else(|| {
                                r_if.descendants()
                                    .filter(|n| n.tag_name().name() == "member")
                                    .find_map(|m| {
                                        m.descendants().find(|b| {
                                            b.tag_name().name() == "baseValue"
                                                && b.attribute("baseType") == Some("identifier")
                                        })
                                    })
                            });
                        if let Some(bv) = bv {
                            let mid = collect_text(bv).trim().to_string();
                            let idx = idx_map.get(&mid).copied().or_else(|| {
                                answers.iter().position(|a| {
                                    a.get("text")
                                        .and_then(Value::as_str)
                                        .is_some_and(|t| t.eq_ignore_ascii_case(&mid))
                                })
                            });
                            if let Some(idx) = idx {
                                let w = self.get_response_weight(r_if);
                                answers[idx].insert("weight".into(), json!(w));
                                if !answers[idx].contains_key("feedback_id") {
                                    if let Some(f) = self.get_feedback_id(r_if) {
                                        answers[idx].insert("feedback_id".into(), json!(f));
                                    }
                                }
                                if use_set_var_zero
                                    && w == 0
                                    && r_if.descendants().any(|n| {
                                        n.tag_name().name() == "setOutcomeValue"
                                            && n.attribute("identifier") == Some("QUE_SCORE")
                                            && n.children().any(|c| {
                                                c.tag_name().name() == "baseValue"
                                                    && c.attribute("baseType").is_some()
                                            })
                                    })
                                {
                                    answers[idx].insert("zero_weight_set_not_summed".into(), json!(true));
                                }
                            }
                        }
                        if !self.question.contains_key("points_possible") {
                            let scores: Vec<i64> = cond
                                .descendants()
                                .filter(|n| {
                                    n.tag_name().name() == "setOutcomeValue"
                                        && n.attribute("identifier") == Some("QUE_SCORE")
                                })
                                .flat_map(|n| {
                                    n.children().filter(|c| {
                                        c.tag_name().name() == "baseValue"
                                            && c.attribute("baseType").is_some()
                                    })
                                })
                                .map(|b| ruby_to_i(&collect_text(b)))
                                .collect();
                            if let Some(&max_s) = scores.iter().max() {
                                self.question.insert("points_possible".into(), json!(max_s));
                            }
                        }
                    }
                }
            }
        }

        // Explicit correctResponse > value / Value
        for cr in self
            .root
            .descendants()
            .filter(|n| n.tag_name().name() == "correctResponse")
        {
            for val in cr
                .children()
                .filter(|c| c.is_element() && matches!(c.tag_name().name(), "value" | "Value"))
            {
                let cid = collect_text(val);
                if let Some(&idx) = idx_map.get(cid.trim()) {
                    answers[idx].insert("weight".into(), json!(DEFAULT_CORRECT_WEIGHT));
                }
            }
        }

        self.attach_feedback_values(&mut answers);

        let mut correct_answers = answers
            .iter()
            .filter(|a| a.get("weight").and_then(Value::as_i64).unwrap_or(0) > 0)
            .count();
        if correct_answers == 0 && use_set_var_zero {
            for ans in answers.iter_mut() {
                if ans.remove("zero_weight_set_not_summed").is_some() {
                    ans.insert("weight".into(), json!(DEFAULT_CORRECT_WEIGHT));
                    correct_answers += 1;
                }
            }
        }
        if correct_answers == 0 {
            self.question.insert(
                "import_error".into(),
                json!("The importer couldn't determine the correct answers for this question."),
            );
        }
        if !self.question.contains_key("question_type") {
            let qt = if correct_answers == 1 {
                "multiple_choice_question"
            } else {
                "multiple_answers_question"
            };
            self.question.insert("question_type".into(), json!(qt));
        }
        if is_likert {
            self.question
                .insert("question_type".into(), json!("multiple_choice_question"));
        }

        // True/False normalization
        if self.question.get("question_type").and_then(Value::as_str) == Some("true_false_question")
        {
            let mut valid = false;
            if answers.len() == 2 {
                let t_pos = answers.iter().position(|a| {
                    a.get("text")
                        .and_then(Value::as_str)
                        .is_some_and(|s| s.to_ascii_lowercase().contains("true"))
                });
                if let Some(ti) = t_pos {
                    let fi = 1 - ti;
                    if answers[fi]
                        .get("text")
                        .and_then(Value::as_str)
                        .is_some_and(|s| s.to_ascii_lowercase().contains("false"))
                    {
                        valid = true;
                        let mut t_ans = answers[ti].clone();
                        let mut f_ans = answers[fi].clone();
                        t_ans.insert("text".into(), json!("True"));
                        f_ans.insert("text".into(), json!("False"));
                        answers = vec![t_ans, f_ans];
                    }
                }
            }
            if !valid {
                self.question
                    .insert("question_type".into(), json!("multiple_choice_question"));
            }
        }

        if is_either_or {
            for ans in answers.iter_mut() {
                if let Some(txt) = ans.get("text").and_then(Value::as_str).map(str::to_string) {
                    let parts: Vec<&str> = txt.split(['_', '.']).collect();
                    if parts.len() >= 3 {
                        let chosen = if parts[2].to_ascii_lowercase().contains("true") {
                            parts[0]
                        } else {
                            parts[1]
                        };
                        ans.insert("text".into(), json!(chosen));
                    }
                }
            }
        }

        self.question.insert(
            "answers".into(),
            Value::Array(answers.into_iter().map(Value::Object).collect()),
        );
        self.get_feedback();
    }

    fn parse_extended_text(&mut self) {
        let mut answers: Vec<Map<String, Value>> = Vec::new();
        let mut fib_map: HashMap<String, String> = HashMap::new();

        if self.question.remove("is_vista_fib").is_some() {
            let qt = self
                .question
                .get("question_text")
                .and_then(Value::as_str)
                .unwrap_or_default();
            let mut count = 0usize;
            let mut rest = qt;
            while let Some(open) = rest.find('[') {
                rest = &rest[open + 1..];
                if let Some(close) = rest.find(']') {
                    count += 1;
                    fib_map.insert(format!("FIB{count:02}"), rest[..close].to_string());
                    rest = &rest[close + 1..];
                } else {
                    break;
                }
            }
        } else if self.question.get("question_type").and_then(Value::as_str)
            == Some("fill_in_multiple_blanks_question")
        {
            for ch in self.root.document().root().children() {
                if ch.is_comment() {
                    if let Some(txt) = ch.text() {
                        let mut rest = txt;
                        let needle = "Warning: replacing bad NMTOKEN \"";
                        while let Some(pos) = rest.find(needle) {
                            rest = &rest[pos + needle.len()..];
                            if let Some(q1) = rest.find('"') {
                                let orig = &rest[..q1];
                                rest = &rest[q1 + 1..];
                                if let Some(after) = rest.strip_prefix(" with \"") {
                                    if let Some(q2) = after.find('"') {
                                        let repl = &after[..q2];
                                        fib_map.insert(repl.to_string(), orig.to_string());
                                        rest = &after[q2 + 1..];
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }

        let is_fimb = self.question.get("question_type").and_then(Value::as_str)
            == Some("fill_in_multiple_blanks_question");

        for rp in self
            .root
            .descendants()
            .filter(|n| n.tag_name().name() == "responseProcessing")
        {
            for cond in rp
                .descendants()
                .filter(|n| n.tag_name().name() == "responseCondition")
            {
                for m in cond
                    .descendants()
                    .filter(|n| matches!(n.tag_name().name(), "stringMatch" | "match"))
                {
                    let bv = m
                        .descendants()
                        .find(|b| b.tag_name().name() == "baseValue" && b.attribute("baseType") == Some("string"))
                        .or_else(|| {
                            m.descendants().find(|b| {
                                b.tag_name().name() == "baseValue"
                                    && b.attribute("baseType") == Some("identifier")
                            })
                        });
                    let text = bv.map(|b| collect_text(b)).unwrap_or_default();
                    let existing_idx = if !is_fimb {
                        answers
                            .iter()
                            .position(|a| a.get("text").and_then(Value::as_str) == Some(&text))
                    } else {
                        None
                    };
                    let mut ans = if let Some(idx) = existing_idx {
                        answers[idx].clone()
                    } else {
                        let mut a = Map::new();
                        a.insert("text".into(), json!(text));
                        a
                    };
                    if !ans.contains_key("feedback_id") {
                        if let Some(fid) = self.get_feedback_id(cond) {
                            ans.insert("feedback_id".into(), json!(fid));
                        }
                    }
                    if is_fimb {
                        if let Some(var) = find_descendant(m, "variable")
                            .and_then(|v| v.attribute("identifier"))
                        {
                            let raw_id = var.trim();
                            let mapped = fib_map
                                .get(raw_id)
                                .cloned()
                                .unwrap_or_else(|| raw_id.to_string());
                            let cleaned: String = mapped
                                .chars()
                                .map(|c| {
                                    if c.is_ascii_alphanumeric() || matches!(c, '-' | '.' | '_') {
                                        c
                                    } else {
                                        '-'
                                    }
                                })
                                .collect();
                            let mut qtext = self
                                .question
                                .get("question_text")
                                .and_then(Value::as_str)
                                .unwrap_or_default()
                                .to_string();
                            if mapped != cleaned {
                                qtext = qtext.replace(&format!("[{mapped}]"), &format!("[{cleaned}]"));
                            }
                            if !qtext.contains(&format!("[{cleaned}]")) {
                                qtext.push_str(&format!(" [{cleaned}]"));
                            }
                            self.question.insert("question_text".into(), json!(qtext));
                            ans.insert("blank_id".into(), json!(cleaned));
                        }
                    }
                    if let Some(idx) = existing_idx {
                        answers[idx] = ans;
                        continue;
                    }
                    if ans.get("text").and_then(Value::as_str).unwrap_or_default().is_empty() {
                        continue;
                    }
                    ans.insert("weight".into(), json!(DEFAULT_CORRECT_WEIGHT));
                    ans.insert("comments".into(), json!(""));
                    let aid = self.get_or_generate_answer_id(bv.and_then(|b| b.attribute("identifier")));
                    ans.insert("id".into(), json!(aid));
                    answers.push(ans);
                }
            }
        }

        for cr in self
            .root
            .descendants()
            .filter(|n| n.tag_name().name() == "correctResponse")
        {
            for val in cr.descendants().filter(|n| n.tag_name().name() == "value") {
                let id = self.unique_id();
                let mut ans = Map::new();
                ans.insert("id".into(), json!(id));
                ans.insert("weight".into(), json!(DEFAULT_CORRECT_WEIGHT));
                ans.insert("text".into(), json!(collect_text(val)));
                answers.push(ans);
            }
        }

        if !answers.is_empty() {
            if !self.question.contains_key("question_type") {
                self.question
                    .insert("question_type".into(), json!("short_answer_question"));
            }
            self.attach_feedback_values(&mut answers);
        } else {
            self.question
                .insert("question_type".into(), json!("essay_question"));
        }

        self.question.insert(
            "answers".into(),
            Value::Array(answers.into_iter().map(Value::Object).collect()),
        );
        self.get_feedback();
    }

    fn parse_fill_in_the_blank(&mut self) {
        let ct = self.custom_type.clone().unwrap_or_default();
        let qtype = if ct == "multiple_dropdowns_question" || ct == "inline_choice" {
            "multiple_dropdowns_question"
        } else {
            "fill_in_multiple_blanks_question"
        };
        self.question.insert("question_type".into(), json!(qtype));

        let mut answers: Vec<Map<String, Value>> = Vec::new();
        if ct == "angel" {
            if let Some(body) = find_descendant(self.root, "itemBody") {
                let mut out = String::new();
                for ch in body.children() {
                    if ch.is_element() && ch.tag_name().name() == "textEntryInteraction" {
                        let rid = ch.attribute("responseIdentifier").unwrap_or_default();
                        out.push_str(&format!(" [{rid}] "));
                    } else {
                        let t = collect_text(ch)
                            .replace("]]>", "")
                            .replace("<div></div>", "");
                        out.push_str(t.trim());
                    }
                }
                self.question.insert("question_text".into(), json!(out));
            }
            for cond in self
                .root
                .descendants()
                .filter(|n| n.tag_name().name() == "responseCondition")
            {
                for m in cond.descendants().filter(|n| {
                    matches!(
                        n.tag_name().name(),
                        "stringMatch" | "substring" | "equalRounded" | "equal"
                    )
                }) {
                    let bv = m.descendants().find(|b| {
                        b.tag_name().name() == "baseValue"
                            && matches!(b.attribute("baseType"), Some("string" | "integer" | "float"))
                    });
                    let txt = bv.map(|b| collect_text(b).trim().to_string()).unwrap_or_default();
                    if txt.is_empty() {
                        continue;
                    }
                    let id = self.unique_id();
                    let bid = find_descendant(m, "variable")
                        .and_then(|v| v.attribute("identifier"))
                        .map(|s| json!(s))
                        .unwrap_or(Value::Null);
                    let mut ans = Map::new();
                    ans.insert("text".into(), json!(txt));
                    ans.insert("weight".into(), json!(DEFAULT_CORRECT_WEIGHT));
                    ans.insert("comments".into(), json!(""));
                    ans.insert("id".into(), json!(id));
                    ans.insert("blank_id".into(), bid);
                    answers.push(ans);
                }
            }
        } else if ct == "fillinmultiple" {
            for cond in self
                .root
                .descendants()
                .filter(|n| n.tag_name().name() == "responseCondition")
            {
                for m in cond.descendants().filter(|n| n.tag_name().name() == "stringMatch") {
                    for bv in m.descendants().filter(|b| {
                        b.tag_name().name() == "baseValue" && b.attribute("baseType") == Some("string")
                    }) {
                        let Some(raw_bid) = bv.attribute("identifier") else {
                            continue;
                        };
                        let bid = if let Some(rest) = raw_bid.strip_prefix("RESPONSE_-") {
                            if let Some((inner, _)) = rest.split_once('-') {
                                inner.to_string()
                            } else {
                                raw_bid.to_string()
                            }
                        } else {
                            raw_bid.to_string()
                        };
                        let id = self.unique_id();
                        let txt = self.sanitize(&collect_text(bv), true);
                        let mut ans = Map::new();
                        ans.insert("weight".into(), json!(DEFAULT_CORRECT_WEIGHT));
                        ans.insert("id".into(), json!(id));
                        ans.insert("text".into(), json!(txt));
                        ans.insert("blank_id".into(), json!(bid));
                        answers.push(ans);
                    }
                }
            }
        } else if ct == "text_entry_interaction" {
            for rd in self
                .root
                .descendants()
                .filter(|n| n.tag_name().name() == "responseDeclaration")
            {
                let rid = rd.attribute("identifier").unwrap_or_default();
                for cr in rd.descendants().filter(|n| n.tag_name().name() == "correctResponse") {
                    for val in cr.descendants().filter(|n| n.tag_name().name() == "value") {
                        let id = self.unique_id();
                        let mut ans = Map::new();
                        ans.insert("id".into(), json!(id));
                        ans.insert("weight".into(), json!(DEFAULT_CORRECT_WEIGHT));
                        ans.insert("text".into(), json!(collect_text(val)));
                        ans.insert("blank_id".into(), json!(rid));
                        answers.push(ans);
                    }
                }
            }
        } else if ct == "inline_choice" {
            let mut idx_map: HashMap<(String, String), usize> = HashMap::new();
            if let Some(body) = find_descendant(self.root, "itemBody") {
                let rewritten = self.render_inline_body(body, &mut answers, &mut idx_map);
                self.question.insert(
                    "question_text".into(),
                    json!(rewritten.trim().replace("&nbsp;", "\u{00a0}")),
                );
            }
            for rd in self
                .root
                .descendants()
                .filter(|n| n.tag_name().name() == "responseDeclaration")
            {
                let rid = rd.attribute("identifier").unwrap_or_default().to_string();
                for cr in rd.descendants().filter(|n| n.tag_name().name() == "correctResponse") {
                    for val in cr.descendants().filter(|n| n.tag_name().name() == "value") {
                        let cid = collect_text(val);
                        if let Some(&idx) = idx_map.get(&(rid.clone(), cid)) {
                            answers[idx].insert("weight".into(), json!(DEFAULT_CORRECT_WEIGHT));
                        }
                    }
                }
            }
        } else if find_descendant(self.root, "itemBody")
            .is_some_and(|b| has_descendant(b, "extendedTextInteraction"))
        {
            // D2L
            let mut qtext = String::new();
            if let Some(body) = find_descendant(self.root, "itemBody") {
                for ch in body.children().filter(Node::is_element) {
                    match ch.tag_name().name() {
                        "div" => qtext.push_str(&self.sanitize(&collect_text(ch), true)),
                        "extendedTextInteraction" => {
                            let id = ch.attribute("responseIdentifier").unwrap_or_default();
                            qtext.push_str(&format!(" [{id}] "));
                        }
                        _ => {}
                    }
                }
            }
            self.question.insert("question_text".into(), json!(qtext));
            for cond in self
                .root
                .descendants()
                .filter(|n| n.tag_name().name() == "responseCondition")
            {
                for m in cond.descendants().filter(|n| n.tag_name().name() == "stringMatch") {
                    let Some(bid) = find_descendant(m, "variable")
                        .and_then(|v| v.attribute("identifier"))
                    else {
                        continue;
                    };
                    let txt = find_descendant(m, "baseValue")
                        .map(|b| self.sanitize(&collect_text(b), true))
                        .unwrap_or_default();
                    let id = self.unique_id();
                    let mut ans = Map::new();
                    ans.insert("id".into(), json!(id));
                    ans.insert("weight".into(), json!(DEFAULT_CORRECT_WEIGHT));
                    ans.insert("text".into(), json!(txt));
                    ans.insert("blank_id".into(), json!(bid));
                    answers.push(ans);
                }
            }
        } else {
            // Canvas FIMB / multiple dropdowns
            let mut idx_map: HashMap<String, usize> = HashMap::new();
            for ci in self
                .root
                .descendants()
                .filter(|n| n.tag_name().name() == "choiceInteraction")
            {
                let bid = ci
                    .attribute("responseIdentifier")
                    .map(|s| s.strip_prefix("response_").unwrap_or(s).to_string());
                for sc in ci.descendants().filter(|n| n.tag_name().name() == "simpleChoice") {
                    let mid = sc.attribute("identifier").unwrap_or_default().to_string();
                    let aid = self.get_or_generate_answer_id(Some(&mid));
                    let mut ans = Map::new();
                    ans.insert(
                        "weight".into(),
                        json!(if ct == "multiple_dropdowns_question" { 0 } else { 100 }),
                    );
                    ans.insert("id".into(), json!(aid));
                    ans.insert("text".into(), json!(collect_text(sc).trim()));
                    if let Some(ref b) = bid {
                        ans.insert("blank_id".into(), json!(b));
                    }
                    let idx = answers.len();
                    idx_map.insert(mid, idx);
                    answers.push(ans);
                }
            }
            if ct == "multiple_dropdowns_question" {
                for r_if in self
                    .root
                    .descendants()
                    .filter(|n| matches!(n.tag_name().name(), "responseIf" | "responseElseIf"))
                {
                    let has_sum = r_if.descendants().any(|n| {
                        n.tag_name().name() == "setOutcomeValue"
                            && n.attribute("identifier") == Some("SCORE")
                            && has_descendant(n, "sum")
                    });
                    if !has_sum {
                        continue;
                    }
                    if let Some(bv) = r_if
                        .descendants()
                        .filter(|n| n.tag_name().name() == "match")
                        .find_map(|m| {
                            m.descendants().find(|b| {
                                b.tag_name().name() == "baseValue"
                                    && b.attribute("baseType") == Some("identifier")
                            })
                        })
                    {
                        let cid = collect_text(bv);
                        if let Some(&idx) = idx_map.get(cid.trim()) {
                            answers[idx].insert("weight".into(), json!(DEFAULT_CORRECT_WEIGHT));
                        }
                    }
                }
            }
        }

        for ans in answers.iter_mut() {
            ans.remove("migration_id");
        }
        self.question.insert(
            "answers".into(),
            Value::Array(answers.into_iter().map(Value::Object).collect()),
        );
        self.get_feedback();
    }

    fn render_inline_body(
        &mut self,
        node: Node<'a, 'a>,
        answers: &mut Vec<Map<String, Value>>,
        idx_map: &mut HashMap<(String, String), usize>,
    ) -> String {
        let mut out = String::new();
        for ch in node.children() {
            if ch.is_element() {
                let name = ch.tag_name().name();
                if name == "inlineChoiceInteraction" {
                    let rid = ch.attribute("responseIdentifier").unwrap_or_default().to_string();
                    for ic in ch
                        .descendants()
                        .filter(|n| n.tag_name().name() == "inlineChoice")
                    {
                        let cid = ic.attribute("identifier").unwrap_or_default().to_string();
                        let id = self.unique_id();
                        let mut ans = Map::new();
                        ans.insert("id".into(), json!(id));
                        ans.insert("text".into(), json!(collect_text(ic).trim()));
                        ans.insert("blank_id".into(), json!(rid));
                        let idx = answers.len();
                        idx_map.insert((rid.clone(), cid), idx);
                        answers.push(ans);
                    }
                    out.push_str(&format!("[{rid}]"));
                } else if is_allowed_inline_html_tag(name) {
                    out.push('<');
                    out.push_str(name);
                    for attr in ch.attributes() {
                        out.push_str(&format!(
                            " {}=\"{}\"",
                            attr.name(),
                            canvas_web_core::redirect::html_escape(attr.value())
                        ));
                    }
                    out.push('>');
                    out.push_str(&self.render_inline_body(ch, answers, idx_map));
                    out.push_str(&format!("</{name}>"));
                } else {
                    out.push_str(&self.render_inline_body(ch, answers, idx_map));
                }
            } else if let Some(t) = ch.text() {
                let cleaned = t.replace("]]>", "").replace("<div></div>", "");
                out.push_str(&canvas_web_core::redirect::html_escape(&cleaned));
            }
        }
        out
    }

    fn parse_numeric(&mut self) {
        self.question
            .insert("question_type".into(), json!("numerical_question"));
        let mut answers: Vec<Map<String, Value>> = Vec::new();

        // Standard QTI gte/lte/equal
        let gte = self
            .root
            .descendants()
            .filter(|n| n.tag_name().name() == "responseCondition")
            .find_map(|c| {
                c.descendants()
                    .filter(|n| n.tag_name().name() == "gte")
                    .find_map(|g| find_descendant(g, "baseValue"))
            });
        let lte = self
            .root
            .descendants()
            .filter(|n| n.tag_name().name() == "responseCondition")
            .find_map(|c| {
                c.descendants()
                    .filter(|n| n.tag_name().name() == "lte")
                    .find_map(|g| find_descendant(g, "baseValue"))
            });
        if let (Some(g), Some(l)) = (gte, lte) {
            let id = self.unique_id();
            let mut ans = Map::new();
            ans.insert("weight".into(), json!(100));
            ans.insert("comments".into(), json!(""));
            ans.insert("id".into(), json!(id));
            ans.insert("start".into(), json!(ruby_to_f(&collect_text(g))));
            ans.insert("end".into(), json!(ruby_to_f(&collect_text(l))));
            ans.insert("numerical_answer_type".into(), json!("range_answer"));
            answers.push(ans);
        } else if let Some(eq) = self
            .root
            .descendants()
            .filter(|n| n.tag_name().name() == "responseCondition")
            .find_map(|c| {
                c.descendants()
                    .filter(|n| n.tag_name().name() == "equal")
                    .find_map(|g| find_descendant(g, "baseValue"))
            })
        {
            let id = self.unique_id();
            let mut ans = Map::new();
            ans.insert("weight".into(), json!(100));
            ans.insert("comments".into(), json!(""));
            ans.insert("id".into(), json!(id));
            ans.insert("exact".into(), json!(ruby_to_f(&collect_text(eq))));
            ans.insert("numerical_answer_type".into(), json!("exact_answer"));
            answers.push(ans);
        }

        // Canvas numerical answers
        for r_if in self
            .root
            .descendants()
            .filter(|n| matches!(n.tag_name().name(), "responseIf" | "responseElseIf"))
        {
            let bv = find_descendant(r_if, "baseValue");
            let aid = self.get_or_generate_answer_id(bv.and_then(|b| b.attribute("identifier")));
            let mut ans = Map::new();
            ans.insert("weight".into(), json!(100));
            ans.insert("text".into(), json!("answer_text"));
            ans.insert("id".into(), json!(aid));
            if let Some(fid) = self.get_feedback_id(r_if) {
                ans.insert("feedback_id".into(), json!(fid));
            }

            if let Some(or_node) = find_descendant(r_if, "or") {
                let Some(exact_node) = or_node
                    .descendants()
                    .filter(|n| n.tag_name().name() == "stringMatch")
                    .find_map(|sm| find_descendant(sm, "baseValue"))
                else {
                    continue;
                };
                let exact_str = collect_text(exact_node).trim().to_string();
                let lower_node = or_node
                    .descendants()
                    .filter(|n| n.tag_name().name() == "and")
                    .find_map(|a| {
                        a.descendants()
                            .filter(|c| c.tag_name().name() == "customOperator" && c.attribute("class") == Some("vargt"))
                            .find_map(|c| find_descendant(c, "baseValue"))
                    });
                let upper_node = or_node
                    .descendants()
                    .filter(|n| n.tag_name().name() == "and")
                    .find_map(|a| {
                        a.descendants()
                            .filter(|c| c.tag_name().name() == "customOperator" && c.attribute("class") == Some("varlte"))
                            .find_map(|c| find_descendant(c, "baseValue"))
                    });

                let mut is_precision = false;
                if let (Some(ln), Some(un)) = (lower_node, upper_node) {
                    let ls = collect_text(ln).trim().to_string();
                    let us = collect_text(un).trim().to_string();
                    let l_clean: String = ls.chars().filter(|c| *c != '0' && *c != '.').collect();
                    let u_clean: String = us.chars().filter(|c| *c != '0' && *c != '.').collect();
                    if l_clean.ends_with('5') && u_clean.ends_with('5') {
                        if let Some((prec, approx)) = detect_precision(&exact_str, &ls, &us) {
                            is_precision = true;
                            ans.insert("precision".into(), json!(prec));
                            ans.insert("approximate".into(), json!(approx));
                            ans.insert("numerical_answer_type".into(), json!("precision_answer"));
                        }
                    }
                }
                if !is_precision {
                    let exact_f = ruby_to_f(&exact_str);
                    ans.insert("numerical_answer_type".into(), json!("exact_answer"));
                    ans.insert("exact".into(), json!(exact_f));
                    if let Some(un) = upper_node {
                        let us = collect_text(un).trim().to_string();
                        let margin = decimal_sub(&us, &exact_str).unwrap_or_else(|| ruby_to_f(&us) - exact_f);
                        ans.insert("margin".into(), json!(margin));
                    }
                }
                answers.push(ans);
            } else if let Some(and_node) = find_descendant(r_if, "and") {
                ans.insert("numerical_answer_type".into(), json!("range_answer"));
                let lower = and_node
                    .descendants()
                    .filter(|c| c.tag_name().name() == "customOperator" && c.attribute("class") == Some("vargte"))
                    .find_map(|c| find_descendant(c, "baseValue"));
                let upper = and_node
                    .descendants()
                    .filter(|c| c.tag_name().name() == "customOperator" && c.attribute("class") == Some("varlte"))
                    .find_map(|c| find_descendant(c, "baseValue"));
                if let Some(l) = lower {
                    ans.insert("start".into(), json!(ruby_to_f(&collect_text(l))));
                }
                if let Some(u) = upper {
                    ans.insert("end".into(), json!(ruby_to_f(&collect_text(u))));
                }
                if lower.is_some() || upper.is_some() {
                    answers.push(ans);
                }
            }
        }

        self.attach_feedback_values(&mut answers);
        self.question.insert(
            "answers".into(),
            Value::Array(answers.into_iter().map(Value::Object).collect()),
        );
        self.get_feedback();
    }

    fn parse_associate(&mut self) {
        self.question
            .entry("question_type".to_string())
            .or_insert_with(|| json!("matching_question"));
        let mut answers: Vec<Map<String, Value>> = Vec::new();
        let mut matches: Vec<Map<String, Value>> = Vec::new();
        let ct = self.custom_type.clone().unwrap_or_default();

        if has_descendant(self.root, "associateInteraction") {
            let mut match_map: HashMap<String, u32> = HashMap::new();
            for ai in self
                .root
                .descendants()
                .filter(|n| n.tag_name().name() == "associateInteraction")
            {
                for m in ai
                    .descendants()
                    .filter(|n| n.tag_name().name() == "simpleAssociableChoice")
                {
                    let (txt, html) = self.detect(m);
                    let existing = matches.iter().find(|om| {
                        om.get("text").and_then(Value::as_str).unwrap_or("").trim() == txt.trim()
                            && om.get("html").and_then(Value::as_str).unwrap_or("").trim()
                                == html.as_deref().unwrap_or("").trim()
                    });
                    let ident = m.attribute("identifier").unwrap_or_default().to_string();
                    if let Some(om) = existing {
                        let mid = om["match_id"].as_u64().unwrap() as u32;
                        match_map.insert(ident, mid);
                    } else {
                        let mid = self.unique_id();
                        let mut mo = Map::new();
                        mo.insert("text".into(), json!(txt));
                        if let Some(h) = html {
                            mo.insert("html".into(), json!(h));
                        }
                        mo.insert("match_id".into(), json!(mid));
                        match_map.insert(txt, mid);
                        match_map.insert(ident, mid);
                        matches.push(mo);
                    }
                }
            }
            if let Some(pair_node) = self.root.descendants().find(|n| {
                n.tag_name().name() == "responseDeclaration"
                    && n.attribute("baseType") == Some("pair")
                    && n.attribute("cardinality") == Some("multiple")
            }) {
                for cr in pair_node
                    .descendants()
                    .filter(|n| n.tag_name().name() == "correctResponse")
                {
                    for val in cr.children().filter(|c| c.tag_name().name() == "value") {
                        let text = collect_text(val);
                        let mut parts = text.split_whitespace();
                        if let (Some(m_tok), Some(a_tok)) = (parts.next(), parts.next()) {
                            let m_id = match_map.get(m_tok).copied();
                            let a_id = match_map.get(a_tok).copied();
                            if let (Some(mid), Some(aid)) = (m_id, a_id) {
                                if let Some(pos) = matches
                                    .iter()
                                    .position(|m| m.get("match_id").and_then(Value::as_u64) == Some(aid as u64))
                                {
                                    let mut ans = matches.remove(pos);
                                    ans.insert("match_id".into(), json!(mid));
                                    answers.push(ans);
                                }
                            }
                        }
                    }
                }
            } else {
                for ai in self
                    .root
                    .descendants()
                    .filter(|n| n.tag_name().name() == "associateInteraction")
                {
                    let mut ans = Map::new();
                    if let Some(p) = find_descendant(ai, "prompt") {
                        let (txt, html) = self.detect(p);
                        ans.insert("text".into(), json!(txt));
                        if let Some(h) = html {
                            ans.insert("html".into(), json!(h));
                        }
                    }
                    let id = self.unique_id();
                    ans.insert("id".into(), json!(id));
                    ans.insert("comments".into(), json!(""));
                    if let Some(opt) = ai.descendants().find(|n| {
                        n.tag_name().name() == "simpleAssociableChoice"
                            && n.attribute("identifier")
                                .is_some_and(|s| s.starts_with("MATCH"))
                    }) {
                        if let Some(&mid) = match_map.get(collect_text(opt).trim()) {
                            ans.insert("match_id".into(), json!(mid));
                        }
                    } else if let Some(rid) = ai.attribute("responseIdentifier") {
                        for m in self.root.descendants().filter(|n| n.tag_name().name() == "match") {
                            let has_var = m.children().any(|c| {
                                c.tag_name().name() == "variable" && c.attribute("identifier") == Some(rid)
                            });
                            if !has_var {
                                continue;
                            }
                            if let Some(parent) = m.parent() {
                                if matches!(parent.tag_name().name(), "responseIf" | "responseElseIf")
                                    && parent.descendants().any(|s| {
                                        s.tag_name().name() == "setOutcomeValue"
                                            && s.attribute("identifier")
                                                .is_some_and(|id| id.ends_with("_CORRECT"))
                                    })
                                {
                                    if let Some(bv) = find_descendant(m, "baseValue") {
                                        if let Some(&mid) = match_map.get(collect_text(bv).trim()) {
                                            ans.insert("match_id".into(), json!(mid));
                                            break;
                                        }
                                    }
                                }
                            }
                        }
                    }
                    answers.push(ans);
                }
                let long_matches: Vec<String> = self
                    .root
                    .descendants()
                    .filter(|n| n.tag_name().name() == "instructureMetadata")
                    .flat_map(|m| m.descendants().filter(|c| c.tag_name().name() == "matchingMatch"))
                    .map(|n| collapse_ws(collect_text(n).trim()))
                    .collect();
                for (i, m) in matches.iter_mut().enumerate() {
                    if let Some(lm) = long_matches.get(i) {
                        m.insert("text".into(), json!(lm));
                    }
                }
                if !long_matches.is_empty() && long_matches.len() != matches.len() {
                    self.question.insert(
                        "qti_warning".into(),
                        json!("The matching options for this question may have been incorrectly imported."),
                    );
                }
            }
        } else if let Some(mi) = find_descendant(self.root, "matchInteraction") {
            let sets: Vec<_> = mi
                .descendants()
                .filter(|n| n.tag_name().name() == "simpleMatchSet")
                .collect();
            let mut ans_map: HashMap<String, usize> = HashMap::new();
            let mut match_map: HashMap<String, u32> = HashMap::new();
            if let Some(&first_set) = sets.first() {
                for node in first_set
                    .descendants()
                    .filter(|n| n.tag_name().name() == "simpleAssociableChoice")
                {
                    let (txt, html) = self.detect(node);
                    let id = self.unique_id();
                    let mut ans = Map::new();
                    ans.insert("text".into(), json!(txt));
                    if let Some(h) = html {
                        ans.insert("html".into(), json!(h));
                    }
                    ans.insert("id".into(), json!(id));
                    let idx = answers.len();
                    if let Some(ident) = node.attribute("identifier") {
                        ans_map.insert(ident.to_string(), idx);
                    }
                    answers.push(ans);
                }
            }
            if let Some(&last_set) = sets.last() {
                for node in last_set
                    .descendants()
                    .filter(|n| n.tag_name().name() == "simpleAssociableChoice")
                {
                    let mid = self.unique_id();
                    let mut m = Map::new();
                    m.insert("text".into(), json!(collect_text(node).trim()));
                    m.insert("match_id".into(), json!(mid));
                    if let Some(ident) = node.attribute("identifier") {
                        match_map.insert(ident.to_string(), mid);
                    }
                    matches.push(m);
                }
            }
            for cr in self
                .root
                .descendants()
                .filter(|n| n.tag_name().name() == "correctResponse")
            {
                for val in cr.children().filter(|c| c.tag_name().name() == "value") {
                    let t = collect_text(val);
                    let mut parts = t.split_whitespace();
                    if let (Some(aid), Some(mid)) = (parts.next(), parts.next()) {
                        if let (Some(&aidx), Some(&m_id)) = (ans_map.get(aid), match_map.get(mid)) {
                            answers[aidx].insert("match_id".into(), json!(m_id));
                        }
                    }
                }
            }
        } else if ct == "canvas_matching" {
            let mut match_map: HashMap<String, i64> = HashMap::new();
            if let Some(first_ci) = find_descendant(self.root, "choiceInteraction") {
                for sc in first_ci
                    .descendants()
                    .filter(|n| n.tag_name().name() == "simpleChoice")
                {
                    let ident = sc.attribute("identifier").unwrap_or_default();
                    let digits: String = ident.chars().skip_while(|c| !c.is_ascii_digit()).take_while(|c| c.is_ascii_digit()).collect();
                    let mid = if !digits.is_empty() {
                        digits.parse::<i64>().unwrap_or_else(|_| self.unique_id() as i64)
                    } else {
                        self.unique_id() as i64
                    };
                    let mut m = Map::new();
                    m.insert("match_id".into(), json!(mid));
                    m.insert("text".into(), json!(collect_text(sc).trim()));
                    match_map.insert(ident.to_string(), mid);
                    matches.push(m);
                }
            }
            let mut ans_map: HashMap<String, usize> = HashMap::new();
            for ci in self
                .root
                .descendants()
                .filter(|n| n.tag_name().name() == "choiceInteraction")
            {
                let mut ans = Map::new();
                if let Some(p) = find_descendant(ci, "prompt") {
                    let (txt, html) = self.detect(p);
                    ans.insert("text".into(), json!(txt));
                    if let Some(h) = html {
                        ans.insert("html".into(), json!(h));
                    }
                }
                let rid = ci.attribute("responseIdentifier");
                let aid = self.get_or_generate_answer_id(rid);
                ans.insert("id".into(), json!(aid));
                let idx = answers.len();
                if let Some(r) = rid {
                    ans_map.insert(r.to_string(), idx);
                }
                answers.push(ans);
            }
            for r_if in self
                .root
                .descendants()
                .filter(|n| matches!(n.tag_name().name(), "responseIf" | "responseElseIf"))
            {
                let Some(m) = find_descendant(r_if, "match") else {
                    continue;
                };
                let Some(aid) = find_descendant(m, "variable").and_then(|v| v.attribute("identifier")) else {
                    continue;
                };
                let Some(&idx) = ans_map.get(aid) else {
                    continue;
                };
                if let Some(fid) = self.get_feedback_id(r_if) {
                    answers[idx].insert("feedback_id".into(), json!(fid));
                }
                let has_sum = r_if.descendants().any(|n| {
                    n.tag_name().name() == "setOutcomeValue"
                        && n.attribute("identifier") == Some("SCORE")
                        && has_descendant(n, "sum")
                });
                if has_sum {
                    if let Some(bv) = m.descendants().find(|b| {
                        b.tag_name().name() == "baseValue" && b.attribute("baseType") == Some("identifier")
                    }) {
                        let mmid = collect_text(bv);
                        if let Some(&mid) = match_map.get(mmid.trim()) {
                            answers[idx].insert("match_id".into(), json!(mid));
                        }
                    }
                }
            }
            self.attach_feedback_values(&mut answers);
        } else if ct == "respondus_matching" {
            for ci in self
                .root
                .descendants()
                .filter(|n| n.tag_name().name() == "choiceInteraction")
            {
                let mut ans = Map::new();
                if let Some(p) = find_descendant(ci, "prompt") {
                    let (txt, html) = self.detect(p);
                    ans.insert("text".into(), json!(txt));
                    if let Some(h) = html {
                        ans.insert("html".into(), json!(h));
                    }
                }
                let id = self.unique_id();
                ans.insert("id".into(), json!(id));
                if let Some(rid) = ci.attribute("responseIdentifier") {
                    ans.insert("migration_id".into(), json!(rid));
                }
                ans.insert("comments".into(), json!(""));
                answers.push(ans);
            }
            for ans in answers.iter_mut() {
                let Some(rid) = ans.get("migration_id").and_then(Value::as_str).map(str::to_string) else {
                    continue;
                };
                for r_if in self
                    .root
                    .descendants()
                    .filter(|n| matches!(n.tag_name().name(), "responseIf" | "responseElseIf"))
                {
                    let var_ok = r_if.descendants().any(|m| {
                        m.tag_name().name() == "match"
                            && m.descendants().any(|v| {
                                v.tag_name().name() == "variable"
                                    && v.attribute("identifier") == Some(&rid)
                            })
                    });
                    let corr_ok = r_if.descendants().any(|s| {
                        s.tag_name().name() == "setOutcomeValue"
                            && s.attribute("identifier")
                                .is_some_and(|i| i.ends_with("_CORRECT"))
                    });
                    if !var_ok || !corr_ok {
                        continue;
                    }
                    if let Some(bv) = r_if
                        .descendants()
                        .filter(|m| m.tag_name().name() == "match")
                        .find_map(|m| find_descendant(m, "baseValue"))
                    {
                        let cid = collect_text(bv).trim().to_string();
                        if let Some(sc) = self.root.descendants().find(|n| {
                            n.tag_name().name() == "simpleChoice"
                                && n.attribute("identifier") == Some(&cid)
                        }) {
                            let text_node = find_descendant(sc, "p")
                                .or_else(|| find_descendant(sc, "div"))
                                .unwrap_or(sc);
                            let mid = self.unique_id();
                            let mut m = Map::new();
                            m.insert("text".into(), json!(clear_html(&collect_text(text_node))));
                            m.insert("match_id".into(), json!(mid));
                            matches.push(m);
                            ans.insert("match_id".into(), json!(mid));
                            ans.remove("migration_id");
                            break;
                        }
                    }
                }
            }
            let mut seen_texts: HashSet<String> = matches
                .iter()
                .filter_map(|m| m.get("text").and_then(Value::as_str).map(str::to_string))
                .collect();
            for sc in self
                .root
                .descendants()
                .filter(|n| n.tag_name().name() == "simpleChoice")
            {
                for el in sc
                    .descendants()
                    .filter(|n| matches!(n.tag_name().name(), "p" | "div"))
                {
                    let t = clear_html(&collect_text(el));
                    if seen_texts.insert(t.clone()) {
                        let mid = self.unique_id();
                        let mut m = Map::new();
                        m.insert("text".into(), json!(t));
                        m.insert("match_id".into(), json!(mid));
                        matches.push(m);
                    }
                }
            }
        } else {
            // RESPONSE_BLOCK / RIGHT_MATCH_BLOCK
            if let Some(rmb) = self.root.descendants().find(|n| {
                n.tag_name().name() == "div" && n.attribute("class") == Some("RIGHT_MATCH_BLOCK")
            }) {
                for d in rmb.descendants().filter(|n| n.tag_name().name() == "div" && *n != rmb) {
                    let mid = self.unique_id();
                    let mut m = Map::new();
                    m.insert("text".into(), json!(clear_html(collect_text(d).trim())));
                    m.insert("match_id".into(), json!(mid));
                    matches.push(m);
                }
            }
            if let Some(rb) = self.root.descendants().find(|n| {
                n.tag_name().name() == "div" && n.attribute("class") == Some("RESPONSE_BLOCK")
            }) {
                for (i, d) in rb
                    .descendants()
                    .filter(|n| n.tag_name().name() == "div" && *n != rb)
                    .enumerate()
                {
                    let (txt, html) = self.detect(d);
                    let id = self.unique_id();
                    let mut ans = Map::new();
                    ans.insert("text".into(), json!(txt));
                    if let Some(h) = html {
                        ans.insert("html".into(), json!(h));
                    }
                    ans.insert("id".into(), json!(id));
                    ans.insert("comments".into(), json!(""));
                    if let Some(m) = matches.get(i) {
                        if let Some(mid) = m.get("match_id") {
                            ans.insert("match_id".into(), mid.clone());
                        }
                    }
                    answers.push(ans);
                }
            }
        }

        // ensure_correct_format
        for ans in answers.iter_mut() {
            if let Some(t) = ans.get("text").and_then(Value::as_str).filter(|s| !s.is_empty()) {
                ans.insert("left".into(), json!(t));
            }
            if let Some(h) = ans.get("html").and_then(Value::as_str).filter(|s| !s.is_empty()) {
                ans.insert("left_html".into(), json!(h));
            }
            if let Some(mid) = ans.get("match_id").cloned() {
                if let Some(m) = matches.iter().find(|m| m.get("match_id") == Some(&mid)) {
                    if let Some(rt) = m.get("text").and_then(Value::as_str) {
                        ans.insert("right".into(), json!(unescape_html_entities(rt)));
                    }
                }
            }
        }

        self.question.insert(
            "matches".into(),
            Value::Array(matches.into_iter().map(Value::Object).collect()),
        );
        self.question.insert(
            "answers".into(),
            Value::Array(answers.into_iter().map(Value::Object).collect()),
        );
        self.get_feedback();
    }

    fn parse_order(&mut self) {
        self.question
            .insert("question_type".into(), json!("matching_question"));
        let mut matches: Vec<Map<String, Value>> = Vec::new();
        let mut match_map: HashMap<String, u32> = HashMap::new();
        if let Some(oi) = find_descendant(self.root, "orderInteraction") {
            for sc in oi.descendants().filter(|n| n.tag_name().name() == "simpleChoice") {
                let mid = self.unique_id();
                let mut m = Map::new();
                m.insert("text".into(), json!(clear_html(collect_text(sc).trim())));
                m.insert("match_id".into(), json!(mid));
                if let Some(ident) = sc.attribute("identifier") {
                    match_map.insert(ident.to_string(), mid);
                }
                matches.push(m);
            }
        }
        let mut answers: Vec<Map<String, Value>> = Vec::new();
        if let Some(cr) = find_descendant(self.root, "correctResponse") {
            for (i, val) in cr
                .children()
                .filter(|c| c.tag_name().name() == "value")
                .enumerate()
            {
                let id = self.unique_id();
                let mut ans = Map::new();
                ans.insert("text".into(), json!((i + 1).to_string()));
                ans.insert("id".into(), json!(id));
                ans.insert("comments".into(), json!(""));
                if let Some(&mid) = match_map.get(collect_text(val).trim()) {
                    ans.insert("match_id".into(), json!(mid));
                }
                answers.push(ans);
            }
        } else {
            for (i, mem) in self
                .root
                .descendants()
                .filter(|n| n.tag_name().name() == "responseCondition")
                .flat_map(|c| c.descendants().filter(|m| m.tag_name().name() == "member"))
                .enumerate()
            {
                let id = self.unique_id();
                let mut ans = Map::new();
                ans.insert("text".into(), json!((i + 1).to_string()));
                ans.insert("id".into(), json!(id));
                ans.insert("comments".into(), json!(""));
                if let Some(bv) = find_descendant(mem, "baseValue") {
                    if let Some(&mid) = match_map.get(collect_text(bv).trim()) {
                        ans.insert("match_id".into(), json!(mid));
                    }
                }
                answers.push(ans);
            }
        }
        self.question.insert(
            "matches".into(),
            Value::Array(matches.into_iter().map(Value::Object).collect()),
        );
        self.question.insert(
            "answers".into(),
            Value::Array(answers.into_iter().map(Value::Object).collect()),
        );
        self.get_feedback();
    }

    fn parse_calculated(&mut self) {
        self.question
            .insert("question_type".into(), json!("calculated_question"));
        self.question.insert("variables".into(), json!([]));
        let calc = find_descendant(self.root, "calculated");
        if let Some(c) = calc {
            if let Some(f) = find_descendant(c, "formula") {
                self.question.insert(
                    "imported_formula".into(),
                    json!(super::html::pct_unescape(&collect_text(f))),
                );
            }
            let prop = |name: &str| -> Option<String> {
                find_descendant(c, name).map(|n| collect_text(n))
            };
            if let Some(tol) = prop("answer_tolerance") {
                if !tol.chars().any(|ch| !ch.is_ascii_digit() && ch != '.') {
                    self.question.insert("answer_tolerance".into(), json!(ruby_to_f(&tol)));
                } else {
                    self.question.insert("answer_tolerance".into(), json!(tol));
                }
            }
            if let Some(v) = prop("unit_points_percent") {
                self.question.insert("unit_points_percent".into(), json!(ruby_to_f(&v)));
            }
            if let Some(v) = prop("unit_value") {
                self.question.insert("unit_value".into(), json!(v));
            }
            if let Some(v) = prop("unit_required") {
                self.question.insert("unit_required".into(), json!(v == "true"));
            }
            if let Some(v) = prop("unit_case_sensitive") {
                self.question.insert("unit_case_sensitive".into(), json!(v == "true"));
            }
            if let Some(v) = prop("partial_credit_points_percent") {
                self.question
                    .insert("partial_credit_points_percent".into(), json!(ruby_to_f(&v)));
            }
            if let Some(v) = prop("partial_credit_tolerance") {
                self.question
                    .insert("partial_credit_tolerance".into(), json!(ruby_to_f(&v)));
            }

            let mut vars = Vec::new();
            if let Some(vars_node) = find_descendant(c, "vars") {
                for v in vars_node.descendants().filter(|n| n.tag_name().name() == "var") {
                    let mut vo = Map::new();
                    vo.insert(
                        "name".into(),
                        v.attribute("name").map(|s| json!(s)).unwrap_or(Value::Null),
                    );
                    vo.insert(
                        "scale".into(),
                        json!(v.attribute("scale").map(ruby_to_i).unwrap_or(0)),
                    );
                    if let Some(mn) = find_descendant(v, "min") {
                        vo.insert("min".into(), json!(ruby_to_f(&collect_text(mn))));
                    }
                    if let Some(mx) = find_descendant(v, "max") {
                        vo.insert("max".into(), json!(ruby_to_f(&collect_text(mx))));
                    }
                    vars.push(Value::Object(vo));
                }
            }
            self.question.insert("variables".into(), Value::Array(vars));

            let mut answers = Vec::new();
            if let Some(vss) = find_descendant(c, "var_sets") {
                for vs in vss.descendants().filter(|n| n.tag_name().name() == "var_set") {
                    let mut set = Map::new();
                    set.insert("weight".into(), json!(100));
                    let id_val = match vs.attribute("ident") {
                        Some(s) if !s.is_empty() => json!(s),
                        _ => json!(self.unique_id()),
                    };
                    set.insert("id".into(), id_val);
                    if let Some(a) = find_descendant(vs, "answer") {
                        set.insert("answer".into(), json!(ruby_to_f(&collect_text(a))));
                    }
                    let mut svars = Vec::new();
                    for v in vs.descendants().filter(|n| n.tag_name().name() == "var") {
                        svars.push(json!({
                            "name": v.attribute("name"),
                            "value": ruby_to_f(&collect_text(v))
                        }));
                    }
                    set.insert("variables".into(), Value::Array(svars));
                    answers.push(Value::Object(set));
                }
            }
            self.question.insert("answers".into(), Value::Array(answers));
        }

        let mut formulas = Vec::new();
        if let Some(fnodes) = find_descendant(self.root, "formulas") {
            self.question.insert(
                "formula_decimal_places".into(),
                json!(fnodes.attribute("decimal_places").map(ruby_to_i).unwrap_or(0)),
            );
            for f in fnodes.descendants().filter(|n| n.tag_name().name() == "formula") {
                formulas.push(json!({"formula": collect_text(f)}));
            }
        }
        if formulas.is_empty() {
            if let Some(imp) = self.question.get("imported_formula").and_then(Value::as_str) {
                formulas.push(json!({"formula": imp}));
            }
        }
        self.question.insert("formulas".into(), Value::Array(formulas));

        if !self.question.contains_key("answer_tolerance") {
            if let Some(tol) = find_descendant(self.root, "instructureMetadata")
                .and_then(|m| inst_field(m, "formula_tolerance"))
            {
                self.question.insert("answer_tolerance".into(), json!(tol));
            }
        }
        if !self.question.contains_key("formula_decimal_places") {
            if let Some(prec) = find_descendant(self.root, "instructureMetadata")
                .and_then(|m| inst_field(m, "formula_precision"))
            {
                self.question
                    .insert("formula_decimal_places".into(), json!(ruby_to_i(prec)));
            }
        }
        self.get_feedback();
    }
}

fn decimal_sub(a: &str, b: &str) -> Option<f64> {
    let parse_scaled = |s: &str| -> Option<(i128, u32)> {
        let s = s.trim();
        let neg = s.starts_with('-');
        let s = s.trim_start_matches(['-', '+']);
        let (int_p, frac_p) = s.split_once('.').unwrap_or((s, ""));
        let scale = frac_p.len() as u32;
        let combined = format!("{int_p}{frac_p}");
        let n = combined.parse::<i128>().ok()?;
        Some((if neg { -n } else { n }, scale))
    };
    let (ai, ascale) = parse_scaled(a)?;
    let (bi, bscale) = parse_scaled(b)?;
    let scale = ascale.max(bscale);
    let a_norm = ai * 10i128.pow(scale - ascale);
    let b_norm = bi * 10i128.pow(scale - bscale);
    let diff = a_norm - b_norm;
    Some(diff as f64 / 10f64.powi(scale as i32))
}

fn detect_precision(exact: &str, lower: &str, upper: &str) -> Option<(i64, f64)> {
    let parse_scaled = |s: &str| -> Option<(i128, i32)> {
        let s = s.trim();
        let neg = s.starts_with('-');
        let s = s.trim_start_matches(['-', '+']);
        let (int_p, frac_p) = s.split_once('.').unwrap_or((s, ""));
        let scale = frac_p.len() as i32;
        let combined = format!("{int_p}{frac_p}");
        let n = combined.parse::<i128>().ok()?;
        Some((if neg { -n } else { n }, scale))
    };
    let (ei, es) = parse_scaled(exact)?;
    let (li, ls) = parse_scaled(lower)?;
    let (ui, us) = parse_scaled(upper)?;
    let scale = es.max(ls).max(us);
    let e = ei * 10i128.pow((scale - es) as u32);
    let l = li * 10i128.pow((scale - ls) as u32);
    let u = ui * 10i128.pow((scale - us) as u32);
    if (e - l) != (u - e) || u <= l {
        return None;
    }
    let span = (u - l).abs();
    // Check if span is a power of 10
    let mut s = span;
    let mut pow10 = 0i32;
    while s > 1 && s % 10 == 0 {
        s /= 10;
        pow10 += 1;
    }
    if s != 1 {
        return None;
    }
    let span_exp = pow10 - scale + 1;
    // Exact exponent (BigDecimal#exponent: number of digits before decimal point for |x|>=1, etc.)
    let e_abs = e.abs();
    if e_abs == 0 {
        return None;
    }
    let e_digits = e_abs.to_string().len() as i32;
    let exact_exp = e_digits - scale;
    let prec = (exact_exp - span_exp + 1) as i64;
    Some((prec, ruby_to_f(exact)))
}

pub fn convert_item_xml(xml: &str, opts: &ItemOpts) -> Value {
    let healed_buf: String;
    let effective_xml: &str;
    let doc = match parse_xml(xml) {
        Ok(d) => {
            effective_xml = xml;
            d
        }
        Err(first_err) => {
            healed_buf = heal_unclosed_xml(xml);
            match parse_xml(&healed_buf) {
                Ok(d) => {
                    effective_xml = &healed_buf;
                    d
                }
                Err(_) => {
                    return json!({
                        "answers": [],
                        "correct_comments": "",
                        "incorrect_comments": "",
                        "question_text": "",
                        "qti_error": format!("There was an error exporting an assessment question - {first_err}"),
                        "question_type": "Error",
                        "points_possible": 1
                    });
                }
            }
        }
    };
    let root = doc.root_element();
    let mut eff_opts = opts.clone();
    if eff_opts.interaction_type.is_none() {
        let (it, ct) = guess_type(root);
        eff_opts.interaction_type = it;
        if eff_opts.custom_type.is_none() {
            eff_opts.custom_type = ct;
        }
    }

    let mut conv = ItemConverter::new(effective_xml, root, &eff_opts);
    let item_node = if root.tag_name().name() == "assessmentItem" {
        Some(root)
    } else {
        find_descendant(root, "assessmentItem")
    };
    let qname = eff_opts
        .title
        .clone()
        .or_else(|| item_node.and_then(|n| n.attribute("title").map(str::to_string)));
    conv.question.insert(
        "question_name".into(),
        qname.map(|s| json!(s)).unwrap_or(Value::Null),
    );
    let mut mid = item_node
        .and_then(|n| n.attribute("identifier"))
        .map(|s| s.replace(':', "-").replace("identifier=", ""));
    if eff_opts.flavor.as_deref() == Some("d2l") {
        mid = item_node.and_then(|n| n.attribute("label").map(str::to_string));
    }
    let mid = mid.filter(|s| !s.is_empty());
    conv.question.insert(
        "migration_id".into(),
        mid.map(|s| json!(s)).unwrap_or(Value::Null),
    );

    let it_low = eff_opts
        .interaction_type
        .as_deref()
        .unwrap_or_default()
        .to_ascii_lowercase();
    let ct_low = eff_opts
        .custom_type
        .as_deref()
        .unwrap_or_default()
        .to_ascii_lowercase();

    let is_text_entry = ct_low == "text_entry_interaction";
    conv.parse_instructure_metadata();
    conv.extract_question_text(is_text_entry);

    let mig_type = conv.migration_type.clone();
    if let Some(ref mt) = mig_type {
        if UNSUPPORTED_TYPES.contains(&mt.as_str()) {
            conv.question.insert("question_type".into(), json!(mt));
            conv.question.insert("unsupported".into(), json!(true));
            conv.question
                .entry("points_possible".to_string())
                .or_insert_with(|| json!(1));
            return Value::Object(conv.question);
        }
        if matches!(mt.as_str(), "text_only_question" | "file_upload_question" | "Presentation Only")
        {
            if mt == "file_upload_question" {
                conv.get_feedback();
            }
            conv.question
                .entry("question_type".to_string())
                .or_insert_with(|| json!(mt));
            conv.question
                .entry("points_possible".to_string())
                .or_insert_with(|| json!(1));
            return Value::Object(conv.question);
        }
    }

    if it_low.contains("choiceinteraction")
        || it_low.contains("multiple_choice_question")
        || it_low.contains("multiple_answers_question")
        || it_low.contains("true_false_question")
        || it_low.contains("stupid_likert_scale_question")
    {
        if ct_low == "matching"
            || ct_low.contains("respondus_matching")
            || ct_low.contains("canvas_matching")
        {
            conv.parse_associate();
        } else {
            conv.parse_choice(it_low == "stupid_likert_scale_question");
        }
    } else if it_low.contains("associateinteraction")
        || it_low.contains("matching_question")
        || it_low.contains("matchinteraction")
    {
        conv.parse_associate();
    } else if it_low.contains("extendedtextinteraction")
        || it_low.contains("extendedtextentryinteraction")
        || it_low.contains("textinteraction")
        || it_low.contains("essay_question")
        || it_low.contains("short_answer_question")
    {
        if ct_low.contains("calculated") {
            conv.parse_calculated();
        } else if ct_low.contains("numeric") || ct_low.contains("numerical_question") {
            conv.parse_numeric();
        } else {
            conv.parse_extended_text();
        }
    } else if it_low.contains("orderinteraction") || it_low.contains("ordering_question") {
        conv.parse_order();
    } else if it_low.contains("fill_in_multiple_blanks_question")
        || it_low.contains("multiple_dropdowns_question")
        || it_low.contains("textentryinteraction")
    {
        conv.parse_fill_in_the_blank();
    } else {
        conv.question.insert(
            "qti_error".into(),
            json!("There was an error exporting an assessment question - No question type used when trying to parse a qti question"),
        );
        conv.question.insert("question_type".into(), json!("Error"));
    }

    conv.question
        .entry("points_possible".to_string())
        .or_insert_with(|| json!(1));
    Value::Object(conv.question)
}

/// Lenient recovery for real-world QTI XML with minor typos (e.g. `<p>Think harder/p>`
/// inside `<modalFeedback>` in the official IMS QTI 2.1 `adaptive.xml` fixture).
fn heal_unclosed_xml(xml: &str) -> String {
    let mut s = xml.to_string();
    for _ in 0..8 {
        let Err(err) = parse_xml(&s) else {
            return s;
        };
        let msg = err.to_string();
        // Pattern: "expected 'p' tag, not 'modalFeedback' at 238:2"
        let Some(rest) = msg.strip_prefix("expected '") else {
            break;
        };
        let Some((expected_tag, after)) = rest.split_once("' tag, not '") else {
            break;
        };
        let Some((actual_tag, after_tag)) = after.split_once('\'') else {
            break;
        };
        let line_no: Option<usize> = after_tag
            .split(" at ")
            .nth(1)
            .and_then(|pos| pos.split(':').next())
            .and_then(|l| l.parse().ok());
        let needle = format!("</{actual_tag}>");
        let replacement = format!("</{expected_tag}></{actual_tag}>");
        if let Some(target_line) = line_no {
            let mut offset = 0usize;
            for (idx, line) in s.split_inclusive('\n').enumerate() {
                if idx + 1 == target_line {
                    if let Some(rel) = line.find(&needle) {
                        let pos = offset + rel;
                        s.replace_range(pos..pos + needle.len(), &replacement);
                    }
                    break;
                }
                offset += line.len();
            }
        } else if let Some(pos) = s.find(&needle) {
            s.replace_range(pos..pos + needle.len(), &replacement);
        } else {
            break;
        }
    }
    s
}
