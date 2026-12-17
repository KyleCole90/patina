//! Moodle 2.x/3.x/4.x backup (`moodle_backup.xml`, `course/course.xml`,
//! `files.xml`, `questions.xml`, `sections/*`, `activities/*`) -> Canvas Common
//! Cartridge (`ArchiveContents`), matching `moodle2cc` gem v0.2.47
//! (`Moodle2::Extractor` + `Moodle2Converter::*` + `CanvasCC::*`).

use super::*;
use crate::cartridge::convert::ArchiveContents;
use canvas_web_core::file_store::md5_hex;
use indexmap::IndexMap;
use roxmltree::{Document, Node};
use std::collections::{BTreeMap, HashMap, HashSet};

// =========================================================================
// Unique ID State (matches `Moodle2Converter::Migrator` class vars)
// =========================================================================

struct IdGen {
    used: HashSet<String>,
    activity_map: HashMap<(ActivityKind, String), String>,
    seq: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum ActivityKind {
    Page,
    Wiki,
    Assignment,
    Folder,
    Forum,
    Book,
    BookChapter,
    Quiz,
    Choice,
    Feedback,
    Questionnaire,
    Section,
    Label,
    Glossary,
    ExternalUrl,
    Resource,
    Lti,
}

impl ActivityKind {
    fn suffix(self) -> Option<&'static str> {
        match self {
            Self::Page | Self::Wiki => Some("_page"),
            Self::Assignment => Some("_assignment"),
            Self::Folder => Some("_folder"),
            Self::Forum => Some("_discussion"),
            Self::Book => Some("_book_intro"),
            Self::BookChapter => Some("_chapter"),
            Self::Quiz => Some("_assessment"),
            Self::Choice => Some("_choice_assessment"),
            Self::Feedback => Some("_feedback_assessment"),
            Self::Questionnaire => Some("_questionnaire_assessment"),
            Self::Section => Some("_summary_page"),
            Self::Label | Self::Resource => None,
            Self::Glossary => Some("_glossary"),
            Self::ExternalUrl => Some("_external_url"),
            Self::Lti => Some("_lti"),
        }
    }

    fn content_type(self) -> &'static str {
        match self {
            Self::Page
            | Self::Wiki
            | Self::Folder
            | Self::Book
            | Self::BookChapter
            | Self::Section
            | Self::Glossary => "WikiPage",
            Self::Assignment => "Assignment",
            Self::Forum => "DiscussionTopic",
            Self::Quiz | Self::Choice | Self::Feedback | Self::Questionnaire => "Quiz",
            Self::Label => "ContextModuleSubHeader",
            Self::ExternalUrl => "ExternalUrl",
            Self::Resource => "Attachment",
            Self::Lti => "ContextExternalTool",
        }
    }
}

impl IdGen {
    fn new() -> Self {
        Self {
            used: HashSet::new(),
            activity_map: HashMap::new(),
            seq: 1,
        }
    }

    fn next_random(&mut self) -> String {
        let s = format!("m2{:032x}", self.seq);
        self.seq += 1;
        s
    }

    fn unique_for(&mut self, id: &str, suffix: &str) -> String {
        let base = format!("m2{}{suffix}", md5_hex(id.as_bytes()));
        self.dedup(base)
    }

    fn dedup(&mut self, base: String) -> String {
        let mut candidate = base.clone();
        let mut idx = 0usize;
        while self.used.contains(&candidate) {
            idx += 1;
            candidate = format!("{base}{idx}");
        }
        self.used.insert(candidate.clone());
        candidate
    }

    fn gen_activity(&mut self, kind: ActivityKind, id: &str) -> String {
        let suffix = kind.suffix().unwrap_or("");
        let uid = self.unique_for(id, suffix);
        self.activity_map.insert((kind, id.to_string()), uid.clone());
        uid
    }

    fn get_activity(&mut self, kind: ActivityKind, id: &str) -> String {
        if let Some(existing) = self.activity_map.get(&(kind, id.to_string())) {
            return existing.clone();
        }
        self.gen_activity(kind, id)
    }
}

// =========================================================================
// Moodle 2 Extracted Models
// =========================================================================

#[derive(Debug, Clone)]
struct M2File {
    id: String,
    content_hash: String,
    file_path: String,
    file_name: String,
    file_size: i64,
    reference: Option<String>,
    file_location: String,
}

#[derive(Debug, Clone)]
struct M2Section {
    id: String,
    name: String,
    summary: Option<String>,
    sequence: Vec<String>,
    visible: bool,
    activities: Vec<(ActivityKind, usize)>,
}

impl M2Section {
    fn has_summary(&self) -> bool {
        self.summary.as_deref().map(|s| !s.trim().is_empty()).unwrap_or(false)
    }
    fn is_empty(&self) -> bool {
        !(self.has_summary() || !self.activities.is_empty())
    }
}

#[derive(Debug, Clone)]
struct M2Page {
    id: String,
    module_id: String,
    name: String,
    content: String,
    visible: bool,
}

#[derive(Debug, Clone)]
struct M2WikiSubPage {
    id: String,
    title: String,
    content: String,
}

#[derive(Debug, Clone)]
struct M2Wiki {
    id: String,
    module_id: String,
    name: String,
    intro: String,
    first_page_title: String,
    visible: bool,
    pages: Vec<M2WikiSubPage>,
}

#[derive(Debug, Clone)]
struct M2Forum {
    id: String,
    module_id: String,
    name: String,
    ftype: String,
    intro: String,
    force_subscribe: bool,
    points_possible: Option<f64>,
    visible: bool,
}

#[derive(Debug, Clone)]
struct M2Assignment {
    id: String,
    module_id: String,
    name: String,
    intro: String,
    due_date: Option<i64>,
    cut_off_date: Option<i64>,
    allow_submissions_from_date: Option<i64>,
    grade: f64,
    online_text_submission: bool,
    file_submission: bool,
    external_tool_url: Option<String>,
    visible: bool,
}

#[derive(Debug, Clone)]
struct M2BookChapter {
    id: String,
    pagenum: i64,
    subchapter: bool,
    title: String,
    content: String,
    hidden: bool,
}

#[derive(Debug, Clone)]
struct M2Book {
    id: String,
    module_id: String,
    name: String,
    intro: String,
    visible: bool,
    chapters: Vec<M2BookChapter>,
}

#[derive(Debug, Clone)]
struct M2Folder {
    id: String,
    module_id: String,
    name: String,
    intro: String,
    visible: bool,
    file_ids: Vec<String>,
}

#[derive(Debug, Clone)]
struct M2GlossaryEntry {
    concept: String,
    definition: String,
}

#[derive(Debug, Clone)]
struct M2Glossary {
    id: String,
    module_id: String,
    name: String,
    visible: bool,
    entries: Vec<M2GlossaryEntry>,
}

#[derive(Debug, Clone)]
struct M2Label {
    id: String,
    module_id: String,
    name: String,
    intro: String,
    visible: bool,
}

impl M2Label {
    fn analyze(&self) -> (String, bool, bool) {
        let name_text = strip_html_text(&self.name).trim().to_string();
        let intro_text = strip_html_text(&self.intro).trim().to_string();
        let mut converted_title = name_text;
        let mut truncate = false;
        let mut convert_to_page: Option<bool> = None;
        let mut convert_to_header: Option<bool> = None;

        if converted_title == "Label"
            || converted_title.ends_with("...")
            || converted_title.is_empty()
        {
            if intro_text.chars().count() > MAX_TITLE_LENGTH {
                truncate = true;
                converted_title = intro_text.clone();
                convert_to_page = Some(true);
            } else if !intro_text.is_empty() {
                converted_title = intro_text.clone();
            } else {
                converted_title = "Untitled Page".to_string();
                convert_to_header = Some(false);
            }
        }

        if convert_to_page.is_none() {
            if (converted_title == intro_text && !truncate) || intro_text.is_empty() {
                convert_to_page = Some(html_has_rich_tags(&self.intro));
            } else if !intro_text.is_empty() {
                convert_to_page = Some(true);
            } else {
                convert_to_page = Some(false);
            }
        }

        let to_page = convert_to_page.unwrap_or(false);
        let to_header = convert_to_header.unwrap_or(!to_page);
        (converted_title, to_page, to_header)
    }
}

#[derive(Debug, Clone)]
struct M2ExternalUrl {
    id: String,
    module_id: String,
    name: String,
    external_url: String,
    visible: bool,
}

#[derive(Debug, Clone)]
struct M2Resource {
    id: String,
    module_id: String,
    name: String,
    visible: bool,
    file_ids: Vec<String>,
    file_content_hash: Option<String>,
}

#[derive(Debug, Clone)]
struct M2Lti {
    id: String,
    module_id: String,
    name: String,
    url: String,
    visible: bool,
}

#[derive(Debug, Clone)]
struct M2Answer {
    id: String,
    answer_text: String,
    fraction: Option<f64>,
    feedback: Option<String>,
    resp_ident: Option<String>,
}

#[derive(Debug, Clone)]
struct M2Match {
    id: String,
    question_text: String,
    question_text_format: i64,
    answer_text: String,
}

#[derive(Debug, Clone)]
struct M2Question {
    id: String,
    bank_entry_id: Option<String>,
    parent: Option<String>,
    name: String,
    question_text: String,
    question_text_format: i64,
    general_feedback: Option<String>,
    max_mark: Option<String>,
    qtype: String,
    norm_type: String,
    answers: Vec<M2Answer>,
    // Subclass fields
    single: bool,
    true_answer: Option<String>,
    false_answer: Option<String>,
    matches: Vec<M2Match>,
    tolerances: HashMap<String, String>,
    dataset_definitions: Vec<(String, String)>,
    var_sets: Vec<(String, IndexMap<String, String>)>,
    correct_answer_format: Option<String>,
    correct_answer_length: Option<String>,
    tolerance: Option<String>,
    embedded_refs: Vec<String>,
    embedded_questions: Vec<M2Question>,
    choose: Option<String>,
}

#[derive(Debug, Clone)]
struct M2QuestionCategory {
    id: String,
    name: String,
    parent: Option<String>,
    questions: Vec<M2Question>,
}

#[derive(Debug, Clone)]
struct M2QuizQuestionRef {
    question: Option<String>,
    bank_entry_id: Option<String>,
    grade: Option<String>,
}

#[derive(Debug, Clone)]
struct M2Quiz {
    id: String,
    module_id: String,
    name: String,
    intro: String,
    time_open: Option<i64>,
    time_close: Option<i64>,
    time_limit: Option<i64>,
    attempts_number: Option<i64>,
    grade_method: Option<i64>,
    password: Option<String>,
    subnet: Option<String>,
    shuffle_answers: bool,
    visible: bool,
    question_instances: Vec<M2QuizQuestionRef>,
}

#[derive(Debug, Clone)]
struct M2Choice {
    id: String,
    module_id: String,
    name: String,
    intro: String,
    time_open: Option<i64>,
    time_close: Option<i64>,
    completion_submit: i64,
    visible: bool,
    options: Vec<String>,
}

#[derive(Debug, Clone)]
struct M2FeedbackItem {
    id: String,
    name: String,
    label: String,
    typ: String,
    position: i64,
    presentation: String,
}

#[derive(Debug, Clone)]
struct M2Feedback {
    id: String,
    module_id: String,
    name: String,
    intro: String,
    time_open: Option<i64>,
    time_close: Option<i64>,
    multiple_submit: bool,
    visible: bool,
    items: Vec<M2FeedbackItem>,
}

#[derive(Debug, Clone)]
struct M2QuestionnaireQuestion {
    id: String,
    name: String,
    type_id: i64,
    position: i64,
    content: String,
    length: Option<i64>,
    precise: i64,
    deleted: bool,
    choices: Vec<(String, String)>,
}

#[derive(Debug, Clone)]
struct M2Questionnaire {
    id: String,
    module_id: String,
    name: String,
    intro: String,
    open_date: Option<i64>,
    close_date: Option<i64>,
    visible: bool,
    questions: Vec<M2QuestionnaireQuestion>,
}

struct M2Course {
    course_id: String,
    fullname: String,
    shortname: String,
    startdate: Option<i64>,
    show_grades: bool,
    grading_scales: HashMap<i64, Vec<String>>,
    sections: Vec<M2Section>,
    files: Vec<M2File>,
    missing_files: Vec<M2File>,
    pages: Vec<M2Page>,
    wikis: Vec<M2Wiki>,
    forums: Vec<M2Forum>,
    assignments: Vec<M2Assignment>,
    books: Vec<M2Book>,
    folders: Vec<M2Folder>,
    glossaries: Vec<M2Glossary>,
    labels: Vec<M2Label>,
    external_urls: Vec<M2ExternalUrl>,
    resources: Vec<M2Resource>,
    lti_links: Vec<M2Lti>,
    question_categories: Vec<M2QuestionCategory>,
    quizzes: Vec<M2Quiz>,
    choices: Vec<M2Choice>,
    feedbacks: Vec<M2Feedback>,
    questionnaires: Vec<M2Questionnaire>,
}

// =========================================================================
// Parsers
// =========================================================================

fn parse_visible(archive: &ArchiveContents, dir: &str) -> bool {
    let Some(xml) = archive.get_text(&format!("{dir}/module.xml")) else {
        return true;
    };
    let Ok(doc) = Document::parse(&xml) else {
        return true;
    };
    child_bool(doc.root_element(), "visible")
}

fn parse_inforef_files(archive: &ArchiveContents, dir: &str) -> Vec<String> {
    let Some(xml) = archive.get_text(&format!("{dir}/inforef.xml")) else {
        return Vec::new();
    };
    let Ok(doc) = Document::parse(&xml) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    if let Some(fref) = child_el(doc.root_element(), "fileref") {
        for f in fref.children().filter(|n| n.is_element() && n.tag_name().name() == "file") {
            if let Some(id) = child_text_non_null(f, "id") {
                out.push(id);
            }
        }
    }
    out
}

fn parse_fraction(s: Option<&str>) -> Option<f64> {
    let s = s?.trim();
    if s.is_empty() {
        return None;
    }
    if let Some((num, den)) = s.split_once('/') {
        let n: f64 = num.trim().parse().ok()?;
        let d: f64 = den.trim().parse().ok()?;
        if d != 0.0 {
            return Some(n / d);
        }
    }
    s.parse::<f64>().ok()
}

fn parse_m2_answers(node: Node<'_, '_>) -> Vec<M2Answer> {
    let mut out = Vec::new();
    for a in node.descendants().filter(|n| n.is_element() && n.tag_name().name() == "answer") {
        // Only direct children of <answers>
        if a.parent().map(|p| p.tag_name().name()) != Some("answers") {
            continue;
        }
        out.push(M2Answer {
            id: a.attribute("id").unwrap_or_default().to_string(),
            answer_text: child_text_non_null(a, "answertext").unwrap_or_default(),
            fraction: parse_fraction(child_text_non_null(a, "fraction").as_deref()),
            feedback: child_text_non_null(a, "feedback"),
            resp_ident: None,
        });
    }
    out
}

fn parse_m2_question(node: Node<'_, '_>, bank_entry_id: Option<String>) -> Option<M2Question> {
    let qtype = child_text_non_null(node, "qtype")?;
    let norm_type = match qtype.as_str() {
        "calculated" | "calculatedmulti" | "calculatedsimple" => "calculated",
        "match" | "ddmatch" => "match",
        "description" | "essay" | "random" | "shortanswer" | "multichoice" | "truefalse"
        | "numerical" | "multianswer" | "randomsamatch" => qtype.as_str(),
        _ => return None,
    }
    .to_string();

    let mut q = M2Question {
        id: node.attribute("id").unwrap_or_default().to_string(),
        bank_entry_id,
        parent: child_text_non_null(node, "parent"),
        name: child_text_non_null(node, "name").unwrap_or_default(),
        question_text: child_text_non_null(node, "questiontext").unwrap_or_default(),
        question_text_format: child_i64(node, "questiontextformat").unwrap_or(1),
        general_feedback: child_text_non_null(node, "generalfeedback"),
        max_mark: child_text_non_null(node, "maxmark"),
        qtype: qtype.clone(),
        norm_type: norm_type.clone(),
        answers: Vec::new(),
        single: true,
        true_answer: None,
        false_answer: None,
        matches: Vec::new(),
        tolerances: HashMap::new(),
        dataset_definitions: Vec::new(),
        var_sets: Vec::new(),
        correct_answer_format: None,
        correct_answer_length: None,
        tolerance: None,
        embedded_refs: Vec::new(),
        embedded_questions: Vec::new(),
        choose: None,
    };

    match norm_type.as_str() {
        "shortanswer" => {
            q.answers = parse_m2_answers(node);
        }
        "multichoice" => {
            q.answers = parse_m2_answers(node);
            q.single = child_el(node, "plugin_qtype_multichoice_question")
                .and_then(|p| child_el(p, "multichoice"))
                .map(|m| child_bool(m, "single"))
                .unwrap_or(true);
        }
        "truefalse" => {
            q.answers = parse_m2_answers(node);
            if let Some(tf) = child_el(node, "plugin_qtype_truefalse_question")
                .and_then(|p| child_el(p, "truefalse"))
            {
                q.true_answer = child_text_non_null(tf, "trueanswer");
                q.false_answer = child_text_non_null(tf, "falseanswer");
            }
        }
        "match" => {
            let tag = format!("plugin_qtype_{qtype}_question");
            if let Some(qn) = child_el(node, &tag) {
                if let Some(ms) = child_el(qn, "matches") {
                    for m in ms.children().filter(|n| n.is_element() && n.tag_name().name() == "match") {
                        q.matches.push(M2Match {
                            id: m.attribute("id").unwrap_or_default().to_string(),
                            question_text: child_text_non_null(m, "questiontext").unwrap_or_default(),
                            question_text_format: child_i64(m, "questiontextformat").unwrap_or(0),
                            answer_text: child_text_non_null(m, "answertext").unwrap_or_default(),
                        });
                    }
                }
            }
        }
        "numerical" => {
            let tag = format!("plugin_qtype_{qtype}_question");
            if let Some(qn) = child_el(node, &tag) {
                q.answers = parse_m2_answers(qn);
                if let Some(nrs) = child_el(qn, "numerical_records") {
                    for nr in nrs
                        .children()
                        .filter(|n| n.is_element() && n.tag_name().name() == "numerical_record")
                    {
                        if let (Some(aid), Some(tol)) = (
                            child_text_non_null(nr, "answer"),
                            child_text_non_null(nr, "tolerance"),
                        ) {
                            q.tolerances.insert(aid, tol);
                        }
                    }
                }
            }
        }
        "calculated" => {
            let tag = format!("plugin_qtype_{qtype}_question");
            if let Some(qn) = child_el(node, &tag) {
                q.answers = parse_m2_answers(qn);
                if q.answers.len() > 1 && q.qtype == "calculatedmulti" {
                    if let Some(correct) = q
                        .answers
                        .iter()
                        .find(|a| a.fraction.is_some_and(|f| (f - 1.0).abs() < 1e-9))
                        .cloned()
                    {
                        q.answers = vec![correct];
                    }
                }
                for ds in qn
                    .descendants()
                    .filter(|n| n.is_element() && n.tag_name().name() == "dataset_definition")
                {
                    let var_name = child_text_non_null(ds, "name").unwrap_or_default();
                    let opts = child_text_non_null(ds, "options").unwrap_or_default();
                    q.dataset_definitions.push((var_name.clone(), opts));
                    for item in ds
                        .descendants()
                        .filter(|n| n.is_element() && n.tag_name().name() == "dataset_item")
                    {
                        let ident = child_text_non_null(item, "number").unwrap_or_default();
                        let val = child_text_non_null(item, "value").unwrap_or_default();
                        if let Some((_, vars)) = q.var_sets.iter_mut().find(|(id, _)| *id == ident) {
                            vars.insert(var_name.clone(), val);
                        } else {
                            let mut vars = IndexMap::new();
                            vars.insert(var_name.clone(), val);
                            q.var_sets.push((ident, vars));
                        }
                    }
                }
                let first_aid = q.answers.first().map(|a| a.id.as_str()).unwrap_or("");
                for cr in qn
                    .descendants()
                    .filter(|n| n.is_element() && n.tag_name().name() == "calculated_record")
                {
                    if child_text_non_null(cr, "answer").as_deref() == Some(first_aid) {
                        q.correct_answer_format = child_text_non_null(cr, "correctanswerformat");
                        q.correct_answer_length = child_text_non_null(cr, "correctanswerlength");
                        q.tolerance = child_text_non_null(cr, "tolerance");
                    }
                }
            }
        }
        "multianswer" => {
            q.answers = parse_m2_answers(node);
            if let Some(seq) = child_el(node, "plugin_qtype_multianswer_question")
                .and_then(|p| child_el(p, "multianswer"))
                .and_then(|m| child_text_non_null(m, "sequence"))
            {
                q.embedded_refs = seq
                    .split(',')
                    .map(|s| s.trim().to_string())
                    .filter(|s| !s.is_empty())
                    .collect();
            }
        }
        "randomsamatch" => {
            q.choose = child_el(node, "plugin_qtype_randomsamatch_question")
                .and_then(|p| child_el(p, "randomsamatch"))
                .and_then(|r| child_text_non_null(r, "choose"));
        }
        _ => {}
    }

    Some(q)
}

fn extract_moodle_2(archive: &ArchiveContents) -> Result<M2Course, String> {
    let mb_xml = archive
        .get_text("moodle_backup.xml")
        .ok_or_else(|| "missing moodle_backup.xml".to_string())?;
    let mb_doc = Document::parse(&mb_xml).map_err(|e| format!("moodle_backup.xml: {e}"))?;
    let mb_root = mb_doc.root_element();

    let mut sec_dirs = Vec::new();
    let mut act_dirs_by_mod: HashMap<String, Vec<String>> = HashMap::new();
    if let Some(info) = child_el(mb_root, "information") {
        if let Some(contents) = child_el(info, "contents") {
            if let Some(secs) = child_el(contents, "sections") {
                for s in secs.children().filter(|n| n.is_element() && n.tag_name().name() == "section") {
                    if let Some(d) = child_text_non_null(s, "directory") {
                        sec_dirs.push(d);
                    }
                }
            }
            if let Some(acts) = child_el(contents, "activities") {
                for a in acts.children().filter(|n| n.is_element() && n.tag_name().name() == "activity") {
                    if let (Some(mn), Some(d)) = (
                        child_text_non_null(a, "modulename"),
                        child_text_non_null(a, "directory"),
                    ) {
                        act_dirs_by_mod.entry(mn).or_default().push(d);
                    }
                }
            }
        }
    }

    // Course + scales
    let (course_id, fullname, shortname, startdate, show_grades) =
        if let Some(cxml) = archive.get_text("course/course.xml") {
            let cdoc = Document::parse(&cxml).map_err(|e| format!("course.xml: {e}"))?;
            let cr = cdoc.root_element();
            (
                cr.attribute("id").unwrap_or("1").to_string(),
                child_text_non_null(cr, "fullname").unwrap_or_default(),
                child_text_non_null(cr, "shortname").unwrap_or_default(),
                child_text_non_null(cr, "startdate").and_then(|s| s.parse::<i64>().ok()),
                child_bool(cr, "showgrades"),
            )
        } else {
            (
                "1".to_string(),
                mb_root
                    .descendants()
                    .find(|n| n.is_element() && n.tag_name().name() == "original_course_fullname")
                    .map(raw_text)
                    .unwrap_or_default(),
                mb_root
                    .descendants()
                    .find(|n| n.is_element() && n.tag_name().name() == "original_course_shortname")
                    .map(raw_text)
                    .unwrap_or_default(),
                None,
                true,
            )
        };

    let mut grading_scales = HashMap::new();
    if let Some(sxml) = archive.get_text("scales.xml") {
        if let Ok(sdoc) = Document::parse(&sxml) {
            for s in sdoc
                .root_element()
                .descendants()
                .filter(|n| n.is_element() && n.tag_name().name() == "scale" && n.attribute("id").is_some())
            {
                if let Ok(sid) = s.attribute("id").unwrap_or("").parse::<i64>() {
                    if let Some(sc_str) = child_text_non_null(s, "scale") {
                        grading_scales.insert(
                            sid,
                            sc_str.split(',').map(|x| x.to_string()).collect(),
                        );
                    }
                }
            }
        }
    }

    // Sections
    let mut sections = Vec::new();
    for sdir in &sec_dirs {
        let Some(sxml) = archive.get_text(&format!("{sdir}/section.xml")) else {
            continue;
        };
        let Ok(sdoc) = Document::parse(&sxml) else {
            continue;
        };
        let sr = sdoc.root_element();
        let summary = child_text_non_null(sr, "summary");
        let mut name = child_text_non_null(sr, "name").unwrap_or_default();
        if name.trim().is_empty() {
            name = strip_html_text(summary.as_deref().unwrap_or(""))
                .trim()
                .to_string();
        }
        let seq = child_text_non_null(sr, "sequence")
            .map(|s| {
                s.split(',')
                    .map(|x| x.trim().to_string())
                    .filter(|x| !x.is_empty())
                    .collect()
            })
            .unwrap_or_default();
        sections.push(M2Section {
            id: sr.attribute("id").unwrap_or_default().to_string(),
            name,
            summary,
            sequence: seq,
            visible: child_text_non_null(sr, "visible").as_deref() == Some("1"),
            activities: Vec::new(),
        });
    }

    // Files
    let mut files = Vec::new();
    let mut missing_files = Vec::new();
    if let Some(fxml) = archive.get_text("files.xml") {
        if let Ok(fdoc) = Document::parse(&fxml) {
            for fn_node in fdoc
                .root_element()
                .children()
                .filter(|n| n.is_element() && n.tag_name().name() == "file")
            {
                let hash = child_text_non_null(fn_node, "contenthash").unwrap_or_default();
                let fsize = child_i64(fn_node, "filesize").unwrap_or(0);
                let prefix = hash.get(0..2).unwrap_or("");
                let loc = format!("files/{prefix}/{hash}");
                let mf = M2File {
                    id: fn_node.attribute("id").unwrap_or_default().to_string(),
                    content_hash: hash,
                    file_path: child_text_non_null(fn_node, "filepath").unwrap_or_else(|| "/".into()),
                    file_name: child_text_non_null(fn_node, "filename").unwrap_or_default(),
                    file_size: fsize,
                    reference: child_text_non_null(fn_node, "reference"),
                    file_location: loc.clone(),
                };
                if fsize > 0 && archive.has(&loc) {
                    files.push(mf);
                } else {
                    missing_files.push(mf);
                }
            }
        }
    }

    let dirs_for = |name: &str| -> &[String] {
        act_dirs_by_mod.get(name).map(|v| v.as_slice()).unwrap_or(&[])
    };

    // Pages
    let mut pages = Vec::new();
    for dir in dirs_for("page") {
        if let Some(xml) = archive.get_text(&format!("{dir}/page.xml")) {
            if let Ok(doc) = Document::parse(&xml) {
                let root = doc.root_element();
                if let Some(p) = child_el(root, "page") {
                    pages.push(M2Page {
                        id: p.attribute("id").unwrap_or_default().to_string(),
                        module_id: root.attribute("moduleid").unwrap_or_default().to_string(),
                        name: child_text_non_null(p, "name").unwrap_or_default(),
                        content: child_text_non_null(p, "content").unwrap_or_default(),
                        visible: parse_visible(archive, dir),
                    });
                }
            }
        }
    }

    // Forums + hsuforums
    let mut forums = Vec::new();
    for mod_name in ["forum", "hsuforum"] {
        for dir in dirs_for(mod_name) {
            if let Some(xml) = archive.get_text(&format!("{dir}/{mod_name}.xml")) {
                if let Ok(doc) = Document::parse(&xml) {
                    let root = doc.root_element();
                    if let Some(f) = child_el(root, mod_name) {
                        let pts = archive
                            .get_text(&format!("{dir}/grades.xml"))
                            .and_then(|gx| {
                                let gd = Document::parse(&gx).ok()?;
                                gd.root_element()
                                    .descendants()
                                    .find(|n| n.is_element() && n.tag_name().name() == "grademax")
                                    .and_then(|n| raw_text(n).trim().parse::<f64>().ok())
                            });
                        forums.push(M2Forum {
                            id: f.attribute("id").unwrap_or_default().to_string(),
                            module_id: root.attribute("moduleid").unwrap_or_default().to_string(),
                            name: child_text_non_null(f, "name").unwrap_or_default(),
                            ftype: child_text_non_null(f, "type").unwrap_or_default(),
                            intro: child_text_non_null(f, "intro").unwrap_or_default(),
                            force_subscribe: child_bool(f, "forcesubscribe"),
                            points_possible: pts,
                            visible: parse_visible(archive, dir),
                        });
                    }
                }
            }
        }
    }

    // Assignments (assign + assignment)
    let mut assignments = Vec::new();
    for mod_name in ["assign", "assignment"] {
        for dir in dirs_for(mod_name) {
            if let Some(xml) = archive.get_text(&format!("{dir}/{mod_name}.xml")) {
                if let Ok(doc) = Document::parse(&xml) {
                    let root = doc.root_element();
                    if let Some(a) = child_el(root, mod_name) {
                        let mut online_text = false;
                        let mut file_sub = false;
                        if let Some(pcs) = child_el(a, "plugin_configs") {
                            for pc in pcs
                                .children()
                                .filter(|n| n.is_element() && n.tag_name().name() == "plugin_config")
                            {
                                let plugin = child_text_non_null(pc, "plugin");
                                let subtype = child_text_non_null(pc, "subtype");
                                let name = child_text_non_null(pc, "name");
                                let val = child_text_non_null(pc, "value");
                                if subtype.as_deref() == Some("assignsubmission")
                                    && name.as_deref() == Some("enabled")
                                    && val.as_deref() == Some("1")
                                {
                                    if plugin.as_deref() == Some("onlinetext") {
                                        online_text = true;
                                    } else if plugin.as_deref() == Some("file") {
                                        file_sub = true;
                                    }
                                }
                            }
                        }
                        assignments.push(M2Assignment {
                            id: a.attribute("id").unwrap_or_default().to_string(),
                            module_id: root.attribute("moduleid").unwrap_or_default().to_string(),
                            name: child_text_non_null(a, "name").unwrap_or_default(),
                            intro: child_text_non_null(a, "intro").unwrap_or_default(),
                            due_date: child_i64(a, "duedate").filter(|&t| t > 0),
                            cut_off_date: child_i64(a, "cutoffdate").filter(|&t| t > 0),
                            allow_submissions_from_date: child_i64(a, "allowsubmissionsfromdate")
                                .filter(|&t| t > 0),
                            grade: child_f64(a, "grade").unwrap_or(0.0),
                            online_text_submission: online_text,
                            file_submission: file_sub,
                            external_tool_url: None,
                            visible: parse_visible(archive, dir),
                        });
                    }
                }
            }
        }
    }

    // Books
    let mut books = Vec::new();
    for dir in dirs_for("book") {
        if let Some(xml) = archive.get_text(&format!("{dir}/book.xml")) {
            if let Ok(doc) = Document::parse(&xml) {
                let root = doc.root_element();
                if let Some(b) = child_el(root, "book") {
                    let mut chapters = Vec::new();
                    if let Some(chs) = child_el(b, "chapters") {
                        for c in chs
                            .children()
                            .filter(|n| n.is_element() && n.tag_name().name() == "chapter")
                        {
                            chapters.push(M2BookChapter {
                                id: c.attribute("id").unwrap_or_default().to_string(),
                                pagenum: child_i64(c, "pagenum").unwrap_or(0),
                                subchapter: child_bool(c, "subchapter"),
                                title: child_text_non_null(c, "title").unwrap_or_default(),
                                content: child_text_non_null(c, "content").unwrap_or_default(),
                                // Note: moodle2cc book_parser line 49 has `parse_boolean(...) == '1'` which is always false!
                                hidden: false,
                            });
                        }
                    }
                    chapters.sort_by_key(|c| c.pagenum);
                    books.push(M2Book {
                        id: b.attribute("id").unwrap_or_default().to_string(),
                        module_id: root.attribute("moduleid").unwrap_or_default().to_string(),
                        name: child_text_non_null(b, "name").unwrap_or_default(),
                        intro: child_text_non_null(b, "intro").unwrap_or_default(),
                        visible: parse_visible(archive, dir),
                        chapters,
                    });
                }
            }
        }
    }

    // Folders
    let mut folders = Vec::new();
    for dir in dirs_for("folder") {
        if let Some(xml) = archive.get_text(&format!("{dir}/folder.xml")) {
            if let Ok(doc) = Document::parse(&xml) {
                let root = doc.root_element();
                if let Some(f) = child_el(root, "folder") {
                    folders.push(M2Folder {
                        id: f.attribute("id").unwrap_or_default().to_string(),
                        module_id: root.attribute("moduleid").unwrap_or_default().to_string(),
                        name: child_text_non_null(f, "name").unwrap_or_default(),
                        intro: child_text_non_null(f, "intro").unwrap_or_default(),
                        visible: parse_visible(archive, dir),
                        file_ids: parse_inforef_files(archive, dir),
                    });
                }
            }
        }
    }

    // Wikis
    let mut wikis = Vec::new();
    for dir in dirs_for("wiki") {
        if let Some(xml) = archive.get_text(&format!("{dir}/wiki.xml")) {
            if let Ok(doc) = Document::parse(&xml) {
                let root = doc.root_element();
                if let Some(w) = child_el(root, "wiki") {
                    let mut wpages = Vec::new();
                    for p in w
                        .descendants()
                        .filter(|n| n.is_element() && n.tag_name().name() == "page")
                    {
                        wpages.push(M2WikiSubPage {
                            id: p.attribute("id").unwrap_or_default().to_string(),
                            title: child_text_non_null(p, "title").unwrap_or_default(),
                            content: child_text_non_null(p, "cachedcontent").unwrap_or_default(),
                        });
                    }
                    wikis.push(M2Wiki {
                        id: w.attribute("id").unwrap_or_default().to_string(),
                        module_id: root.attribute("moduleid").unwrap_or_default().to_string(),
                        name: child_text_non_null(w, "name").unwrap_or_default(),
                        intro: child_text_non_null(w, "intro").unwrap_or_default(),
                        first_page_title: child_text_non_null(w, "firstpagetitle").unwrap_or_default(),
                        visible: parse_visible(archive, dir),
                        pages: wpages,
                    });
                }
            }
        }
    }

    // Question Categories (`questions.xml`)
    let mut question_categories = Vec::new();
    if let Some(qxml) = archive.get_text("questions.xml") {
        if let Ok(qdoc) = Document::parse(&qxml) {
            for cat in qdoc
                .root_element()
                .children()
                .filter(|n| n.is_element() && n.tag_name().name() == "question_category")
            {
                let mut qs = Vec::new();
                if let Some(qwrap) = child_el(cat, "questions") {
                    for qn in qwrap
                        .children()
                        .filter(|n| n.is_element() && n.tag_name().name() == "question")
                    {
                        if let Some(q) = parse_m2_question(qn, None) {
                            qs.push(q);
                        }
                    }
                }
                if let Some(qbes) = child_el(cat, "question_bank_entries") {
                    for qbe in qbes
                        .children()
                        .filter(|n| n.is_element() && n.tag_name().name() == "question_bank_entry")
                    {
                        let be_id = qbe.attribute("id").map(String::from);
                        for qn in qbe
                            .descendants()
                            .filter(|n| n.is_element() && n.tag_name().name() == "question")
                        {
                            if let Some(q) = parse_m2_question(qn, be_id.clone()) {
                                qs.push(q);
                            }
                        }
                    }
                }
                question_categories.push(M2QuestionCategory {
                    id: cat.attribute("id").unwrap_or_default().to_string(),
                    name: child_text_non_null(cat, "name").unwrap_or_default(),
                    parent: child_text_non_null(cat, "parent"),
                    questions: qs,
                });
            }
        }
    }
    // Resolve embedded multianswer child questions (deletes embedded child from category!)
    let mut to_remove: Vec<(usize, String)> = Vec::new();
    let mut embedded_resolved: Vec<(usize, usize, Vec<M2Question>)> = Vec::new();
    for ci in 0..question_categories.len() {
        for qi in 0..question_categories[ci].questions.len() {
            if question_categories[ci].questions[qi].norm_type != "multianswer" {
                continue;
            }
            let pid = question_categories[ci].questions[qi].id.clone();
            let refs = question_categories[ci].questions[qi].embedded_refs.clone();
            let mut found_kids = Vec::new();
            for r in refs {
                'search: for sci in 0..question_categories.len() {
                    for sq in &question_categories[sci].questions {
                        if sq.id == r && sq.parent.as_deref() == Some(pid.as_str()) {
                            found_kids.push(sq.clone());
                            to_remove.push((sci, sq.id.clone()));
                            break 'search;
                        }
                    }
                }
            }
            embedded_resolved.push((ci, qi, found_kids));
        }
    }
    for (ci, qi, kids) in embedded_resolved {
        question_categories[ci].questions[qi].embedded_questions = kids;
    }
    for (ci, qid) in to_remove {
        if let Some(pos) = question_categories[ci].questions.iter().position(|q| q.id == qid) {
            question_categories[ci].questions.remove(pos);
        }
    }

    // Quizzes
    let mut quizzes = Vec::new();
    for dir in dirs_for("quiz") {
        if let Some(xml) = archive.get_text(&format!("{dir}/quiz.xml")) {
            if let Ok(doc) = Document::parse(&xml) {
                let root = doc.root_element();
                if let Some(qz) = child_el(root, "quiz") {
                    let mut qis = Vec::new();
                    if let Some(qwrap) = child_el(qz, "question_instances") {
                        for qi in qwrap
                            .children()
                            .filter(|n| n.is_element() && n.tag_name().name() == "question_instance")
                        {
                            let qref = child_text_non_null(qi, "question")
                                .or_else(|| child_text_non_null(qi, "questionid"));
                            let be_ref = child_el(qi, "question_reference")
                                .and_then(|qr| child_text_non_null(qr, "questionbankentryid"));
                            let grade = child_text_non_null(qi, "grade")
                                .or_else(|| child_text_non_null(qi, "maxmark"));
                            qis.push(M2QuizQuestionRef {
                                question: qref,
                                bank_entry_id: be_ref,
                                grade,
                            });
                        }
                    }
                    let qorder: Vec<String> = child_text_non_null(qz, "questions")
                        .map(|s| s.split(',').map(|x| x.to_string()).collect())
                        .unwrap_or_default();
                    if !qorder.is_empty() {
                        qis.sort_by_key(|qi| {
                            qi.question
                                .as_ref()
                                .and_then(|id| qorder.iter().position(|x| x == id))
                                .unwrap_or(0)
                        });
                    }
                    quizzes.push(M2Quiz {
                        id: qz.attribute("id").unwrap_or_default().to_string(),
                        module_id: root.attribute("moduleid").unwrap_or_default().to_string(),
                        name: child_text_non_null(qz, "name").unwrap_or_default(),
                        intro: child_text_non_null(qz, "intro").unwrap_or_default(),
                        time_open: child_i64(qz, "timeopen").filter(|&t| t > 0),
                        time_close: child_i64(qz, "timeclose").filter(|&t| t > 0),
                        time_limit: child_i64(qz, "timelimit"),
                        attempts_number: child_i64(qz, "attempts_number"),
                        grade_method: child_i64(qz, "grademethod"),
                        password: child_text_non_null(qz, "password"),
                        subnet: child_text_non_null(qz, "subnet"),
                        shuffle_answers: child_bool(qz, "shuffleanswers"),
                        visible: parse_visible(archive, dir),
                        question_instances: qis,
                    });
                }
            }
        }
    }

    // Choices
    let mut choices = Vec::new();
    for dir in dirs_for("choice") {
        if let Some(xml) = archive.get_text(&format!("{dir}/choice.xml")) {
            if let Ok(doc) = Document::parse(&xml) {
                let root = doc.root_element();
                if let Some(c) = child_el(root, "choice") {
                    let mut opts = Vec::new();
                    if let Some(ow) = child_el(c, "options") {
                        for o in ow.children().filter(|n| n.is_element() && n.tag_name().name() == "option") {
                            opts.push(child_text_non_null(o, "text").unwrap_or_default());
                        }
                    }
                    choices.push(M2Choice {
                        id: c.attribute("id").unwrap_or_default().to_string(),
                        module_id: root.attribute("moduleid").unwrap_or_default().to_string(),
                        name: child_text_non_null(c, "name").unwrap_or_default(),
                        intro: child_text_non_null(c, "intro").unwrap_or_default(),
                        time_open: child_i64(c, "timeopen").filter(|&t| t > 0),
                        time_close: child_i64(c, "timeclose").filter(|&t| t > 0),
                        completion_submit: child_i64(c, "completionsubmit").unwrap_or(0),
                        visible: parse_visible(archive, dir),
                        options: opts,
                    });
                }
            }
        }
    }

    // Feedbacks
    let mut feedbacks = Vec::new();
    for dir in dirs_for("feedback") {
        if let Some(xml) = archive.get_text(&format!("{dir}/feedback.xml")) {
            if let Ok(doc) = Document::parse(&xml) {
                let root = doc.root_element();
                if let Some(fb) = child_el(root, "feedback") {
                    let mut items = Vec::new();
                    if let Some(iw) = child_el(fb, "items") {
                        for it in iw.children().filter(|n| n.is_element() && n.tag_name().name() == "item") {
                            items.push(M2FeedbackItem {
                                id: it.attribute("id").unwrap_or_default().to_string(),
                                name: child_text_non_null(it, "name").unwrap_or_default(),
                                label: child_text_non_null(it, "label").unwrap_or_default(),
                                typ: child_text_non_null(it, "typ").unwrap_or_default(),
                                position: child_i64(it, "position").unwrap_or(0),
                                presentation: child_text_non_null(it, "presentation").unwrap_or_default(),
                            });
                        }
                    }
                    items.sort_by_key(|i| i.position);
                    feedbacks.push(M2Feedback {
                        id: fb.attribute("id").unwrap_or_default().to_string(),
                        module_id: root.attribute("moduleid").unwrap_or_default().to_string(),
                        name: child_text_non_null(fb, "name").unwrap_or_default(),
                        intro: child_text_non_null(fb, "intro").unwrap_or_default(),
                        time_open: child_i64(fb, "timeopen").filter(|&t| t > 0),
                        time_close: child_i64(fb, "timeclose").filter(|&t| t > 0),
                        multiple_submit: child_bool(fb, "multiple_submit"),
                        visible: parse_visible(archive, dir),
                        items,
                    });
                }
            }
        }
    }

    // Questionnaires
    let mut questionnaires = Vec::new();
    for dir in dirs_for("questionnaire") {
        if let Some(xml) = archive.get_text(&format!("{dir}/questionnaire.xml")) {
            if let Ok(doc) = Document::parse(&xml) {
                let root = doc.root_element();
                if let Some(qn) = child_el(root, "questionnaire") {
                    let mut qs = Vec::new();
                    for q in qn
                        .descendants()
                        .filter(|n| n.is_element() && n.tag_name().name() == "question")
                    {
                        let mut qchoices = Vec::new();
                        if let Some(cw) = child_el(q, "quest_choices") {
                            for ch in cw
                                .children()
                                .filter(|n| n.is_element() && n.tag_name().name() == "quest_choice")
                            {
                                qchoices.push((
                                    ch.attribute("id").unwrap_or_default().to_string(),
                                    child_text_non_null(ch, "content").unwrap_or_default(),
                                ));
                            }
                        }
                        qs.push(M2QuestionnaireQuestion {
                            id: q.attribute("id").unwrap_or_default().to_string(),
                            name: child_text_non_null(q, "name").unwrap_or_default(),
                            type_id: child_i64(q, "type_id").unwrap_or(0),
                            position: child_i64(q, "position").unwrap_or(0),
                            content: child_text_non_null(q, "content").unwrap_or_default(),
                            length: child_i64(q, "length"),
                            precise: child_i64(q, "precise").unwrap_or(0),
                            deleted: child_bool(q, "deleted"),
                            choices: qchoices,
                        });
                    }
                    qs.sort_by_key(|q| q.position);
                    questionnaires.push(M2Questionnaire {
                        id: qn.attribute("id").unwrap_or_default().to_string(),
                        module_id: root.attribute("moduleid").unwrap_or_default().to_string(),
                        name: child_text_non_null(qn, "name").unwrap_or_default(),
                        intro: child_text_non_null(qn, "intro").unwrap_or_default(),
                        open_date: child_i64(qn, "opendate").filter(|&t| t > 0),
                        close_date: child_i64(qn, "closedate").filter(|&t| t > 0),
                        visible: parse_visible(archive, dir),
                        questions: qs,
                    });
                }
            }
        }
    }

    // Glossaries
    let mut glossaries = Vec::new();
    for dir in dirs_for("glossary") {
        if let Some(xml) = archive.get_text(&format!("{dir}/glossary.xml")) {
            if let Ok(doc) = Document::parse(&xml) {
                let root = doc.root_element();
                if let Some(g) = child_el(root, "glossary") {
                    let mut entries = Vec::new();
                    if let Some(ew) = child_el(g, "entries") {
                        for e in ew.children().filter(|n| n.is_element() && n.tag_name().name() == "entry") {
                            entries.push(M2GlossaryEntry {
                                concept: child_text_non_null(e, "concept").unwrap_or_default(),
                                definition: child_text_non_null(e, "definition").unwrap_or_default(),
                            });
                        }
                    }
                    glossaries.push(M2Glossary {
                        id: g.attribute("id").unwrap_or_default().to_string(),
                        module_id: root.attribute("moduleid").unwrap_or_default().to_string(),
                        name: child_text_non_null(g, "name").unwrap_or_default(),
                        visible: parse_visible(archive, dir),
                        entries,
                    });
                }
            }
        }
    }

    // Labels
    let mut labels = Vec::new();
    for dir in dirs_for("label") {
        if let Some(xml) = archive.get_text(&format!("{dir}/label.xml")) {
            if let Ok(doc) = Document::parse(&xml) {
                let root = doc.root_element();
                if let Some(l) = child_el(root, "label") {
                    labels.push(M2Label {
                        id: l.attribute("id").unwrap_or_default().to_string(),
                        module_id: root.attribute("moduleid").unwrap_or_default().to_string(),
                        name: child_text_non_null(l, "name").unwrap_or_default(),
                        intro: child_text_non_null(l, "intro").unwrap_or_default(),
                        visible: parse_visible(archive, dir),
                    });
                }
            }
        }
    }

    // External URLs
    let mut external_urls = Vec::new();
    for dir in dirs_for("url") {
        if let Some(xml) = archive.get_text(&format!("{dir}/url.xml")) {
            if let Ok(doc) = Document::parse(&xml) {
                let root = doc.root_element();
                if let Some(u) = child_el(root, "url") {
                    external_urls.push(M2ExternalUrl {
                        id: u.attribute("id").unwrap_or_default().to_string(),
                        module_id: root.attribute("moduleid").unwrap_or_default().to_string(),
                        name: child_text_non_null(u, "name").unwrap_or_default(),
                        external_url: child_text_non_null(u, "externalurl").unwrap_or_default(),
                        visible: parse_visible(archive, dir),
                    });
                }
            }
        }
    }

    // Resources
    let mut resources = Vec::new();
    for dir in dirs_for("resource") {
        if let Some(xml) = archive.get_text(&format!("{dir}/resource.xml")) {
            if let Ok(doc) = Document::parse(&xml) {
                let root = doc.root_element();
                if let Some(r) = child_el(root, "resource") {
                    resources.push(M2Resource {
                        id: r.attribute("id").unwrap_or_default().to_string(),
                        module_id: root.attribute("moduleid").unwrap_or_default().to_string(),
                        name: child_text_non_null(r, "name").unwrap_or_default(),
                        visible: parse_visible(archive, dir),
                        file_ids: parse_inforef_files(archive, dir),
                        file_content_hash: None,
                    });
                }
            }
        }
    }

    // LTI links (grade > 0 -> Assignment with external_tool_url, else Lti)
    let mut lti_links = Vec::new();
    for dir in dirs_for("lti") {
        if let Some(xml) = archive.get_text(&format!("{dir}/lti.xml")) {
            if let Ok(doc) = Document::parse(&xml) {
                let root = doc.root_element();
                if let Some(l) = child_el(root, "lti") {
                    let pts = child_f64(l, "grade").unwrap_or(0.0);
                    let vis = parse_visible(archive, dir);
                    if pts > 0.0 {
                        assignments.push(M2Assignment {
                            id: l.attribute("id").unwrap_or_default().to_string(),
                            module_id: root.attribute("moduleid").unwrap_or_default().to_string(),
                            name: child_text_non_null(l, "name").unwrap_or_default(),
                            intro: child_text_non_null(l, "intro").unwrap_or_default(),
                            due_date: None,
                            cut_off_date: None,
                            allow_submissions_from_date: None,
                            grade: pts,
                            online_text_submission: false,
                            file_submission: false,
                            external_tool_url: child_text_non_null(l, "toolurl"),
                            visible: vis,
                        });
                    } else {
                        lti_links.push(M2Lti {
                            id: l.attribute("id").unwrap_or_default().to_string(),
                            module_id: root.attribute("moduleid").unwrap_or_default().to_string(),
                            name: child_text_non_null(l, "name").unwrap_or_default(),
                            url: child_text_non_null(l, "toolurl").unwrap_or_default(),
                            visible: vis,
                        });
                    }
                }
            }
        }
    }

    // collect_files_for_resources + translate missing external file refs to ExternalUrl
    let file_hash_by_id: HashMap<&str, &str> = files
        .iter()
        .map(|f| (f.id.as_str(), f.content_hash.as_str()))
        .collect();
    let url_ref_re = regex::Regex::new(r#""url"[^"]*"([^"]*)""#).unwrap();
    let mut kept_resources = Vec::new();
    for mut res in resources {
        if let Some(ch) = res
            .file_ids
            .iter()
            .find_map(|fid| file_hash_by_id.get(fid.as_str()).copied())
        {
            res.file_content_hash = Some(ch.to_string());
            kept_resources.push(res);
        } else {
            let mut translated = false;
            if let Some(mf) = missing_files.iter().find(|mf| res.file_ids.contains(&mf.id)) {
                if let Some(ref rstr) = mf.reference {
                    if let Some(caps) = url_ref_re.captures(rstr) {
                        let url = &caps[1];
                        if url.starts_with("http") {
                            external_urls.push(M2ExternalUrl {
                                id: res.id.clone(),
                                module_id: res.module_id.clone(),
                                name: res.name.clone(),
                                external_url: url.to_string(),
                                visible: res.visible,
                            });
                            translated = true;
                        }
                    }
                }
            }
            if !translated {
                kept_resources.push(res);
            }
        }
    }
    let resources = kept_resources;

    // collect_activities_for_sections (matching Course#activities order)
    let mut act_by_mod_id: HashMap<String, (ActivityKind, usize)> = HashMap::new();
    for (i, x) in pages.iter().enumerate() {
        act_by_mod_id.insert(x.module_id.clone(), (ActivityKind::Page, i));
    }
    for (i, x) in forums.iter().enumerate() {
        act_by_mod_id.insert(x.module_id.clone(), (ActivityKind::Forum, i));
    }
    for (i, x) in assignments.iter().enumerate() {
        act_by_mod_id.insert(x.module_id.clone(), (ActivityKind::Assignment, i));
    }
    for (i, x) in books.iter().enumerate() {
        act_by_mod_id.insert(x.module_id.clone(), (ActivityKind::Book, i));
    }
    for (i, x) in folders.iter().enumerate() {
        act_by_mod_id.insert(x.module_id.clone(), (ActivityKind::Folder, i));
    }
    for (i, x) in quizzes.iter().enumerate() {
        act_by_mod_id.insert(x.module_id.clone(), (ActivityKind::Quiz, i));
    }
    for (i, x) in labels.iter().enumerate() {
        act_by_mod_id.insert(x.module_id.clone(), (ActivityKind::Label, i));
    }
    for (i, x) in resources.iter().enumerate() {
        act_by_mod_id.insert(x.module_id.clone(), (ActivityKind::Resource, i));
    }
    for (i, x) in glossaries.iter().enumerate() {
        act_by_mod_id.insert(x.module_id.clone(), (ActivityKind::Glossary, i));
    }
    for (i, x) in external_urls.iter().enumerate() {
        act_by_mod_id.insert(x.module_id.clone(), (ActivityKind::ExternalUrl, i));
    }
    for (i, x) in choices.iter().enumerate() {
        act_by_mod_id.insert(x.module_id.clone(), (ActivityKind::Choice, i));
    }
    for (i, x) in questionnaires.iter().enumerate() {
        act_by_mod_id.insert(x.module_id.clone(), (ActivityKind::Questionnaire, i));
    }
    for (i, x) in feedbacks.iter().enumerate() {
        act_by_mod_id.insert(x.module_id.clone(), (ActivityKind::Feedback, i));
    }
    for (i, x) in wikis.iter().enumerate() {
        act_by_mod_id.insert(x.module_id.clone(), (ActivityKind::Wiki, i));
    }
    for (i, x) in lti_links.iter().enumerate() {
        act_by_mod_id.insert(x.module_id.clone(), (ActivityKind::Lti, i));
    }
    for sec in &mut sections {
        for mid in &sec.sequence {
            if let Some(&pair) = act_by_mod_id.get(mid) {
                sec.activities.push(pair);
            }
        }
    }

    Ok(M2Course {
        course_id,
        fullname,
        shortname,
        startdate,
        show_grades,
        grading_scales,
        sections,
        files,
        missing_files,
        pages,
        wikis,
        forums,
        assignments,
        books,
        folders,
        glossaries,
        labels,
        external_urls,
        resources,
        lti_links,
        question_categories,
        quizzes,
        choices,
        feedbacks,
        questionnaires,
    })
}

// =========================================================================
// Canvas CC Intermediate Models + Writers
// =========================================================================

#[derive(Debug, Clone)]
struct CcFile {
    identifier: String,
    file_path: String,
    href: String,
    file_location: String,
}

#[derive(Debug, Clone)]
struct CcPage {
    identifier: String,
    title: String,
    workflow_state: &'static str,
    editing_roles: &'static str,
    body: String,
    href: String,
}

#[derive(Debug, Clone)]
struct CcDiscussion {
    identifier: String,
    title: String,
    text: String,
    is_announcement: bool,
    workflow_state: &'static str,
    require_initial_post: bool,
    points_possible: Option<i64>,
}

#[derive(Debug, Clone)]
struct CcAssignment {
    identifier: String,
    title: String,
    body: String,
    due_at: Option<i64>,
    lock_at: Option<i64>,
    unlock_at: Option<i64>,
    workflow_state: &'static str,
    points_possible: Option<i64>,
    grading_type: &'static str,
    submission_types: Vec<&'static str>,
    muted: Option<bool>,
    external_tool_url: Option<String>,
}

#[derive(Debug, Clone)]
struct CcQuestion {
    identifier: String,
    original_identifier: Option<String>,
    bank_entry_id: Option<String>,
    assessment_question_identifierref: Option<String>,
    question_type: String,
    title: String,
    points_possible: Option<String>,
    material: String,
    general_feedback: Option<String>,
    answers: Vec<M2Answer>,
    matches: Vec<M2Match>,
    tolerances: HashMap<String, String>,
    responses: Vec<(String, Vec<(String, String)>)>,
    dataset_definitions: Vec<(String, String)>,
    var_sets: Vec<(String, IndexMap<String, String>)>,
    correct_answer_format: Option<String>,
    correct_answer_length: Option<String>,
    tolerance: Option<String>,
}

impl CcQuestion {
    fn post_process_calculated(&mut self) {
        if self.question_type != "calculated_question" {
            return;
        }
        let re = regex::Regex::new(r"\{([\w\s]*?)\}").unwrap();
        self.material = re.replace_all(&self.material, "[$1]").into_owned();
        for a in &mut self.answers {
            a.answer_text = re.replace_all(&a.answer_text, "$1").into_owned();
            if let Some(stripped) = a.answer_text.strip_prefix('=') {
                a.answer_text = stripped.to_string();
            }
        }
    }
}

#[derive(Debug, Clone)]
struct CcQuestionGroup {
    identifier: String,
    title: Option<String>,
    selection_number: usize,
    points_per_item: Option<f64>,
    group_type: Option<&'static str>,
    questions: Vec<CcQuestion>,
}

#[derive(Debug, Clone)]
enum CcAssessItem {
    Question(CcQuestion),
    Group(CcQuestionGroup),
}

#[derive(Debug, Clone)]
struct CcQuestionBank {
    identifier: String,
    title: String,
    original_id: String,
    parent_id: Option<String>,
    questions: Vec<CcQuestion>,
    question_groups: Vec<CcQuestionGroup>,
    random_refs: Vec<String>,
}

#[derive(Debug, Clone)]
struct CcAssessment {
    identifier: String,
    title: String,
    description: String,
    lock_at: Option<i64>,
    unlock_at: Option<i64>,
    allowed_attempts: Option<i64>,
    scoring_policy: &'static str,
    access_code: Option<String>,
    ip_filter: Option<String>,
    shuffle_answers: Option<bool>,
    time_limit: Option<i64>,
    quiz_type: &'static str,
    question_refs: Vec<M2QuizQuestionRef>,
    items: Vec<CcAssessItem>,
}

#[derive(Debug, Clone)]
struct CcModuleItem {
    identifier: String,
    content_type: &'static str,
    workflow_state: &'static str,
    title: String,
    indent: &'static str,
    identifierref: Option<String>,
    url: Option<String>,
}

#[derive(Debug, Clone)]
struct CcModule {
    identifier: String,
    title: String,
    workflow_state: &'static str,
    items: Vec<CcModuleItem>,
}

fn wf_state(visible: bool) -> &'static str {
    if visible { "active" } else { "unpublished" }
}

fn page_url_slug(name: &str) -> String {
    let lowered: String = name
        .to_lowercase()
        .chars()
        .map(|c| if c.is_whitespace() { '-' } else { c })
        .collect();
    let dotted = lowered.replace('.', "dot");
    let escaped = cgi_escape(&dotted);
    escaped.chars().take(80).collect()
}

fn convert_m2_question(mq: &M2Question, idgen: &mut IdGen) -> Option<CcAssessItem> {
    if mq.norm_type == "randomsamatch" {
        return Some(CcAssessItem::Group(CcQuestionGroup {
            identifier: mq.id.clone(),
            title: Some(mq.name.clone()),
            selection_number: mq
                .choose
                .as_deref()
                .and_then(|s| s.parse().ok())
                .unwrap_or(1),
            points_per_item: None,
            group_type: Some("random_short_answer"),
            questions: Vec::new(),
        }));
    }

    let canvas_qtype = match mq.norm_type.as_str() {
        "description" => "text_only_question",
        "essay" => "essay_question",
        "shortanswer" => "short_answer_question",
        "calculated" => "calculated_question",
        "match" => "matching_question",
        "multichoice" => {
            if mq.single {
                "multiple_choice_question"
            } else {
                "multiple_answers_question"
            }
        }
        "multianswer" => "fill_in_multiple_blanks_question",
        "numerical" => "numerical_question",
        "truefalse" => "true_false_question",
        _ => return None,
    };

    let mut material = mq.question_text.clone();
    if mq.question_text_format == 4 {
        material = markdown_to_html(&material);
    }

    let mut answers = if mq.norm_type == "truefalse" {
        mq.answers
            .iter()
            .filter(|a| {
                mq.true_answer.as_deref() == Some(a.id.as_str())
                    || mq.false_answer.as_deref() == Some(a.id.as_str())
            })
            .cloned()
            .collect()
    } else {
        mq.answers.clone()
    };

    if mq.norm_type == "multianswer" {
        let re = regex::Regex::new(r"\{\#(\d+)\}").unwrap();
        material = re.replace_all(&material, "[response$1]").into_owned();
        for (idx, subq) in mq.embedded_questions.iter().enumerate() {
            for a in &subq.answers {
                if a.fraction.is_some_and(|f| (f - 1.0).abs() < 1e-9) {
                    let mut ca = a.clone();
                    ca.resp_ident = Some(format!("response{}", idx + 1));
                    answers.push(ca);
                }
            }
        }
    }

    let mut matches = Vec::new();
    if mq.norm_type == "match" {
        for m in &mq.matches {
            let mut copy = m.clone();
            if copy.question_text_format == 4 {
                copy.question_text = markdown_to_html(&copy.question_text);
                copy.question_text_format = 1;
            }
            matches.push(copy);
        }
    }

    let ident = idgen.unique_for(&mq.id, "_quiz_question");
    Some(CcAssessItem::Question(CcQuestion {
        identifier: ident,
        original_identifier: Some(mq.id.clone()),
        bank_entry_id: mq.bank_entry_id.clone(),
        assessment_question_identifierref: None,
        question_type: canvas_qtype.to_string(),
        title: truncate_text(&mq.name, MAX_TITLE_LENGTH),
        points_possible: mq.max_mark.clone(),
        material,
        general_feedback: mq.general_feedback.clone(),
        answers,
        matches,
        tolerances: mq.tolerances.clone(),
        responses: Vec::new(),
        dataset_definitions: mq.dataset_definitions.clone(),
        var_sets: mq.var_sets.clone(),
        correct_answer_format: mq.correct_answer_format.clone(),
        correct_answer_length: mq.correct_answer_length.clone(),
        tolerance: mq.tolerance.clone(),
    }))
}

struct HtmlRewriter<'a> {
    file_index: HashMap<String, String>,
    course: &'a M2Course,
    activity_map: &'a HashMap<(ActivityKind, String), String>,
}

impl<'a> HtmlRewriter<'a> {
    fn new(
        cc_files: &[CcFile],
        course: &'a M2Course,
        activity_map: &'a HashMap<(ActivityKind, String), String>,
    ) -> Self {
        let mut file_index = HashMap::new();
        for mf in &course.files {
            if let Some(cf) = cc_files.iter().find(|c| c.identifier == mf.content_hash) {
                let key = format!("{}{}", mf.file_path.to_lowercase(), mf.file_name.to_lowercase());
                file_index.insert(key, cf.file_path.clone());
            }
        }
        Self {
            file_index,
            course,
            activity_map,
        }
    }

    fn convert(&self, content: &str) -> String {
        if content.is_empty() {
            return String::new();
        }
        let cleaned = content.replace("id=\"main\"", "");
        let linked = self.update_links(&cleaned);
        self.convert_equations(&linked)
    }

    fn file_link(&self, moodle_path: &str) -> Option<String> {
        let key = cgi_unescape(moodle_path).to_lowercase();
        let fp = self.file_index.get(&key)?;
        Some(format!("{WEB_CONTENT_TOKEN}{fp}"))
    }

    fn lookup_cc_link(&self, activity: &str, id: &str, anchor: &str) -> Option<String> {
        match activity {
            "assignment" => {
                let a = self.course.assignments.iter().find(|a| a.id == id)?;
                let uid = self.activity_map.get(&(ActivityKind::Assignment, a.id.clone()))?;
                Some(format!("{OBJECT_TOKEN}/assignments/{uid}{anchor}"))
            }
            "page" => {
                let p = self.course.pages.iter().find(|p| p.id == id)?;
                Some(format!("{WIKI_TOKEN}/pages/{}{anchor}", p.name))
            }
            "forum" => {
                let f = self.course.forums.iter().find(|f| f.id == id)?;
                let uid = self.activity_map.get(&(ActivityKind::Forum, f.id.clone()))?;
                Some(format!("{OBJECT_TOKEN}/discussion_topics/{uid}{anchor}"))
            }
            _ => None,
        }
    }

    fn update_url(&self, link: &str) -> String {
        if let Some(pos) = link.find("@@PLUGINFILE@@") {
            let rest = &link[pos + "@@PLUGINFILE@@".len()..];
            if let Some(fl) = self.file_link(rest) {
                return fl;
            }
            return link.to_string();
        }
        let mod_re = regex::Regex::new(r"/mod/(page|forum|assignment)/view\.php\?.*id=(\d*)(#.*)?").unwrap();
        if let Some(caps) = mod_re.captures(link) {
            let act = &caps[1];
            let id = &caps[2];
            let anchor = caps.get(3).map(|m| m.as_str()).unwrap_or("");
            if let Some(res) = self.lookup_cc_link(act, id, anchor) {
                return res;
            }
            return link.to_string();
        }
        let unescaped = cgi_unescape(link);
        let assign_re = regex::Regex::new(r"\$@ASSIGNVIEWBYID\*(\d*)@\$").unwrap();
        if let Some(caps) = assign_re.captures(&unescaped) {
            if let Some(res) = self.lookup_cc_link("assignment", &caps[1], "") {
                return res;
            }
            return link.to_string();
        }
        let fphp_re = regex::Regex::new(r"file\.php/\d*(/.*)").unwrap();
        if let Some(caps) = fphp_re.captures(link) {
            if let Some(fl) = self.file_link(&caps[1]) {
                return fl;
            }
        }
        link.to_string()
    }

    fn update_links(&self, content: &str) -> String {
        if !content.contains('<') {
            return content.to_string();
        }
        // Remove <link ... href=...>
        let link_tag_re = regex::Regex::new(r"(?i)<link\b[^>]*\bhref\s*=[^>]*>").unwrap();
        let s = link_tag_re.replace_all(content, "").into_owned();

        // Update img[src]
        let img_re = regex::Regex::new(r#"(?i)(<img\b[^>]*\bsrc\s*=\s*)(?:"([^"]*)"|'([^']*)')"#).unwrap();
        let s = img_re
            .replace_all(&s, |caps: &regex::Captures<'_>| {
                let prefix = &caps[1];
                let url = caps.get(2).or_else(|| caps.get(3)).map(|m| m.as_str()).unwrap_or("");
                let updated = self.update_url(url);
                format!(r#"{prefix}"{}""#, xml_escape(&updated))
            })
            .into_owned();

        // Update a[href] and add instructure_inline_media_comment for media extensions
        let a_re = regex::Regex::new(r#"(?i)<a\b([^>]*)>"#).unwrap();
        let href_re = regex::Regex::new(r#"(?i)(\bhref\s*=\s*)(?:"([^"]*)"|'([^']*)')"#).unwrap();
        let media_ext_re = regex::Regex::new(r"\.([A-Za-z0-9]+)$").unwrap();
        let s = a_re
            .replace_all(&s, |caps: &regex::Captures<'_>| {
                let attrs = &caps[1];
                let mut is_media = false;
                let new_attrs = href_re
                    .replace(attrs, |hcaps: &regex::Captures<'_>| {
                        let hp = &hcaps[1];
                        let url = hcaps
                            .get(2)
                            .or_else(|| hcaps.get(3))
                            .map(|m| m.as_str())
                            .unwrap_or("");
                        let updated = self.update_url(url);
                        if let Some(mc) = media_ext_re.captures(&updated) {
                            if matches!(&mc[1], "mp3" | "wav" | "mp4" | "webm") {
                                is_media = true;
                            }
                        }
                        format!(r#"{hp}"{}""#, xml_escape(&updated))
                    })
                    .into_owned();
                if is_media && !new_attrs.to_ascii_lowercase().contains("class=") {
                    format!(r#"<a{new_attrs} class="instructure_inline_media_comment">"#)
                } else {
                    format!("<a{new_attrs}>")
                }
            })
            .into_owned();
        s
    }

    fn convert_equations(&self, content: &str) -> String {
        if !content.contains("$$") {
            return content.to_string();
        }
        let re = regex::Regex::new(r"\$\$([^\$]*)\$\$").unwrap();
        re.replace_all(content, |caps: &regex::Captures<'_>| {
            let latex = caps[1].replace('"', "\\\"");
            if latex.is_empty() {
                String::new()
            } else {
                let enc1 = cgi_escape(&latex).replace('+', "%20");
                let enc2 = cgi_escape(&enc1);
                let url = format!("/equation_images/{enc2}");
                format!(
                    r#"<img class="equation_image" title="{latex}" alt="{latex}" src="{url}">"#
                )
            }
        })
        .into_owned()
    }
}

fn write_m2_question_xml(out: &mut String, q: &CcQuestion) {
    out.push_str(&format!(
        "<item title=\"{}\" ident=\"{}\">\n",
        xml_escape(&q.title),
        xml_escape(&q.identifier)
    ));
    out.push_str("<itemmetadata><qtimetadata>\n");
    if !q.question_type.is_empty() {
        out.push_str(&format!(
            "<qtimetadatafield><fieldlabel>question_type</fieldlabel><fieldentry>{}</fieldentry></qtimetadatafield>\n",
            xml_escape(&q.question_type)
        ));
    }
    if let Some(ref pts) = q.points_possible {
        if !pts.is_empty() {
            out.push_str(&format!(
                "<qtimetadatafield><fieldlabel>points_possible</fieldlabel><fieldentry>{}</fieldentry></qtimetadatafield>\n",
                xml_escape(pts)
            ));
        }
    }
    if let Some(ref aref) = q.assessment_question_identifierref {
        if !aref.is_empty() {
            out.push_str(&format!(
                "<qtimetadatafield><fieldlabel>assessment_question_identifierref</fieldlabel><fieldentry>{}</fieldentry></qtimetadatafield>\n",
                xml_escape(aref)
            ));
        }
    }
    out.push_str("</qtimetadata></itemmetadata>\n");

    if q.question_type == "text_only_question" {
        out.push_str(&format!(
            "<presentation><material><mattext texttype=\"text/html\">{}</mattext></material></presentation>\n</item>\n",
            xml_escape(&q.material)
        ));
        return;
    }

    out.push_str(&format!(
        "<presentation><material><mattext texttype=\"text/html\">{}</mattext></material>\n",
        xml_escape(&q.material)
    ));
    match q.question_type.as_str() {
        "calculated_question" | "numerical_question" => {
            out.push_str("<response_str rcardinality=\"Single\" ident=\"response1\"><render_fib fibtype=\"Decimal\"><response_label ident=\"answer1\"/></render_fib></response_str>\n");
        }
        "essay_question" | "short_answer_question" => {
            out.push_str("<response_str rcardinality=\"Single\" ident=\"response1\"><render_fib><response_label ident=\"answer1\" rshuffle=\"No\"/></render_fib></response_str>\n");
        }
        "matching_question" => {
            for m in &q.matches {
                if m.question_text.is_empty() {
                    continue;
                }
                let qfmt = if m.question_text_format == 1 {
                    "text/html"
                } else {
                    "text/plain"
                };
                out.push_str(&format!(
                    "<response_lid ident=\"response_{}\"><material><mattext texttype=\"{qfmt}\">{}</mattext></material><render_choice>",
                    xml_escape(&m.id),
                    xml_escape(&m.question_text)
                ));
                for pm in &q.matches {
                    out.push_str(&format!(
                        "<response_label ident=\"{}\"><material><mattext texttype=\"text/plain\">{}</mattext></material></response_label>",
                        xml_escape(&pm.id),
                        xml_escape(&pm.answer_text)
                    ));
                }
                out.push_str("</render_choice></response_lid>\n");
            }
        }
        "multiple_choice_question" | "true_false_question" => {
            out.push_str("<response_lid ident=\"response1\" rcardinality=\"Single\"><render_choice>");
            for a in &q.answers {
                out.push_str(&format!(
                    "<response_label ident=\"{}\"><material><mattext texttype=\"text/html\">{}</mattext></material></response_label>",
                    xml_escape(&a.id),
                    xml_escape(&a.answer_text)
                ));
            }
            out.push_str("</render_choice></response_lid>\n");
        }
        "multiple_answers_question" => {
            out.push_str("<response_lid ident=\"response1\" rcardinality=\"Multiple\"><render_choice>");
            for a in &q.answers {
                out.push_str(&format!(
                    "<response_label ident=\"{}\"><material><mattext texttype=\"text/html\">{}</mattext></material></response_label>",
                    xml_escape(&a.id),
                    xml_escape(&a.answer_text)
                ));
            }
            out.push_str("</render_choice></response_lid>\n");
        }
        "fill_in_multiple_blanks_question" => {
            let mut seen = Vec::new();
            for a in &q.answers {
                let ri = a.resp_ident.as_deref().unwrap_or("response1");
                if !seen.contains(&ri) {
                    seen.push(ri);
                }
            }
            for ri in seen {
                out.push_str(&format!(
                    "<response_lid ident=\"{}\" rcardinality=\"Single\"><render_choice>",
                    xml_escape(ri)
                ));
                for a in q.answers.iter().filter(|a| a.resp_ident.as_deref().unwrap_or("response1") == ri) {
                    out.push_str(&format!(
                        "<response_label ident=\"{}\"><material><mattext texttype=\"text/html\">{}</mattext></material></response_label>",
                        xml_escape(&a.id),
                        xml_escape(&a.answer_text)
                    ));
                }
                out.push_str("</render_choice></response_lid>\n");
            }
        }
        "multiple_dropdowns_question" => {
            for (rid, choices) in &q.responses {
                out.push_str(&format!(
                    "<response_lid ident=\"response_{}\"><material><mattext texttype=\"text/plain\">{}</mattext></material><render_choice>",
                    xml_escape(rid),
                    xml_escape(rid)
                ));
                for (cid, ctxt) in choices {
                    out.push_str(&format!(
                        "<response_label ident=\"{}\"><material><mattext texttype=\"text/plain\">{}</mattext></material></response_label>",
                        xml_escape(cid),
                        xml_escape(ctxt)
                    ));
                }
                out.push_str("</render_choice></response_lid>\n");
            }
        }
        _ => {}
    }
    out.push_str("</presentation>\n");

    // Resprocessing
    out.push_str("<resprocessing><outcomes><decvar maxvalue=\"100\" minvalue=\"0\" varname=\"SCORE\" vartype=\"Decimal\"/></outcomes>\n");
    if q.general_feedback.is_some() {
        out.push_str("<respcondition continue=\"Yes\"><conditionvar><other/></conditionvar><displayfeedback feedbacktype=\"Response\" linkrefid=\"general_fb\"/></respcondition>\n");
    }
    match q.question_type.as_str() {
        "calculated_question" => {
            out.push_str("<respcondition title=\"correct\"><conditionvar><other/></conditionvar><setvar varname=\"SCORE\" action=\"Set\">100</setvar></respcondition>\n");
            out.push_str("<respcondition title=\"incorrect\"><conditionvar><other/></conditionvar><setvar varname=\"SCORE\" action=\"Set\">0</setvar></respcondition>\n");
        }
        "essay_question" => {
            out.push_str("<respcondition continue=\"No\"><conditionvar><other/></conditionvar></respcondition>\n");
        }
        "matching_question" => {
            let real_matches: Vec<&M2Match> = q.matches.iter().filter(|m| !m.question_text.is_empty()).collect();
            if !real_matches.is_empty() {
                let score = 100.0 / real_matches.len() as f64;
                for m in real_matches {
                    out.push_str(&format!(
                        "<respcondition><conditionvar><varequal respident=\"response_{}\">{}</varequal></conditionvar><setvar varname=\"SCORE\" action=\"Add\">{score:.2}</setvar></respcondition>\n",
                        xml_escape(&m.id),
                        xml_escape(&m.id)
                    ));
                }
            }
        }
        "multiple_choice_question" => {
            for a in &q.answers {
                if a.feedback.as_deref().map(|f| !f.trim().is_empty()).unwrap_or(false) {
                    out.push_str(&format!(
                        "<respcondition continue=\"Yes\"><conditionvar><varequal respident=\"response1\">{}</varequal></conditionvar><displayfeedback feedbacktype=\"Response\" linkrefid=\"{}_fb\"/></respcondition>\n",
                        xml_escape(&a.id),
                        xml_escape(&a.id)
                    ));
                }
            }
            for a in &q.answers {
                let sc = score_from_fraction(a.fraction);
                out.push_str(&format!(
                    "<respcondition continue=\"No\"><conditionvar><varequal respident=\"response1\">{}</varequal></conditionvar><setvar varname=\"SCORE\" action=\"Set\">{sc}</setvar></respcondition>\n",
                    xml_escape(&a.id)
                ));
            }
        }
        "multiple_answers_question" if !q.answers.is_empty() => {
            out.push_str("<respcondition continue=\"No\"><conditionvar><and>");
            for a in &q.answers {
                if a.fraction.unwrap_or(0.0) > 0.0 {
                    out.push_str(&format!(
                        "<varequal respident=\"response1\">{}</varequal>",
                        xml_escape(&a.id)
                    ));
                } else {
                    out.push_str(&format!(
                        "<not><varequal respident=\"response1\">{}</varequal></not>",
                        xml_escape(&a.id)
                    ));
                }
            }
            out.push_str("</and></conditionvar><setvar varname=\"SCORE\" action=\"Set\">100</setvar></respcondition>\n");
        }
        "fill_in_multiple_blanks_question" => {
            for a in &q.answers {
                let ri = a.resp_ident.as_deref().unwrap_or("response1");
                if a.feedback.as_deref().map(|f| !f.trim().is_empty()).unwrap_or(false) {
                    out.push_str(&format!(
                        "<respcondition continue=\"Yes\"><conditionvar><varequal respident=\"{}\">{}</varequal></conditionvar><displayfeedback feedbacktype=\"Response\" linkrefid=\"{}_fb\"/></respcondition>\n",
                        xml_escape(ri),
                        xml_escape(&a.id),
                        xml_escape(&a.id)
                    ));
                }
            }
            for a in &q.answers {
                let ri = a.resp_ident.as_deref().unwrap_or("response1");
                let sc = score_from_fraction(a.fraction);
                out.push_str(&format!(
                    "<respcondition continue=\"No\"><conditionvar><varequal respident=\"{}\">{}</varequal></conditionvar><setvar varname=\"SCORE\" action=\"Set\">{sc}</setvar></respcondition>\n",
                    xml_escape(ri),
                    xml_escape(&a.id)
                ));
            }
        }
        "numerical_question" => {
            for a in &q.answers {
                let tol: f64 = q
                    .tolerances
                    .get(&a.id)
                    .and_then(|s| s.parse().ok())
                    .unwrap_or(0.0);
                let val: f64 = a.answer_text.trim().parse().unwrap_or(0.0);
                let sc = score_from_fraction(a.fraction);
                out.push_str(&format!(
                    "<respcondition continue=\"No\"><conditionvar><or><varequal respident=\"response1\">{}</varequal><and><vargte respident=\"response1\">{}</vargte><varlte respident=\"response1\">{}</varlte></and></or></conditionvar><setvar varname=\"SCORE\" action=\"Set\">{sc}</setvar>",
                    xml_escape(&a.answer_text),
                    val - tol,
                    val + tol
                ));
                if a.feedback.as_deref().map(|f| !f.trim().is_empty()).unwrap_or(false) {
                    out.push_str(&format!(
                        "<displayfeedback feedbacktype=\"Response\" linkrefid=\"{}_fb\"/>",
                        xml_escape(&a.id)
                    ));
                }
                out.push_str("</respcondition>\n");
            }
        }
        "short_answer_question" => {
            for a in &q.answers {
                if a.feedback.as_deref().map(|f| !f.trim().is_empty()).unwrap_or(false) {
                    out.push_str(&format!(
                        "<respcondition continue=\"Yes\"><conditionvar><varequal respident=\"response1\">{}</varequal></conditionvar><displayfeedback feedbacktype=\"Response\" linkrefid=\"{}_fb\"/></respcondition>\n",
                        xml_escape(&a.answer_text),
                        xml_escape(&a.id)
                    ));
                }
            }
            for a in &q.answers {
                let sc = score_from_fraction(a.fraction);
                out.push_str(&format!(
                    "<respcondition continue=\"No\"><conditionvar><varequal respident=\"response1\">{}</varequal></conditionvar><setvar varname=\"SCORE\" action=\"Set\">{sc}</setvar></respcondition>\n",
                    xml_escape(&a.answer_text)
                ));
            }
        }
        "true_false_question" => {
            for a in &q.answers {
                let sc = score_from_fraction(a.fraction);
                out.push_str(&format!(
                    "<respcondition continue=\"No\"><conditionvar><varequal respident=\"response1\">{}</varequal></conditionvar>",
                    xml_escape(&a.id)
                ));
                if a.feedback.as_deref().map(|f| !f.trim().is_empty()).unwrap_or(false) {
                    out.push_str(&format!(
                        "<displayfeedback feedbacktype=\"Response\" linkrefid=\"{}_fb\"/>",
                        xml_escape(&a.id)
                    ));
                }
                out.push_str(&format!(
                    "<setvar varname=\"SCORE\" action=\"Set\">{sc}</setvar></respcondition>\n"
                ));
            }
        }
        _ => {}
    }
    out.push_str("</resprocessing>\n");

    if let Some(ref gfb) = q.general_feedback {
        if !gfb.is_empty() {
            out.push_str(&format!(
                "<itemfeedback ident=\"general_fb\"><flow_mat><material><mattext texttype=\"text/html\">{}</mattext></material></flow_mat></itemfeedback>\n",
                xml_escape(gfb)
            ));
        }
    }
    if matches!(
        q.question_type.as_str(),
        "multiple_choice_question"
            | "numerical_question"
            | "short_answer_question"
            | "true_false_question"
            | "fill_in_multiple_blanks_question"
    ) {
        for a in &q.answers {
            if let Some(ref fb) = a.feedback {
                if !fb.trim().is_empty() {
                    out.push_str(&format!(
                        "<itemfeedback ident=\"{}_fb\"><flow_mat><material><mattext texttype=\"text/html\">{}</mattext></material></flow_mat></itemfeedback>\n",
                        xml_escape(&a.id),
                        xml_escape(fb)
                    ));
                }
            }
        }
    }

    if q.question_type == "calculated_question" {
        let dec_places = if q.correct_answer_format.as_deref() == Some("1") {
            q.correct_answer_length.as_deref().unwrap_or("0")
        } else {
            "0"
        };
        out.push_str("<itemproc_extension><calculated>\n");
        if let Some(ref tol) = q.tolerance {
            out.push_str(&format!("<answer_tolerance>{}</answer_tolerance>\n", xml_escape(tol)));
        }
        out.push_str(&format!("<formulas decimal_places=\"{}\">", xml_escape(dec_places)));
        for a in &q.answers {
            let f: String = a
                .answer_text
                .chars()
                .filter(|c| !matches!(c, '{' | '}' | ' ' | '\t' | '\n' | '\r'))
                .collect();
            out.push_str(&format!("<formula>{}</formula>", xml_escape(&f)));
        }
        out.push_str("</formulas>\n<vars>");
        for (name, opts) in &q.dataset_definitions {
            let parts: Vec<&str> = opts.split(':').collect();
            let min = parts.get(1).copied().unwrap_or("0");
            let max = parts.get(2).copied().unwrap_or("10");
            let scale = parts.get(3).copied().unwrap_or("0");
            out.push_str(&format!(
                "<var name=\"{}\" scale=\"{}\"><min>{}</min><max>{}</max></var>",
                xml_escape(name),
                xml_escape(scale),
                xml_escape(min),
                xml_escape(max)
            ));
        }
        out.push_str("</vars>\n<var_sets>");
        for (_id, vars) in &q.var_sets {
            let mut sorted_keys: Vec<&String> = vars.keys().collect();
            sorted_keys.sort();
            let mut ident_str = String::new();
            for k in &sorted_keys {
                ident_str.push_str(&vars[*k].replace('.', ""));
            }
            out.push_str(&format!("<var_set ident=\"{}\">", xml_escape(&ident_str)));
            for (k, v) in vars {
                out.push_str(&format!(
                    "<var name=\"{}\">{}</var>",
                    xml_escape(k),
                    xml_escape(v)
                ));
            }
            out.push_str("</var_set>");
        }
        out.push_str("</var_sets>\n</calculated></itemproc_extension>\n");
    }

    out.push_str("</item>\n");
}

fn find_children_banks(banks: &[CcQuestionBank], parent_idx: usize, visited: &mut HashSet<usize>) -> Vec<usize> {
    visited.insert(parent_idx);
    let pid = &banks[parent_idx].original_id;
    let mut direct = Vec::new();
    for (idx, b) in banks.iter().enumerate() {
        if b.parent_id.as_deref() == Some(pid.as_str()) && !visited.contains(&idx) {
            direct.push(idx);
        }
    }
    let mut sub = Vec::new();
    for &cidx in &direct {
        sub.extend(find_children_banks(banks, cidx, visited));
    }
    direct.extend(sub);
    direct
}

pub fn build_canvas_cartridge(archive: &ArchiveContents) -> Result<ArchiveContents, String> {
    let course = extract_moodle_2(archive)?;
    let mut idgen = IdGen::new();

    let course_ident = idgen.unique_for(&course.course_id, "_course");

    // 1. Files
    let mut cc_files = Vec::new();
    for mf in &course.files {
        let ident = idgen.dedup(mf.content_hash.clone());
        let fp = format!("{}{}", mf.file_path, mf.file_name);
        let href = format!("web_resources/{}", fp.trim_start_matches('/'));
        cc_files.push(CcFile {
            identifier: ident,
            file_path: fp,
            href,
            file_location: mf.file_location.clone(),
        });
    }

    // 2. Pages + Wikis
    let mut cc_pages = Vec::new();
    for p in &course.pages {
        cc_pages.push(CcPage {
            identifier: idgen.gen_activity(ActivityKind::Page, &p.id),
            title: p.name.clone(),
            workflow_state: wf_state(p.visible),
            editing_roles: "teachers",
            body: p.content.clone(),
            href: String::new(),
        });
    }
    for w in &course.wikis {
        let mut wpages = Vec::new();
        for sp in &w.pages {
            let ident = format!(
                "{}_page",
                idgen.unique_for(&format!("{}{}", w.id, sp.id), "")
            );
            wpages.push(CcPage {
                identifier: ident,
                title: truncate_text(&sp.title, MAX_TITLE_LENGTH),
                workflow_state: wf_state(w.visible),
                editing_roles: "teachers",
                body: sp.content.clone(),
                href: String::new(),
            });
        }
        let first_trimmed = w.first_page_title.trim();
        if !first_trimmed.is_empty() {
            if let Some(fp) = wpages.iter_mut().find(|p| p.title.trim() == first_trimmed) {
                fp.identifier = idgen.gen_activity(ActivityKind::Wiki, &w.id);
                fp.body = format!("{}{}", w.intro, fp.body);
                fp.title = w.name.clone();
            } else {
                wpages.push(CcPage {
                    identifier: idgen.gen_activity(ActivityKind::Wiki, &w.id),
                    title: w.name.clone(),
                    workflow_state: wf_state(w.visible),
                    editing_roles: "teachers",
                    body: w.intro.clone(),
                    href: String::new(),
                });
            }
        } else {
            wpages.push(CcPage {
                identifier: idgen.gen_activity(ActivityKind::Wiki, &w.id),
                title: w.name.clone(),
                workflow_state: wf_state(w.visible),
                editing_roles: "teachers",
                body: w.intro.clone(),
                href: String::new(),
            });
        }
        cc_pages.extend(wpages);
    }

    // 3. Discussions
    let mut cc_discussions = Vec::new();
    for f in &course.forums {
        let pts = f.points_possible.map(|p| p as i64).filter(|&p| p > 0);
        cc_discussions.push(CcDiscussion {
            identifier: idgen.gen_activity(ActivityKind::Forum, &f.id),
            title: truncate_text(&f.name, MAX_TITLE_LENGTH),
            text: f.intro.clone(),
            is_announcement: f.force_subscribe,
            workflow_state: wf_state(f.visible),
            require_initial_post: f.ftype == "qanda",
            points_possible: pts,
        });
    }

    // 4. Assignments
    let mut cc_assignments = Vec::new();
    for a in &course.assignments {
        let pts = a.grade as i64;
        let scale = if pts < 0 {
            course.grading_scales.get(&(-pts))
        } else {
            None
        };
        let (grading_type, points_possible, mut sub_types) = if pts > 0 || scale.is_some() {
            let (gt, pp) = if scale.is_some_and(|s| s.len() == 2) {
                ("pass_fail", None)
            } else {
                ("points", Some(pts))
            };
            let mut st = Vec::new();
            if a.online_text_submission {
                st.push("online_text_entry");
            }
            if a.file_submission {
                st.push("online_upload");
            }
            if a.external_tool_url.as_deref().map(|s| !s.is_empty()).unwrap_or(false) {
                st.push("external_tool");
            }
            (gt, pp, st)
        } else {
            ("not_graded", None, vec!["not_graded"])
        };
        if sub_types.is_empty() && grading_type == "not_graded" {
            sub_types.push("not_graded");
        }
        cc_assignments.push(CcAssignment {
            identifier: idgen.gen_activity(ActivityKind::Assignment, &a.id),
            title: truncate_text(&a.name, MAX_TITLE_LENGTH),
            body: a.intro.clone(),
            due_at: a.due_date,
            lock_at: a.cut_off_date,
            unlock_at: a.allow_submissions_from_date,
            workflow_state: wf_state(a.visible),
            points_possible,
            grading_type,
            submission_types: sub_types,
            muted: if !course.show_grades { Some(true) } else { None },
            external_tool_url: a.external_tool_url.clone(),
        });
    }

    // 5. Assessments (quizzes, choices, feedbacks, questionnaires)
    let mut cc_assessments = Vec::new();
    for qz in &course.quizzes {
        let allowed = qz.attempts_number.map(|n| if n == 0 { -1 } else { n });
        let tl = qz
            .time_limit
            .filter(|&t| t > 0)
            .map(|t| (t as f64 / 60.0).ceil() as i64);
        cc_assessments.push(CcAssessment {
            identifier: idgen.gen_activity(ActivityKind::Quiz, &qz.id),
            title: truncate_text(&qz.name, MAX_TITLE_LENGTH),
            description: qz.intro.clone(),
            lock_at: qz.time_close,
            unlock_at: qz.time_open,
            allowed_attempts: allowed,
            scoring_policy: if qz.grade_method == Some(4) {
                "keep_latest"
            } else {
                "keep_highest"
            },
            access_code: qz.password.clone(),
            ip_filter: qz.subnet.clone(),
            shuffle_answers: Some(qz.shuffle_answers),
            time_limit: tl,
            quiz_type: "practice_quiz",
            question_refs: qz.question_instances.clone(),
            items: Vec::new(),
        });
    }
    for ch in &course.choices {
        let q_ident = idgen.unique_for(&ch.id, "_choice_question");
        let answers: Vec<M2Answer> = ch
            .options
            .iter()
            .enumerate()
            .map(|(i, opt)| M2Answer {
                id: idgen.unique_for(&ch.id, &format!("_choice_answer{}", i + 1)),
                answer_text: opt.clone(),
                fraction: None,
                feedback: None,
                resp_ident: None,
            })
            .collect();
        cc_assessments.push(CcAssessment {
            identifier: idgen.gen_activity(ActivityKind::Choice, &ch.id),
            title: truncate_text(&ch.name, MAX_TITLE_LENGTH),
            description: String::new(),
            lock_at: ch.time_close,
            unlock_at: ch.time_open,
            allowed_attempts: Some(if ch.completion_submit == 1 { 1 } else { -1 }),
            scoring_policy: "keep_latest",
            access_code: None,
            ip_filter: None,
            shuffle_answers: None,
            time_limit: None,
            quiz_type: "survey",
            question_refs: Vec::new(),
            items: vec![CcAssessItem::Question(CcQuestion {
                identifier: q_ident,
                original_identifier: None,
                bank_entry_id: None,
                assessment_question_identifierref: None,
                question_type: "multiple_choice_question".into(),
                title: truncate_text(&ch.name, MAX_TITLE_LENGTH),
                points_possible: None,
                material: ch.intro.clone(),
                general_feedback: None,
                answers,
                matches: Vec::new(),
                tolerances: HashMap::new(),
                responses: Vec::new(),
                dataset_definitions: Vec::new(),
                var_sets: Vec::new(),
                correct_answer_format: None,
                correct_answer_length: None,
                tolerance: None,
            })],
        });
    }
    for fb in &course.feedbacks {
        let mut items = Vec::new();
        let rated_re = regex::Regex::new(r"(\d+)####(.*)").unwrap();
        for it in &fb.items {
            let canvas_type = match it.typ.as_str() {
                "label" => "text_only_question",
                "textarea" => "essay_question",
                "multichoice" | "multichoicerated" => "multiple_choice_question",
                "numeric" => "numerical_question",
                "textfield" => "short_answer_question",
                _ => continue,
            };
            let q_ident = idgen.unique_for(&it.id, "_feedback_question");
            let (title, material) = if it.typ == "label" {
                (truncate_text(&it.name, MAX_TITLE_LENGTH), it.presentation.clone())
            } else {
                (truncate_text(&it.label, MAX_TITLE_LENGTH), it.name.clone())
            };
            let mut answers = Vec::new();
            if it.typ == "multichoice" || it.typ == "multichoicerated" {
                let cleaned = it.presentation.replacen("r>>>>>", "", 1);
                for (num, raw_c) in cleaned.split("\\n").enumerate() {
                    let mut c = raw_c.trim().to_string();
                    if let Some(rest) = c.strip_prefix('|') {
                        c = rest.to_string();
                    }
                    if it.typ == "multichoicerated" {
                        if let Some(caps) = rated_re.captures(&c) {
                            c = format!("[{}] {}", &caps[1], &caps[2]);
                        }
                    }
                    answers.push(M2Answer {
                        id: idgen.unique_for(&it.id, &format!("_answer{}", num + 1)),
                        answer_text: c,
                        fraction: None,
                        feedback: None,
                        resp_ident: None,
                    });
                }
            }
            items.push(CcAssessItem::Question(CcQuestion {
                identifier: q_ident,
                original_identifier: None,
                bank_entry_id: None,
                assessment_question_identifierref: None,
                question_type: canvas_type.into(),
                title,
                points_possible: None,
                material,
                general_feedback: None,
                answers,
                matches: Vec::new(),
                tolerances: HashMap::new(),
                responses: Vec::new(),
                dataset_definitions: Vec::new(),
                var_sets: Vec::new(),
                correct_answer_format: None,
                correct_answer_length: None,
                tolerance: None,
            }));
        }
        cc_assessments.push(CcAssessment {
            identifier: idgen.gen_activity(ActivityKind::Feedback, &fb.id),
            title: truncate_text(&fb.name, MAX_TITLE_LENGTH),
            description: fb.intro.clone(),
            lock_at: fb.time_close,
            unlock_at: fb.time_open,
            allowed_attempts: if fb.multiple_submit { Some(-1) } else { None },
            scoring_policy: "keep_latest",
            access_code: None,
            ip_filter: None,
            shuffle_answers: None,
            time_limit: None,
            quiz_type: "survey",
            question_refs: Vec::new(),
            items,
        });
    }
    for qn in &course.questionnaires {
        let mut items = Vec::new();
        for q in &qn.questions {
            if q.deleted {
                continue;
            }
            let canvas_type = match q.type_id {
                1 | 4 | 6 => "multiple_choice_question",
                2 | 3 | 9 => "essay_question",
                5 => "multiple_answers_question",
                8 => "multiple_dropdowns_question",
                10 => "numerical_question",
                100 => "text_only_question",
                _ => continue,
            };
            let q_ident = idgen.unique_for(&q.id, "_questionnaire_question");
            let mut material = q.content.clone();
            let mut answers = Vec::new();
            let mut responses = Vec::new();
            let raw_choices: Vec<(String, String)> = if q.type_id == 1 {
                vec![("yes".into(), "Yes".into()), ("no".into(), "No".into())]
            } else {
                q.choices.clone()
            };
            if canvas_type == "multiple_dropdowns_question" {
                let scale = q.length.unwrap_or(5).max(1) as usize;
                let mut scale_choices: Vec<String> = (1..=scale).map(|i| i.to_string()).collect();
                if q.precise == 1 {
                    scale_choices.push("N/A".to_string());
                }
                for (aidx, (_cid, ctext)) in raw_choices.iter().enumerate() {
                    let rid = format!("response{}", aidx + 1);
                    material.push_str(&format!("<p>{ctext} [{rid}]</p>"));
                    let rchoices: Vec<(String, String)> = scale_choices
                        .iter()
                        .enumerate()
                        .map(|(cidx, txt)| (format!("{}_choice_{aidx}_{cidx}", q.id), txt.clone()))
                        .collect();
                    responses.push((rid, rchoices));
                }
            } else {
                for (cid, ctext) in raw_choices {
                    answers.push(M2Answer {
                        id: cid,
                        answer_text: ctext,
                        fraction: None,
                        feedback: None,
                        resp_ident: None,
                    });
                }
            }
            items.push(CcAssessItem::Question(CcQuestion {
                identifier: q_ident,
                original_identifier: None,
                bank_entry_id: None,
                assessment_question_identifierref: None,
                question_type: canvas_type.into(),
                title: truncate_text(&q.name, MAX_TITLE_LENGTH),
                points_possible: None,
                material,
                general_feedback: None,
                answers,
                matches: Vec::new(),
                tolerances: HashMap::new(),
                responses,
                dataset_definitions: Vec::new(),
                var_sets: Vec::new(),
                correct_answer_format: None,
                correct_answer_length: None,
                tolerance: None,
            }));
        }
        cc_assessments.push(CcAssessment {
            identifier: idgen.gen_activity(ActivityKind::Questionnaire, &qn.id),
            title: truncate_text(&qn.name, MAX_TITLE_LENGTH),
            description: qn.intro.clone(),
            lock_at: qn.close_date,
            unlock_at: qn.open_date,
            allowed_attempts: None,
            scoring_policy: "keep_latest",
            access_code: None,
            ip_filter: None,
            shuffle_answers: None,
            time_limit: None,
            quiz_type: "survey",
            question_refs: Vec::new(),
            items,
        });
    }

    // 6. Question Banks
    let mut cc_banks = Vec::new();
    for cat in &course.question_categories {
        let mut bank = CcQuestionBank {
            identifier: idgen.unique_for(&cat.id, "_question_bank"),
            title: truncate_text(&cat.name, MAX_TITLE_LENGTH),
            original_id: cat.id.clone(),
            parent_id: cat.parent.clone(),
            questions: Vec::new(),
            question_groups: Vec::new(),
            random_refs: Vec::new(),
        };
        for mq in &cat.questions {
            if mq.norm_type == "random" {
                bank.random_refs.push(mq.id.clone());
                continue;
            }
            if let Some(item) = convert_m2_question(mq, &mut idgen) {
                match item {
                    CcAssessItem::Question(q) => bank.questions.push(q),
                    CcAssessItem::Group(g) => bank.question_groups.push(g),
                }
            }
        }
        let sa_questions: Vec<CcQuestion> = bank
            .questions
            .iter()
            .filter(|q| q.question_type == "short_answer_question")
            .cloned()
            .collect();
        for g in &mut bank.question_groups {
            if g.group_type == Some("random_short_answer") {
                g.questions = sa_questions.clone();
            }
        }
        cc_banks.push(bank);
    }

    // 7. Section summary pages, Folders, Books, Labels, Glossaries
    for sec in &course.sections {
        if sec.has_summary() {
            cc_pages.push(CcPage {
                identifier: idgen.gen_activity(ActivityKind::Section, &sec.id),
                title: truncate_text(&sec.name, MAX_TITLE_LENGTH),
                workflow_state: wf_state(sec.visible),
                editing_roles: "teachers",
                body: sec.summary.clone().unwrap_or_default(),
                href: String::new(),
            });
        }
    }
    for folder in &course.folders {
        let mut ffiles: Vec<&M2File> = course
            .files
            .iter()
            .filter(|f| folder.file_ids.contains(&f.id))
            .collect();
        ffiles.sort_by(|a, b| {
            let ad = a.file_path.matches('/').count();
            let bd = b.file_path.matches('/').count();
            ad.cmp(&bd).then_with(|| {
                let ak = format!("{}{}", a.file_path.trim_start_matches('/'), a.file_name);
                let bk = format!("{}{}", b.file_path.trim_start_matches('/'), b.file_name);
                ak.cmp(&bk)
            })
        });
        let mut html = folder.intro.clone();
        html.push_str("<ul>\n");
        for f in ffiles {
            let label = format!("{}{}", f.file_path.trim_start_matches('/'), f.file_name);
            html.push_str(&format!(
                "<li><p><a href=\"@@PLUGINFILE@@{}{}\">{label}</a></p></li>\n",
                f.file_path, f.file_name
            ));
        }
        html.push_str("</ul>\n");
        cc_pages.push(CcPage {
            identifier: idgen.gen_activity(ActivityKind::Folder, &folder.id),
            title: folder.name.clone(),
            workflow_state: wf_state(folder.visible),
            editing_roles: "teachers",
            body: html.trim().to_string(),
            href: String::new(),
        });
    }
    for book in &course.books {
        let mut bpages = Vec::new();
        for ch in &book.chapters {
            bpages.push(CcPage {
                identifier: idgen.gen_activity(ActivityKind::BookChapter, &ch.id),
                title: truncate_text(&ch.title, MAX_TITLE_LENGTH),
                workflow_state: wf_state(book.visible),
                editing_roles: "teachers",
                body: ch.content.clone(),
                href: String::new(),
            });
        }
        if !book.intro.is_empty() {
            let mut btitle = truncate_text(&book.name, MAX_TITLE_LENGTH);
            if bpages.iter().any(|p| p.title == btitle) {
                btitle = format!("{} (Introduction)", truncate_text(&btitle, MAX_TITLE_LENGTH - 20));
            }
            bpages.insert(
                0,
                CcPage {
                    identifier: idgen.gen_activity(ActivityKind::Book, &book.id),
                    title: btitle,
                    workflow_state: wf_state(book.visible),
                    editing_roles: "teachers",
                    body: book.intro.clone(),
                    href: String::new(),
                },
            );
        }
        cc_pages.extend(bpages);
    }
    for label in &course.labels {
        let (title, to_page, _) = label.analyze();
        if to_page {
            cc_pages.push(CcPage {
                identifier: idgen.gen_activity(ActivityKind::Label, &label.id),
                title: truncate_text(&title, MAX_TITLE_LENGTH),
                workflow_state: wf_state(label.visible),
                editing_roles: "teachers",
                body: label.intro.clone(),
                href: String::new(),
            });
        }
    }
    for gl in &course.glossaries {
        let mut entries = gl.entries.clone();
        entries.sort_by_key(|e| e.concept.to_lowercase());
        let mut html = format!("<h2>{}</h2><dl>", gl.name);
        for e in &entries {
            html.push_str(&format!("<dt>{}</dt><dd>{}</dd>", e.concept, e.definition));
        }
        html.push_str("</dl>");
        cc_pages.push(CcPage {
            identifier: idgen.gen_activity(ActivityKind::Glossary, &gl.id),
            title: gl.name.clone(),
            workflow_state: wf_state(gl.visible),
            editing_roles: "teachers,students",
            body: html,
            href: String::new(),
        });
    }

    // Assign unique hrefs to all pages
    for page in &mut cc_pages {
        let uid = idgen.next_random();
        let slug = page_url_slug(&page.title);
        page.href = format!("wiki_content/{uid}/{slug}.html");
    }

    // 8. Canvas Modules from Sections
    let mut cc_modules = Vec::new();
    for sec in &course.sections {
        if sec.is_empty() {
            continue;
        }
        let mut items = Vec::new();
        if sec.has_summary() {
            items.push(CcModuleItem {
                identifier: idgen.next_random(),
                content_type: "WikiPage",
                workflow_state: wf_state(sec.visible),
                title: truncate_text(&sec.name, MAX_TITLE_LENGTH),
                indent: "0",
                identifierref: Some(idgen.get_activity(ActivityKind::Section, &sec.id)),
                url: None,
            });
        }
        for &(kind, idx) in &sec.activities {
            match kind {
                ActivityKind::Book => {
                    let b = &course.books[idx];
                    items.push(CcModuleItem {
                        identifier: idgen.next_random(),
                        content_type: "ContextModuleSubHeader",
                        workflow_state: wf_state(b.visible),
                        title: truncate_text(&b.name, MAX_TITLE_LENGTH),
                        indent: "0",
                        identifierref: None,
                        url: None,
                    });
                    if !b.intro.is_empty() {
                        items.push(CcModuleItem {
                            identifier: idgen.next_random(),
                            content_type: "WikiPage",
                            workflow_state: wf_state(b.visible),
                            title: "Introduction".into(),
                            indent: "1",
                            identifierref: Some(idgen.get_activity(ActivityKind::Book, &b.id)),
                            url: None,
                        });
                    }
                    for ch in &b.chapters {
                        items.push(CcModuleItem {
                            identifier: idgen.next_random(),
                            content_type: "WikiPage",
                            workflow_state: if ch.hidden { "unpublished" } else { "active" },
                            title: truncate_text(&ch.title, MAX_TITLE_LENGTH),
                            indent: if ch.subchapter { "2" } else { "1" },
                            identifierref: Some(
                                idgen.get_activity(ActivityKind::BookChapter, &ch.id),
                            ),
                            url: None,
                        });
                    }
                }
                ActivityKind::Label => {
                    let l = &course.labels[idx];
                    let (title, to_page, to_header) = l.analyze();
                    if to_page || to_header {
                        items.push(CcModuleItem {
                            identifier: idgen.next_random(),
                            content_type: if to_page {
                                "WikiPage"
                            } else {
                                "ContextModuleSubHeader"
                            },
                            workflow_state: wf_state(l.visible),
                            title: truncate_text(&title, MAX_TITLE_LENGTH),
                            indent: "0",
                            identifierref: if to_page {
                                Some(idgen.get_activity(ActivityKind::Label, &l.id))
                            } else {
                                None
                            },
                            url: None,
                        });
                    }
                }
                ActivityKind::ExternalUrl => {
                    let u = &course.external_urls[idx];
                    let mid = idgen.next_random();
                    let enc_url: String = u
                        .external_url
                        .chars()
                        .map(|c| {
                            if c.is_whitespace() {
                                "%20".to_string()
                            } else {
                                c.to_string()
                            }
                        })
                        .collect();
                    items.push(CcModuleItem {
                        identifier: mid.clone(),
                        content_type: "ExternalUrl",
                        workflow_state: wf_state(u.visible),
                        title: truncate_text(&u.name, MAX_TITLE_LENGTH),
                        indent: "0",
                        identifierref: Some(mid),
                        url: Some(enc_url),
                    });
                }
                ActivityKind::Lti => {
                    let l = &course.lti_links[idx];
                    let mid = idgen.next_random();
                    let enc_url: String = l
                        .url
                        .chars()
                        .map(|c| {
                            if c.is_whitespace() {
                                "%20".to_string()
                            } else {
                                c.to_string()
                            }
                        })
                        .collect();
                    items.push(CcModuleItem {
                        identifier: mid.clone(),
                        content_type: "ContextExternalTool",
                        workflow_state: wf_state(l.visible),
                        title: truncate_text(&l.name, MAX_TITLE_LENGTH),
                        indent: "0",
                        identifierref: Some(mid),
                        url: Some(enc_url),
                    });
                }
                ActivityKind::Resource => {
                    let r = &course.resources[idx];
                    items.push(CcModuleItem {
                        identifier: idgen.next_random(),
                        content_type: "Attachment",
                        workflow_state: wf_state(r.visible),
                        title: truncate_text(&r.name, MAX_TITLE_LENGTH),
                        indent: "0",
                        identifierref: r.file_content_hash.clone(),
                        url: None,
                    });
                }
                other => {
                    let (aid, name, vis) = match other {
                        ActivityKind::Page => {
                            let x = &course.pages[idx];
                            (x.id.as_str(), x.name.as_str(), x.visible)
                        }
                        ActivityKind::Wiki => {
                            let x = &course.wikis[idx];
                            (x.id.as_str(), x.name.as_str(), x.visible)
                        }
                        ActivityKind::Assignment => {
                            let x = &course.assignments[idx];
                            (x.id.as_str(), x.name.as_str(), x.visible)
                        }
                        ActivityKind::Folder => {
                            let x = &course.folders[idx];
                            (x.id.as_str(), x.name.as_str(), x.visible)
                        }
                        ActivityKind::Forum => {
                            let x = &course.forums[idx];
                            (x.id.as_str(), x.name.as_str(), x.visible)
                        }
                        ActivityKind::Quiz => {
                            let x = &course.quizzes[idx];
                            (x.id.as_str(), x.name.as_str(), x.visible)
                        }
                        ActivityKind::Choice => {
                            let x = &course.choices[idx];
                            (x.id.as_str(), x.name.as_str(), x.visible)
                        }
                        ActivityKind::Feedback => {
                            let x = &course.feedbacks[idx];
                            (x.id.as_str(), x.name.as_str(), x.visible)
                        }
                        ActivityKind::Questionnaire => {
                            let x = &course.questionnaires[idx];
                            (x.id.as_str(), x.name.as_str(), x.visible)
                        }
                        ActivityKind::Glossary => {
                            let x = &course.glossaries[idx];
                            (x.id.as_str(), x.name.as_str(), x.visible)
                        }
                        _ => continue,
                    };
                    items.push(CcModuleItem {
                        identifier: idgen.next_random(),
                        content_type: other.content_type(),
                        workflow_state: wf_state(vis),
                        title: truncate_text(name, MAX_TITLE_LENGTH),
                        indent: "0",
                        identifierref: Some(idgen.get_activity(other, aid)),
                        url: None,
                    });
                }
            }
        }
        let mut title = truncate_text(&sec.name, MAX_TITLE_LENGTH);
        if title.is_empty() {
            if items
                .first()
                .is_some_and(|it| it.content_type == "ContextModuleSubHeader")
            {
                title = items.remove(0).title;
            } else {
                title = "Untitled Module".to_string();
            }
        }
        cc_modules.push(CcModule {
            identifier: idgen.unique_for(&sec.id, "_module"),
            title,
            workflow_state: wf_state(sec.visible),
            items,
        });
    }

    // 9. Resolve duplicate page titles
    let existing_titles: HashSet<String> = cc_pages.iter().map(|p| p.title.clone()).collect();
    let mut groups: IndexMap<String, Vec<usize>> = IndexMap::new();
    for (idx, p) in cc_pages.iter().enumerate() {
        groups.entry(p.title.clone()).or_default().push(idx);
    }
    let find_mod_pos = |page_ident: &str| -> (usize, usize) {
        for (mi, m) in cc_modules.iter().enumerate() {
            for (ii, it) in m.items.iter().enumerate() {
                if it.identifierref.as_deref() == Some(page_ident) {
                    return (mi, ii);
                }
            }
        }
        (usize::MAX, usize::MAX)
    };
    for (_title, mut idxs) in groups {
        if idxs.len() <= 1 {
            continue;
        }
        idxs.sort_by_key(|&i| find_mod_pos(&cc_pages[i].identifier));
        for (rank, &pidx) in idxs.iter().enumerate().skip(1) {
            let mut num = rank + 1;
            let orig = cc_pages[pidx].title.clone();
            loop {
                let cand = format!("{orig}-{num}");
                if !existing_titles.contains(&cand) {
                    cc_pages[pidx].title = cand;
                    break;
                }
                num += 1;
            }
        }
    }

    // 10. HtmlConverter + CalculatedQuestion#post_process!
    let rewriter = HtmlRewriter::new(&cc_files, &course, &idgen.activity_map);
    for p in &mut cc_pages {
        p.body = rewriter.convert(&p.body);
    }
    for d in &mut cc_discussions {
        d.text = rewriter.convert(&d.text);
    }
    for a in &mut cc_assignments {
        a.body = rewriter.convert(&a.body);
    }
    let rewrite_q = |q: &mut CcQuestion| {
        q.material = rewriter.convert(&q.material);
        if let Some(ref fb) = q.general_feedback {
            q.general_feedback = Some(rewriter.convert(fb));
        }
        for ans in &mut q.answers {
            ans.answer_text = rewriter.convert(&ans.answer_text);
            if let Some(ref fb) = ans.feedback {
                ans.feedback = Some(rewriter.convert(fb));
            }
        }
        q.post_process_calculated();
    };
    for a in &mut cc_assessments {
        a.description = rewriter.convert(&a.description);
        for item in &mut a.items {
            match item {
                CcAssessItem::Question(q) => rewrite_q(q),
                CcAssessItem::Group(g) => {
                    for q in &mut g.questions {
                        rewrite_q(q);
                    }
                }
            }
        }
    }
    for bank in &mut cc_banks {
        for q in &mut bank.questions {
            rewrite_q(q);
        }
        for g in &mut bank.question_groups {
            for q in &mut g.questions {
                rewrite_q(q);
            }
        }
    }

    // 11. Assessment#resolve_question_references!
    for a in &mut cc_assessments {
        let mut random_bank_counts: IndexMap<usize, usize> = IndexMap::new();
        for qref in &a.question_refs {
            let mut found_q: Option<(usize, usize)> = None;
            let mut found_g: Option<(usize, usize)> = None;
            for (bi, bank) in cc_banks.iter().enumerate() {
                if let Some(ref qid) = qref.question {
                    if let Some(qi) = bank
                        .questions
                        .iter()
                        .position(|q| q.original_identifier.as_deref() == Some(qid.as_str()))
                    {
                        found_q = Some((bi, qi));
                        break;
                    }
                }
                if let Some(ref beid) = qref.bank_entry_id {
                    if let Some(qi) = bank
                        .questions
                        .iter()
                        .position(|q| q.bank_entry_id.as_deref() == Some(beid.as_str()))
                    {
                        found_q = Some((bi, qi));
                        break;
                    }
                }
                if let Some(ref qid) = qref.question {
                    if let Some(gi) = bank.question_groups.iter().position(|g| g.identifier == *qid) {
                        found_g = Some((bi, gi));
                        break;
                    }
                    if bank.random_refs.iter().any(|r| r == qid) {
                        *random_bank_counts.entry(bi).or_insert(0) += 1;
                        break;
                    }
                }
            }
            if let Some((bi, qi)) = found_q {
                let q = &mut cc_banks[bi].questions[qi];
                if q.assessment_question_identifierref.is_none() {
                    q.assessment_question_identifierref = Some(format!("question_{}", q.identifier));
                }
                let mut copy = q.clone();
                copy.identifier = format!("{}_copy", copy.identifier);
                if qref.grade.is_some() {
                    copy.points_possible = qref.grade.clone();
                }
                a.items.push(CcAssessItem::Question(copy));
            } else if let Some((bi, gi)) = found_g {
                let mut copy = cc_banks[bi].question_groups[gi].clone();
                if let Some(ref gr) = qref.grade {
                    if let Ok(gf) = gr.parse::<f64>() {
                        if copy.selection_number > 0 {
                            copy.points_per_item = Some(gf / copy.selection_number as f64);
                        }
                    }
                }
                a.items.push(CcAssessItem::Group(copy));
            }
        }
        for (bi, count) in random_bank_counts {
            let bank = &cc_banks[bi];
            let mut g_questions: Vec<CcQuestion> = bank
                .questions
                .iter()
                .map(|q| {
                    let mut c = q.clone();
                    c.identifier = format!("random_{}", c.identifier);
                    c
                })
                .collect();
            let mut visited = HashSet::new();
            for cbi in find_children_banks(&cc_banks, bi, &mut visited) {
                for q in &cc_banks[cbi].questions {
                    let mut c = q.clone();
                    c.identifier = format!("random_{}", c.identifier);
                    g_questions.push(c);
                }
            }
            a.items.push(CcAssessItem::Group(CcQuestionGroup {
                identifier: format!("{}{}_random_group", a.identifier, bank.identifier),
                title: None,
                selection_number: count,
                points_per_item: None,
                group_type: None,
                questions: g_questions,
            }));
        }
        // Remove standalone items whose original_identifier is already inside a QuestionGroup
        let group_orig_ids: HashSet<String> = a
            .items
            .iter()
            .filter_map(|it| match it {
                CcAssessItem::Group(g) => Some(g),
                _ => None,
            })
            .flat_map(|g| g.questions.iter())
            .filter_map(|q| q.original_identifier.clone())
            .collect();
        if !group_orig_ids.is_empty() {
            a.items.retain(|it| match it {
                CcAssessItem::Question(q) => !q
                    .original_identifier
                    .as_ref()
                    .is_some_and(|oid| group_orig_ids.contains(oid)),
                CcAssessItem::Group(_) => true,
            });
        }
    }

    // =====================================================================
    // Write Canvas CC ArchiveContents (`CartridgeCreator`)
    // =====================================================================
    let mut out_files: BTreeMap<String, Vec<u8>> = BTreeMap::new();
    let mut resources_xml = String::new();

    // course_settings/canvas_export.txt
    out_files.insert(
        "course_settings/canvas_export.txt".to_string(),
        b"Q: Why did the scarecrow win an award?\nA: Because he was out standing in his field!\n"
            .to_vec(),
    );

    // course_settings/course_settings.xml
    let mut cs_xml = format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n\
         <course identifier=\"{course_ident}_settings\" xmlns=\"http://canvas.instructure.com/xsd/cccv1p0\">\n\
         <title>{}</title>\n\
         <course_code>{}</course_code>\n",
        xml_escape(&course.fullname),
        xml_escape(&course.shortname)
    );
    if let Some(sd) = course.startdate {
        cs_xml.push_str(&format!("<start_at>{}</start_at>\n", ims_datetime(sd)));
    }
    cs_xml.push_str("<allow_student_discussion_topics>false</allow_student_discussion_topics>\n");
    cs_xml.push_str("<allow_student_wiki_edits>false</allow_student_wiki_edits>\n");
    cs_xml.push_str("<default_view>modules</default_view>\n</course>\n");
    out_files.insert("course_settings/course_settings.xml".to_string(), cs_xml.into_bytes());

    // course_settings/files_meta.xml
    out_files.insert(
        "course_settings/files_meta.xml".to_string(),
        b"<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<fileMeta xmlns=\"http://canvas.instructure.com/xsd/cccv1p0\"/>\n"
            .to_vec(),
    );

    // course_settings/module_meta.xml + organizations
    let mut mm_xml = String::from(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<modules xmlns=\"http://canvas.instructure.com/xsd/cccv1p0\">\n",
    );
    let mut org_xml = String::from("<organizations>");
    if !cc_modules.is_empty() {
        org_xml.push_str("<organization identifier=\"org_1\" structure=\"rooted-hierarchy\"><item identifier=\"LearningModules\">\n");
    }
    for (mpos, m) in cc_modules.iter().enumerate() {
        mm_xml.push_str(&format!(
            "<module identifier=\"{}\"><title>{}</title><workflow_state>{}</workflow_state><position>{mpos}</position><items>\n",
            xml_escape(&m.identifier),
            xml_escape(&m.title),
            m.workflow_state
        ));
        org_xml.push_str(&format!(
            "<item identifier=\"{}\"><title>{}</title>\n",
            xml_escape(&m.identifier),
            xml_escape(&m.title)
        ));
        for (ipos, it) in m.items.iter().enumerate() {
            mm_xml.push_str(&format!(
                "<item identifier=\"{}\"><content_type>{}</content_type><workflow_state>{}</workflow_state><title>{}</title><position>{ipos}</position><indent>{}</indent>",
                xml_escape(&it.identifier),
                it.content_type,
                it.workflow_state,
                xml_escape(&it.title),
                it.indent
            ));
            if let Some(ref iref) = it.identifierref {
                mm_xml.push_str(&format!("<identifierref>{}</identifierref>", xml_escape(iref)));
            }
            if let Some(ref url) = it.url {
                mm_xml.push_str(&format!("<url>{}</url>", xml_escape(url)));
            }
            mm_xml.push_str("</item>\n");
            if let Some(ref iref) = it.identifierref {
                org_xml.push_str(&format!(
                    "<item identifier=\"{}\" identifierref=\"{}\"><title>{}</title></item>\n",
                    xml_escape(&it.identifier),
                    xml_escape(iref),
                    xml_escape(&it.title)
                ));
            } else {
                org_xml.push_str(&format!(
                    "<item identifier=\"{}\"><title>{}</title></item>\n",
                    xml_escape(&it.identifier),
                    xml_escape(&it.title)
                ));
            }
        }
        mm_xml.push_str("</items></module>\n");
        org_xml.push_str("</item>\n");
    }
    mm_xml.push_str("</modules>\n");
    if !cc_modules.is_empty() {
        org_xml.push_str("</item></organization>");
    }
    org_xml.push_str("</organizations>\n");
    out_files.insert("course_settings/module_meta.xml".to_string(), mm_xml.into_bytes());

    // Course settings manifest resource
    resources_xml.push_str(&format!(
        "<resource identifier=\"{course_ident}_settings\" type=\"{LOR}\" href=\"course_settings/canvas_export.txt\">\n\
         <file href=\"course_settings/course_settings.xml\"/>\n"
    ));
    if !cc_modules.is_empty() {
        resources_xml.push_str("<file href=\"course_settings/module_meta.xml\"/>\n");
    }
    resources_xml.push_str("</resource>\n");

    // Copy files + manifest resources
    for f in &cc_files {
        if let Some(bytes) = archive.get_bytes(&f.file_location) {
            out_files.insert(f.href.clone(), bytes.to_vec());
        }
        resources_xml.push_str(&format!(
            "<resource identifier=\"{}\" type=\"{WEBCONTENT}\" href=\"{}\"><file href=\"{}\"/></resource>\n",
            xml_escape(&f.identifier),
            xml_escape(&f.href),
            xml_escape(&f.href)
        ));
    }

    // Pages
    for p in &cc_pages {
        resources_xml.push_str(&format!(
            "<resource identifier=\"{}\" type=\"{WEBCONTENT}\" href=\"{}\"><file href=\"{}\"/></resource>\n",
            xml_escape(&p.identifier),
            xml_escape(&p.href),
            xml_escape(&p.href)
        ));
        let html = format!(
            "<html>\n<head>\n<meta http-equiv=\"Content-Type\" content=\"text/html; charset=utf-8\">\n\
             <meta name=\"identifier\" content=\"{}\">\n\
             <meta name=\"editing_roles\" content=\"{}\">\n\
             <meta name=\"workflow_state\" content=\"{}\">\n\
             <title>{}</title>\n</head>\n<body>{}</body>\n</html>",
            xml_escape(&p.identifier),
            p.editing_roles,
            p.workflow_state,
            xml_escape(&p.title),
            p.body
        );
        out_files.insert(p.href.clone(), html.into_bytes());
    }

    // Discussions
    for d in &cc_discussions {
        let meta_ident = format!("{}_meta", d.identifier);
        let topic_href = format!("{}.xml", d.identifier);
        let meta_href = format!("{meta_ident}.xml");
        resources_xml.push_str(&format!(
            "<resource identifier=\"{}\" type=\"{DISCUSSION_TOPIC}\"><file href=\"{topic_href}\"/><dependency identifierref=\"{meta_ident}\"/></resource>\n\
             <resource identifier=\"{meta_ident}\" type=\"{LOR}\" href=\"{meta_href}\"><file href=\"{meta_href}\"/></resource>\n",
            xml_escape(&d.identifier)
        ));
        let txml = format!(
            "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n\
             <topic xmlns=\"http://www.imsglobal.org/xsd/imsccv1p1/imsdt_v1p1\">\n\
             <title>{}</title>\n\
             <text texttype=\"text/html\">{}</text>\n\
             </topic>\n",
            xml_escape(&d.title),
            xml_escape(&d.text)
        );
        out_files.insert(topic_href, txml.into_bytes());
        let mut mxml = format!(
            "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n\
             <topicMeta identifier=\"{meta_ident}\" xmlns=\"http://canvas.instructure.com/xsd/cccv1p0\">\n\
             <topic_id>{}</topic_id>\n\
             <title>{}</title>\n\
             <position/>\n\
             <type>{}</type>\n\
             <discussion_type>threaded</discussion_type>\n\
             <require_initial_post>{}</require_initial_post>\n\
             <workflow_state>{}</workflow_state>\n",
            xml_escape(&d.identifier),
            xml_escape(&d.title),
            if d.is_announcement { "announcement" } else { "topic" },
            d.require_initial_post,
            d.workflow_state
        );
        if let Some(pts) = d.points_possible {
            mxml.push_str(&format!(
                "<assignment identifier=\"{meta_ident}_assignment\"><title>{}</title><submission_types>discussion_topic</submission_types><grading_type>points</grading_type><points_possible>{pts}</points_possible></assignment>\n",
                xml_escape(&d.title)
            ));
        }
        mxml.push_str("</topicMeta>\n");
        out_files.insert(meta_href, mxml.into_bytes());
    }

    // Assignments
    for a in &cc_assignments {
        let mut suffix = cgi_escape(
            &a.title
                .to_lowercase()
                .chars()
                .map(|c| if c.is_whitespace() { '-' } else { c })
                .collect::<String>(),
        );
        if suffix.len() > 100 {
            suffix.truncate(100);
        }
        let html_href = format!("{}/assignment-{suffix}.html", a.identifier);
        let settings_href = format!("{}/assignment_settings.xml", a.identifier);
        resources_xml.push_str(&format!(
            "<resource identifier=\"{}\" type=\"{LOR}\" href=\"{}\"><file href=\"{}\"/><file href=\"{}\"/></resource>\n",
            xml_escape(&a.identifier),
            xml_escape(&html_href),
            xml_escape(&html_href),
            xml_escape(&settings_href)
        ));
        let html = format!(
            "<html>\n<head>\n<meta http-equiv=\"Content-Type\" content=\"text/html; charset=utf-8\">\n<title>Assignment: {}</title>\n</head>\n<body>{}</body>\n</html>",
            xml_escape(&a.title),
            a.body
        );
        out_files.insert(html_href, html.into_bytes());
        let mut sxml = format!(
            "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<assignment identifier=\"{}\" xmlns=\"http://canvas.instructure.com/xsd/cccv1p0\">\n<title>{}</title>\n",
            xml_escape(&a.identifier),
            xml_escape(&a.title)
        );
        if let Some(v) = a.due_at {
            sxml.push_str(&format!("<due_at>{}</due_at>\n", ims_datetime(v)));
        }
        if let Some(v) = a.lock_at {
            sxml.push_str(&format!("<lock_at>{}</lock_at>\n", ims_datetime(v)));
        }
        if let Some(v) = a.unlock_at {
            sxml.push_str(&format!("<unlock_at>{}</unlock_at>\n", ims_datetime(v)));
        }
        sxml.push_str(&format!("<workflow_state>{}</workflow_state>\n", a.workflow_state));
        if let Some(p) = a.points_possible {
            sxml.push_str(&format!("<points_possible>{p}</points_possible>\n"));
        }
        sxml.push_str(&format!("<grading_type>{}</grading_type>\n", a.grading_type));
        if !a.submission_types.is_empty() {
            sxml.push_str(&format!(
                "<submission_types>{}</submission_types>\n",
                a.submission_types.join(",")
            ));
        }
        if let Some(m) = a.muted {
            sxml.push_str(&format!("<muted>{m}</muted>\n"));
        }
        if let Some(ref url) = a.external_tool_url {
            sxml.push_str(&format!(
                "<external_tool_url>{}</external_tool_url>\n",
                xml_escape(url)
            ));
        }
        sxml.push_str("</assignment>\n");
        out_files.insert(settings_href, sxml.into_bytes());
    }

    // Question Banks (`non_cc_assessments/{id}.xml.qti`)
    for bank in &cc_banks {
        let href = format!("non_cc_assessments/{}.xml.qti", bank.identifier);
        let mut qti = format!(
            "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n\
             <questestinterop xmlns=\"http://www.imsglobal.org/xsd/ims_qtiasiv1p2\">\n\
             <objectbank ident=\"{}\">\n\
             <qtimetadata><qtimetadatafield><fieldlabel>bank_title</fieldlabel><fieldentry>{}</fieldentry></qtimetadatafield></qtimetadata>\n",
            xml_escape(&bank.identifier),
            xml_escape(&bank.title)
        );
        for q in &bank.questions {
            write_m2_question_xml(&mut qti, q);
        }
        qti.push_str("</objectbank></questestinterop>\n");
        out_files.insert(href, qti.into_bytes());
    }

    // Assessments
    for a in &cc_assessments {
        let meta_ident = format!("{}_meta", a.identifier);
        let meta_href = format!("{}/assessment_meta.xml", a.identifier);
        let qti_href = format!("non_cc_assessments/{}.xml.qti", a.identifier);
        resources_xml.push_str(&format!(
            "<resource identifier=\"{}\" type=\"{ASSESSMENT_TYPE}\"><dependency identifierref=\"{meta_ident}\"/></resource>\n\
             <resource identifier=\"{meta_ident}\" type=\"{LOR}\" href=\"{meta_href}\"><file href=\"{meta_href}\"/><file href=\"{qti_href}\"/></resource>\n",
            xml_escape(&a.identifier)
        ));
        let mut mxml = format!(
            "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<quiz identifier=\"{}\" xmlns=\"http://canvas.instructure.com/xsd/cccv1p0\">\n\
             <title>{}</title>\n\
             <description>{}</description>\n",
            xml_escape(&a.identifier),
            xml_escape(&a.title),
            xml_escape(&a.description)
        );
        if let Some(att) = a.allowed_attempts {
            mxml.push_str(&format!("<allowed_attempts>{att}</allowed_attempts>\n"));
        }
        mxml.push_str(&format!("<scoring_policy>{}</scoring_policy>\n", a.scoring_policy));
        if let Some(ref pw) = a.access_code {
            mxml.push_str(&format!("<access_code>{}</access_code>\n", xml_escape(pw)));
        }
        if let Some(ref sn) = a.ip_filter {
            mxml.push_str(&format!("<ip_filter>{}</ip_filter>\n", xml_escape(sn)));
        }
        if let Some(sa) = a.shuffle_answers {
            mxml.push_str(&format!("<shuffle_answers>{sa}</shuffle_answers>\n"));
        }
        if let Some(tl) = a.time_limit {
            mxml.push_str(&format!("<time_limit>{tl}</time_limit>\n"));
        }
        mxml.push_str(&format!("<quiz_type>{}</quiz_type>\n", a.quiz_type));
        if let Some(tc) = a.lock_at {
            mxml.push_str(&format!("<lock_at>{}</lock_at>\n", ims_datetime(tc)));
        }
        if let Some(to) = a.unlock_at {
            mxml.push_str(&format!("<unlock_at>{}</unlock_at>\n", ims_datetime(to)));
        }
        mxml.push_str("</quiz>\n");
        out_files.insert(meta_href, mxml.into_bytes());

        let mut qti = format!(
            "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n\
             <questestinterop xmlns=\"http://www.imsglobal.org/xsd/ims_qtiasiv1p2\">\n\
             <assessment title=\"{}\" ident=\"{}\">\n\
             <qtimetadata>\n\
             <qtimetadatafield><fieldlabel>qmd_timelimit</fieldlabel><fieldentry>{}</fieldentry></qtimetadatafield>\n\
             <qtimetadatafield><fieldlabel>cc_maxattempts</fieldlabel><fieldentry>{}</fieldentry></qtimetadatafield>\n\
             </qtimetadata>\n\
             <section ident=\"root_section\">\n",
            xml_escape(&a.title),
            xml_escape(&a.identifier),
            a.time_limit.map(|t| t.to_string()).unwrap_or_default(),
            a.allowed_attempts.map(|t| t.to_string()).unwrap_or_default()
        );
        for item in &a.items {
            match item {
                CcAssessItem::Question(q) => write_m2_question_xml(&mut qti, q),
                CcAssessItem::Group(g) => {
                    let t_attr = g
                        .title
                        .as_deref()
                        .map(|t| format!(" title=\"{}\"", xml_escape(t)))
                        .unwrap_or_default();
                    qti.push_str(&format!(
                        "<section{t_attr} ident=\"{}\">\n\
                         <selection_ordering><selection>\n\
                         <selection_number>{}</selection_number>\n",
                        xml_escape(&g.identifier),
                        g.selection_number
                    ));
                    if let Some(ppi) = g.points_per_item {
                        qti.push_str(&format!(
                            "<selection_extension><points_per_item>{ppi}</points_per_item></selection_extension>\n"
                        ));
                    }
                    qti.push_str("</selection></selection_ordering>\n");
                    for q in &g.questions {
                        write_m2_question_xml(&mut qti, q);
                    }
                    qti.push_str("</section>\n");
                }
            }
        }
        qti.push_str("</section></assessment></questestinterop>\n");
        out_files.insert(qti_href, qti.into_bytes());
    }

    // imsmanifest.xml
    let manifest_xml = format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n\
         <manifest identifier=\"{course_ident}\" \
         xmlns=\"http://www.imsglobal.org/xsd/imsccv1p1/imscp_v1p1\" \
         xmlns:lom=\"http://ltsc.ieee.org/xsd/imsccv1p1/LOM/resource\" \
         xmlns:lomimscc=\"http://ltsc.ieee.org/xsd/imsccv1p1/LOM/manifest\" \
         xmlns:xsi=\"http://www.w3.org/2001/XMLSchema-instance\">\n\
         <metadata><schema>IMS Common Cartridge</schema><schemaversion>1.1.0</schemaversion>\n\
         <lomimscc:lom><lomimscc:general><lomimscc:title><lomimscc:string>{}</lomimscc:string></lomimscc:title></lomimscc:general></lomimscc:lom>\n\
         </metadata>\n\
         {org_xml}\
         <resources>\n{resources_xml}</resources>\n\
         </manifest>\n",
        xml_escape(&course.fullname)
    );
    out_files.insert("imsmanifest.xml".to_string(), manifest_xml.into_bytes());

    Ok(ArchiveContents {
        files: out_files,
        filename: format!("{}.imscc", file_slug(&course.fullname)),
        warnings: archive.warnings.clone(),
    })
}
