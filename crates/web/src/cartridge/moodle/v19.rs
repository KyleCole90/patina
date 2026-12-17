//! Moodle 1.9 backup (`moodle.xml` + `course_files/*`) -> Canvas Common Cartridge
//! (`ArchiveContents`), matching `moodle2cc` gem v0.2.47 (`Moodle::Backup` + `Canvas::*`).

use super::*;
use crate::cartridge::convert::ArchiveContents;
use roxmltree::{Document, Node};
use std::collections::{BTreeMap, HashMap};

#[derive(Debug, Clone)]
struct M19Answer {
    id: String,
    text: String,
    fraction: Option<f64>,
    feedback: Option<String>,
}

#[derive(Debug, Clone)]
struct M19DatasetItem {
    number: i64,
    value: f64,
}

#[derive(Debug, Clone)]
struct M19DatasetDef {
    name: String,
    options: String,
    items: Vec<M19DatasetItem>,
}

#[derive(Debug, Clone)]
struct M19Calculation {
    tolerance: Option<f64>,
    correct_answer_length: Option<i64>,
    correct_answer_format: Option<i64>,
    dataset_definitions: Vec<M19DatasetDef>,
}

#[derive(Debug, Clone)]
struct M19Match {
    code: String,
    question_text: Option<String>,
    answer_text: String,
}

#[derive(Debug, Clone)]
struct M19Numerical {
    answer_id: String,
    tolerance: Option<f64>,
}

#[derive(Debug, Clone)]
struct M19Choice {
    id: String,
    content: String,
}

#[derive(Debug, Clone)]
struct M19Question {
    id: String,
    name: Option<String>,
    text: Option<String>,
    format: Option<i64>,
    content: Option<String>,
    length: Option<i64>,
    general_feedback: Option<String>,
    position: i64,
    qtype: Option<String>,
    type_id: Option<i64>,
    image: Option<String>,
    answers: Vec<M19Answer>,
    calculations: Vec<M19Calculation>,
    matches: Vec<M19Match>,
    numericals: Vec<M19Numerical>,
    choices: Vec<M19Choice>,
    category_id: Option<String>,
    grade: Option<i64>,
    instance_id: Option<String>,
}

#[derive(Debug, Clone)]
struct M19QuestionCategory {
    id: String,
    name: String,
    questions: Vec<M19Question>,
}

#[derive(Debug, Clone)]
struct M19QuestionInstance {
    id: String,
    question_id: String,
    grade: Option<i64>,
}

#[derive(Debug, Clone)]
struct M19WikiPage {
    page_name: String,
    version: i64,
    content: String,
}

#[derive(Debug, Clone)]
struct M19Option {
    id: String,
    text: String,
}

#[derive(Debug, Clone)]
struct M19Mod {
    id: String,
    mod_type: String,
    sub_type: Option<String>,
    name: String,
    description: Option<String>,
    summary: Option<String>,
    alltext: Option<String>,
    text: Option<String>,
    content: Option<String>,
    assignment_type: Option<String>,
    reference: Option<String>,
    intro: Option<String>,
    prevent_late: bool,
    grade: Option<i64>,
    var2: Option<i64>,
    nattachments: Option<i64>,
    nsassessments: Option<i64>,
    anonymous: Option<bool>,
    submission_end: Option<i64>,
    time_due: Option<i64>,
    time_available: Option<i64>,
    time_open: Option<i64>,
    time_close: Option<i64>,
    time_limit: Option<i64>,
    attempts_number: Option<i64>,
    grade_method: Option<i64>,
    password: Option<String>,
    subnet: Option<String>,
    shuffle_answers: Option<bool>,
    question_instances: Vec<M19QuestionInstance>,
    questions: Vec<M19Question>,
    pages: Vec<M19WikiPage>,
    options: Vec<M19Option>,
}

#[derive(Debug, Clone)]
struct M19SectionMod {
    id: String,
    instance_id: String,
    mod_type: String,
    added: Option<i64>,
    indent: i64,
}

#[derive(Debug, Clone)]
struct M19Section {
    id: String,
    number: i64,
    summary: Option<String>,
    mods: Vec<M19SectionMod>,
}

#[derive(Debug, Clone)]
struct M19GradeItem {
    item_instance: String,
    grade_max: Option<f64>,
}

#[derive(Debug, Clone)]
struct M19Course {
    id: String,
    fullname: String,
    shortname: String,
    startdate: i64,
    format: String,
    visible: bool,
    sections: Vec<M19Section>,
    mods: Vec<M19Mod>,
    grade_items: Vec<M19GradeItem>,
    question_categories: Vec<M19QuestionCategory>,
}

impl M19Course {
    fn format_label(&self) -> &'static str {
        match self.format.as_str() {
            "weeks" | "weekscss" => "Week",
            _ => "Topic",
        }
    }

    fn find_mod(&self, instance_id: &str, mod_type: &str) -> Option<&M19Mod> {
        self.mods
            .iter()
            .find(|m| m.id == instance_id && m.mod_type == mod_type)
    }

    fn find_section_mod(&self, mod_id: &str, mod_type: &str) -> Option<(&M19Section, &M19SectionMod)> {
        for sec in &self.sections {
            for sm in &sec.mods {
                if sm.instance_id == mod_id && sm.mod_type == mod_type {
                    return Some((sec, sm));
                }
            }
        }
        None
    }

    fn find_grade_item(&self, mod_id: &str) -> Option<&M19GradeItem> {
        self.grade_items.iter().find(|g| g.item_instance == mod_id)
    }

    fn find_question(&self, qid: &str) -> Option<(&M19QuestionCategory, &M19Question)> {
        for qc in &self.question_categories {
            for q in &qc.questions {
                if q.id == qid {
                    return Some((qc, q));
                }
            }
        }
        None
    }
}

fn parse_question(node: Node<'_, '_>, cat_id: Option<&str>) -> M19Question {
    let mut answers = Vec::new();
    if let Some(ans_wrap) = child_el(node, "ANSWERS") {
        for a in ans_wrap.children().filter(|n| n.is_element() && n.tag_name().name() == "ANSWER") {
            answers.push(M19Answer {
                id: child_text(a, "ID").unwrap_or_default().trim().to_string(),
                text: child_text(a, "ANSWER_TEXT").unwrap_or_default(),
                fraction: child_f64(a, "FRACTION"),
                feedback: child_text(a, "FEEDBACK"),
            });
        }
    }

    let mut calculations = Vec::new();
    for c in node.descendants().filter(|n| n.is_element() && n.tag_name().name() == "CALCULATED") {
        let mut ds_defs = Vec::new();
        for d in c
            .descendants()
            .filter(|n| n.is_element() && n.tag_name().name() == "DATASET_DEFINITION")
        {
            let mut items = Vec::new();
            for it in d
                .descendants()
                .filter(|n| n.is_element() && n.tag_name().name() == "DATASET_ITEM")
            {
                items.push(M19DatasetItem {
                    number: child_i64(it, "NUMBER").unwrap_or(0),
                    value: child_f64(it, "VALUE").unwrap_or(0.0),
                });
            }
            ds_defs.push(M19DatasetDef {
                name: child_text(d, "NAME").unwrap_or_default().trim().to_string(),
                options: child_text(d, "OPTIONS").unwrap_or_default().trim().to_string(),
                items,
            });
        }
        calculations.push(M19Calculation {
            tolerance: child_f64(c, "TOLERANCE"),
            correct_answer_length: child_i64(c, "CORRECTANSWERLENGTH"),
            correct_answer_format: child_i64(c, "CORRECTANSWERFORMAT"),
            dataset_definitions: ds_defs,
        });
    }

    let mut matches = Vec::new();
    for m in node.descendants().filter(|n| n.is_element() && n.tag_name().name() == "MATCH") {
        matches.push(M19Match {
            code: child_text(m, "CODE").unwrap_or_default().trim().to_string(),
            question_text: child_text(m, "QUESTIONTEXT"),
            answer_text: child_text(m, "ANSWERTEXT").unwrap_or_default(),
        });
    }

    let mut numericals = Vec::new();
    for nu in node.descendants().filter(|n| n.is_element() && n.tag_name().name() == "NUMERICAL") {
        numericals.push(M19Numerical {
            answer_id: child_text(nu, "ANSWER").unwrap_or_default().trim().to_string(),
            tolerance: child_f64(nu, "TOLERANCE"),
        });
    }

    let mut choices = Vec::new();
    for ch in node
        .descendants()
        .filter(|n| n.is_element() && n.tag_name().name() == "QUESTION_CHOICE")
    {
        choices.push(M19Choice {
            id: child_text(ch, "ID").unwrap_or_default().trim().to_string(),
            content: child_text(ch, "CONTENT").unwrap_or_default(),
        });
    }

    M19Question {
        id: child_text(node, "ID").unwrap_or_default().trim().to_string(),
        name: child_text(node, "NAME"),
        text: child_text(node, "QUESTIONTEXT"),
        format: child_i64(node, "QUESTIONTEXTFORMAT"),
        content: child_text(node, "CONTENT"),
        length: child_i64(node, "LENGTH"),
        general_feedback: child_text(node, "GENERALFEEDBACK"),
        position: child_i64(node, "POSITION").unwrap_or(0),
        qtype: child_text(node, "QTYPE").map(|s| s.trim().to_string()).filter(|s| !s.is_empty()),
        type_id: child_i64(node, "TYPE_ID"),
        image: child_text(node, "IMAGE"),
        answers,
        calculations,
        matches,
        numericals,
        choices,
        category_id: cat_id.map(String::from),
        grade: None,
        instance_id: None,
    }
}

fn parse_moodle_1_9(xml: &str) -> Result<M19Course, String> {
    let doc = Document::parse(xml).map_err(|e| format!("Failed to parse moodle.xml: {e}"))?;
    let root = doc.root_element();
    let course_node = child_el(root, "COURSE")
        .or_else(|| root.descendants().find(|n| n.is_element() && n.tag_name().name() == "COURSE"))
        .ok_or_else(|| "missing COURSE in moodle.xml".to_string())?;
    let header = child_el(course_node, "HEADER");

    let id = header
        .and_then(|h| child_text(h, "ID"))
        .unwrap_or_else(|| "1".into())
        .trim()
        .to_string();
    let fullname = header
        .and_then(|h| child_text(h, "FULLNAME"))
        .unwrap_or_default();
    let shortname = header
        .and_then(|h| child_text(h, "SHORTNAME"))
        .unwrap_or_default();
    let startdate = header.and_then(|h| child_i64(h, "STARTDATE")).unwrap_or(0);
    let format = header
        .and_then(|h| child_text(h, "FORMAT"))
        .unwrap_or_else(|| "topics".into())
        .trim()
        .to_string();
    let visible = header.map(|h| child_bool(h, "VISIBLE")).unwrap_or(true);

    let mut mods = Vec::new();
    if let Some(mods_node) = child_el(course_node, "MODULES") {
        for m in mods_node.children().filter(|n| n.is_element() && n.tag_name().name() == "MOD") {
            let mod_type = child_text(m, "MODTYPE")
                .unwrap_or_default()
                .trim()
                .to_string();
            let mut qis = Vec::new();
            if let Some(qis_node) = child_el(m, "QUESTION_INSTANCES") {
                for qi in qis_node
                    .children()
                    .filter(|n| n.is_element() && n.tag_name().name() == "QUESTION_INSTANCE")
                {
                    qis.push(M19QuestionInstance {
                        id: child_text(qi, "ID").unwrap_or_default().trim().to_string(),
                        question_id: child_text(qi, "QUESTION")
                            .unwrap_or_default()
                            .trim()
                            .to_string(),
                        grade: child_i64(qi, "GRADE"),
                    });
                }
            }
            let mut m_questions = Vec::new();
            for qn in m
                .descendants()
                .filter(|n| n.is_element() && n.tag_name().name() == "QUESTION")
            {
                // Skip <QUESTION> inside QUESTION_INSTANCE (text scalar, no ID child)
                if child_el(qn, "ID").is_some() {
                    m_questions.push(parse_question(qn, None));
                }
            }
            let mut pages = Vec::new();
            for pn in m.descendants().filter(|n| n.is_element() && n.tag_name().name() == "PAGE") {
                if let Some(pname) = child_text(pn, "PAGENAME") {
                    pages.push(M19WikiPage {
                        page_name: pname,
                        version: child_i64(pn, "VERSION").unwrap_or(0),
                        content: child_text(pn, "CONTENT").unwrap_or_default(),
                    });
                }
            }
            let mut options = Vec::new();
            if let Some(opts_node) = child_el(m, "OPTIONS") {
                for on in opts_node
                    .children()
                    .filter(|n| n.is_element() && n.tag_name().name() == "OPTION")
                {
                    options.push(M19Option {
                        id: child_text(on, "ID").unwrap_or_default().trim().to_string(),
                        text: child_text(on, "TEXT").unwrap_or_default(),
                    });
                }
            }
            mods.push(M19Mod {
                id: child_text(m, "ID").unwrap_or_default().trim().to_string(),
                mod_type,
                sub_type: child_text(m, "TYPE").map(|s| s.trim().to_string()),
                name: child_text(m, "NAME").unwrap_or_default(),
                description: child_text(m, "DESCRIPTION"),
                summary: child_text(m, "SUMMARY"),
                alltext: child_text(m, "ALLTEXT"),
                text: child_text(m, "TEXT"),
                content: child_text(m, "CONTENT"),
                assignment_type: child_text(m, "ASSIGNMENTTYPE").map(|s| s.trim().to_string()),
                reference: child_text(m, "REFERENCE"),
                intro: child_text(m, "INTRO"),
                prevent_late: child_bool(m, "PREVENTLATE"),
                grade: child_i64(m, "GRADE"),
                var2: child_i64(m, "VAR2"),
                nattachments: child_i64(m, "NATTACHMENTS"),
                nsassessments: child_i64(m, "NSASSESSMENTS"),
                anonymous: child_el(m, "ANONYMOUS").map(|_| child_bool(m, "ANONYMOUS")),
                submission_end: child_i64(m, "SUBMISSIONEND"),
                time_due: child_i64(m, "TIMEDUE"),
                time_available: child_i64(m, "TIMEAVAILABLE"),
                time_open: child_i64(m, "TIMEOPEN"),
                time_close: child_i64(m, "TIMECLOSE"),
                time_limit: child_i64(m, "TIMELIMIT"),
                attempts_number: child_i64(m, "ATTEMPTS_NUMBER"),
                grade_method: child_i64(m, "GRADEMETHOD"),
                password: child_text(m, "PASSWORD"),
                subnet: child_text(m, "SUBNET"),
                shuffle_answers: child_el(m, "SHUFFLEANSWERS")
                    .map(|_| child_bool(m, "SHUFFLEANSWERS")),
                question_instances: qis,
                questions: m_questions,
                pages,
                options,
            });
        }
    }

    let mut sections = Vec::new();
    if let Some(secs_node) = child_el(course_node, "SECTIONS") {
        for s in secs_node
            .children()
            .filter(|n| n.is_element() && n.tag_name().name() == "SECTION")
        {
            let sid = child_text(s, "ID").unwrap_or_default().trim().to_string();
            let number = child_i64(s, "NUMBER").unwrap_or(0);
            let summary = child_text(s, "SUMMARY");
            let mut smods = Vec::new();

            // Synthetic summary mod if summary is non-empty (matches Moodle::Section after_parse)
            if let Some(ref sum) = summary {
                if !sum.is_empty() {
                    let stripped = strip_html_text(sum).trim().to_string();
                    let sname = if stripped.chars().count() > 50 {
                        let prefix: String = stripped.chars().take(51).collect();
                        format!("{prefix}...")
                    } else {
                        stripped
                    };
                    let inst_id = format!("section_summary_instance_{sid}");
                    smods.push(M19SectionMod {
                        id: format!("section_summary_mod_{sid}"),
                        instance_id: inst_id.clone(),
                        mod_type: "summary".into(),
                        added: None,
                        indent: 0,
                    });
                    mods.push(M19Mod {
                        id: inst_id,
                        mod_type: "summary".into(),
                        sub_type: None,
                        name: sname,
                        description: None,
                        summary: None,
                        alltext: None,
                        text: None,
                        content: Some(sum.clone()),
                        assignment_type: None,
                        reference: None,
                        intro: None,
                        prevent_late: false,
                        grade: None,
                        var2: None,
                        nattachments: None,
                        nsassessments: None,
                        anonymous: None,
                        submission_end: None,
                        time_due: None,
                        time_available: None,
                        time_open: None,
                        time_close: None,
                        time_limit: None,
                        attempts_number: None,
                        grade_method: None,
                        password: None,
                        subnet: None,
                        shuffle_answers: None,
                        question_instances: Vec::new(),
                        questions: Vec::new(),
                        pages: Vec::new(),
                        options: Vec::new(),
                    });
                }
            }

            if let Some(sm_wrap) = child_el(s, "MODS") {
                for sm in sm_wrap
                    .children()
                    .filter(|n| n.is_element() && n.tag_name().name() == "MOD")
                {
                    smods.push(M19SectionMod {
                        id: child_text(sm, "ID").unwrap_or_default().trim().to_string(),
                        instance_id: child_text(sm, "INSTANCE")
                            .unwrap_or_default()
                            .trim()
                            .to_string(),
                        mod_type: child_text(sm, "TYPE")
                            .unwrap_or_default()
                            .trim()
                            .to_string(),
                        added: child_i64(sm, "ADDED"),
                        indent: child_i64(sm, "INDENT").unwrap_or(0),
                    });
                }
            }
            sections.push(M19Section {
                id: sid,
                number,
                summary,
                mods: smods,
            });
        }
    }

    let mut grade_items = Vec::new();
    if let Some(gb) = child_el(course_node, "GRADEBOOK") {
        if let Some(gis) = child_el(gb, "GRADE_ITEMS") {
            for gi in gis
                .children()
                .filter(|n| n.is_element() && n.tag_name().name() == "GRADE_ITEM")
            {
                grade_items.push(M19GradeItem {
                    item_instance: child_text(gi, "ITEMINSTANCE")
                        .unwrap_or_default()
                        .trim()
                        .to_string(),
                    grade_max: child_f64(gi, "GRADEMAX"),
                });
            }
        }
    }

    let mut question_categories = Vec::new();
    if let Some(qcs) = child_el(course_node, "QUESTION_CATEGORIES") {
        for qc in qcs
            .children()
            .filter(|n| n.is_element() && n.tag_name().name() == "QUESTION_CATEGORY")
        {
            let cid = child_text(qc, "ID").unwrap_or_default().trim().to_string();
            let cname = child_text(qc, "NAME").unwrap_or_default();
            let mut qs = Vec::new();
            if let Some(qwrap) = child_el(qc, "QUESTIONS") {
                for qn in qwrap
                    .children()
                    .filter(|n| n.is_element() && n.tag_name().name() == "QUESTION")
                {
                    qs.push(parse_question(qn, Some(&cid)));
                }
            }
            question_categories.push(M19QuestionCategory {
                id: cid,
                name: cname,
                questions: qs,
            });
        }
    }

    Ok(M19Course {
        id,
        fullname,
        shortname,
        startdate,
        format,
        visible,
        sections,
        mods,
        grade_items,
        question_categories,
    })
}

#[derive(Debug, Clone)]
enum ResourceKind {
    Assignment,
    DiscussionTopic,
    Assessment,
    Wiki,
    WebContent,
    WebLink { external: bool, url: String },
    Label { stripped_title: String },
}

fn classify_mod(m: &M19Mod) -> Option<ResourceKind> {
    match m.mod_type.as_str() {
        "assignment" | "workshop" => Some(ResourceKind::Assignment),
        "resource" => match m.sub_type.as_deref() {
            Some("file") => {
                if m.summary.as_deref().map(|s| !s.is_empty()).unwrap_or(false) {
                    Some(ResourceKind::WebContent)
                } else {
                    let url = m.reference.as_deref().unwrap_or("").trim().to_string();
                    let external = is_external_url(&url);
                    Some(ResourceKind::WebLink { external, url })
                }
            }
            Some("html") | Some("text") => Some(ResourceKind::WebContent),
            _ => None,
        },
        "forum" | "hsuforum" => Some(ResourceKind::DiscussionTopic),
        "quiz" | "questionnaire" | "choice" => Some(ResourceKind::Assessment),
        "wiki" => Some(ResourceKind::Wiki),
        "label" | "summary" => {
            let content = m.content.as_deref().unwrap_or("");
            let stripped = strip_html_text(content).trim().to_string();
            if html_has_rich_tags(content) || stripped.chars().count() > 200 {
                Some(ResourceKind::WebContent)
            } else {
                Some(ResourceKind::Label {
                    stripped_title: stripped,
                })
            }
        }
        _ => None,
    }
}

fn is_external_url(url: &str) -> bool {
    let u = url.trim();
    if let Some((scheme, _)) = u.split_once(':') {
        !scheme.is_empty()
            && scheme.bytes().next().is_some_and(|b| b.is_ascii_alphabetic())
            && scheme
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'+' | b'-' | b'.'))
    } else {
        false
    }
}

fn mod_key(m: &M19Mod) -> String {
    create_key(&format!("{}_{}", m.mod_type, m.id), "mod_")
}

fn resource_key(m: &M19Mod) -> String {
    create_key(&format!("{}_{}", m.mod_type, m.id), "resource_")
}

fn wiki_pages_for_mod(m: &M19Mod) -> Vec<(String, String, String, String)> {
    // Returns Vec<(title, body, href, ident)>
    let mut latest_ver: HashMap<&str, i64> = HashMap::new();
    for p in &m.pages {
        let e = latest_ver.entry(p.page_name.as_str()).or_insert(p.version);
        if p.version > *e {
            *e = p.version;
        }
    }
    let title_slug = file_slug(&m.name);
    let link_re = regex::Regex::new(r"\[(.*?)\]").unwrap();
    let wiki_token_escaped = cgi_escape(WIKI_TOKEN);
    let mut out = Vec::new();
    for p in &m.pages {
        if latest_ver.get(p.page_name.as_str()) == Some(&p.version) {
            let slug = format!("{title_slug}-{}", file_slug(&p.page_name));
            let href = format!("wiki_content/{slug}.html");
            let ident = create_key(&href, "");
            let body = link_re
                .replace_all(&p.content, |caps: &regex::Captures<'_>| {
                    let full = &caps[0];
                    let inner = &caps[1];
                    let lslug = format!("{title_slug}-{}", file_slug(full));
                    let lhref = format!("{wiki_token_escaped}/wiki/{lslug}");
                    format!(r#"<a href="{lhref}" title="{inner}">{inner}</a>"#)
                })
                .into_owned();
            out.push((p.page_name.clone(), body, href, ident));
        }
    }
    if out.is_empty() {
        let slug = file_slug(&m.name);
        let href = format!("wiki_content/{slug}.html");
        let ident = create_key(&href, "");
        let body = link_re
            .replace_all(m.summary.as_deref().unwrap_or(""), |caps: &regex::Captures<'_>| {
                let full = &caps[0];
                let inner = &caps[1];
                let lslug = format!("{title_slug}-{}", file_slug(full));
                let lhref = format!("{wiki_token_escaped}/wiki/{lslug}");
                format!(r#"<a href="{lhref}" title="{inner}">{inner}</a>"#)
            })
            .into_owned();
        out.push((m.name.clone(), body, href, ident));
    }
    out
}

fn resource_identifier_for_mod(m: &M19Mod, kind: &ResourceKind) -> String {
    match kind {
        ResourceKind::WebLink { external: false, url } => {
            create_key(&format!("web_resources/{url}"), "resource_")
        }
        ResourceKind::Wiki => {
            let pages = wiki_pages_for_mod(m);
            pages
                .iter()
                .find(|(t, _, _, _)| t.eq_ignore_ascii_case(&m.name))
                .or_else(|| pages.first())
                .map(|(_, _, _, id)| id.clone())
                .unwrap_or_else(|| resource_key(m))
        }
        _ => resource_key(m),
    }
}

fn qtype_1_9(q: &M19Question) -> Option<&'static str> {
    if let Some(ref qt) = q.qtype {
        match qt.as_str() {
            "calculated" => Some("calculated_question"),
            "description" => Some("text_only_question"),
            "essay" => Some("essay_question"),
            "match" => Some("matching_question"),
            "multianswer" => Some("embedded_answers_question"),
            "multichoice" => Some("multiple_choice_question"),
            "shortanswer" => Some("short_answer_question"),
            "numerical" => Some("numerical_question"),
            "truefalse" => Some("true_false_question"),
            "choice" => Some("multiple_choice_question"),
            _ => None,
        }
    } else if let Some(tid) = q.type_id {
        match tid {
            1 => Some("true_false_question"),
            2 | 3 | 9 => Some("essay_question"),
            4 | 6 => Some("multiple_choice_question"),
            5 => Some("multiple_answers_question"),
            8 => Some("multiple_dropdowns_question"),
            10 => Some("numerical_question"),
            100 => Some("text_only_question"),
            _ => None,
        }
    } else {
        None
    }
}

fn write_m19_question_xml(out: &mut String, q: &M19Question, assess_mod_type: Option<&str>) {
    let qtype = qtype_1_9(q).unwrap_or("");
    let prefix = assess_mod_type.map(|t| format!("{t}_")).unwrap_or_default();
    let ident = if let Some(ref iid) = q.instance_id {
        create_key(iid, &format!("{prefix}question_instance_"))
    } else {
        create_key(&q.id, &format!("{prefix}question_"))
    };
    let aq_ref = q
        .instance_id
        .as_ref()
        .map(|_| create_key(&q.id, &format!("{prefix}question_")));
    let title = html_unescape(&q.name.as_deref().unwrap_or("").replace(XML_NULL_VALUE, ""));

    // Build answers list (either from q.answers or q.choices)
    let mut answers: Vec<M19Answer> = if !q.answers.is_empty() {
        q.answers.clone()
    } else if !q.choices.is_empty() {
        q.choices
            .iter()
            .map(|c| M19Answer {
                id: c.id.clone(),
                text: c.content.clone(),
                fraction: None,
                feedback: None,
            })
            .collect()
    } else {
        Vec::new()
    };

    // Material
    let raw_mat = q
        .text
        .as_deref()
        .or(q.content.as_deref())
        .unwrap_or("");
    let brace_re = regex::Regex::new(r"\{(.*?)\}").unwrap();
    let mut material = brace_re.replace_all(raw_mat, "[$1]").into_owned();
    if let Some(ref img) = q.image {
        let trimmed = img.trim();
        if !trimmed.is_empty() {
            material.push_str(&format!(
                r#"<p><img src="{WEB_CONTENT_TOKEN}/{trimmed}" alt="{trimmed}"/></p>"#
            ));
        }
    }
    if q.format == Some(4) {
        material = markdown_to_html(&material);
    }
    material = convert_file_path_tokens(&material);
    for a in &mut answers {
        a.text = convert_file_path_tokens(&a.text);
    }

    // Multiple dropdowns special handling (Questionnaire Rate Scale 1..5)
    let mut responses: Vec<M19Answer> = Vec::new();
    if qtype == "multiple_dropdowns_question" && !answers.is_empty() {
        if let Some(len) = q.length.filter(|&l| l > 0) {
            let len_u = len as usize;
            let choices_slice = if len_u < answers.len() {
                &answers[..len_u]
            } else {
                &answers[..]
            };
            let starts_digit = |s: &str| s.chars().next().is_some_and(|c| c.is_ascii_digit());
            let choices = if len_u >= answers.len() || !choices_slice.iter().all(|a| starts_digit(&a.text)) {
                responses = answers.clone();
                (1..=len_u)
                    .map(|i| M19Answer {
                        id: i.to_string(),
                        text: i.to_string(),
                        fraction: None,
                        feedback: None,
                    })
                    .collect()
            } else {
                responses = answers[len_u..].to_vec();
                choices_slice.to_vec()
            };
            answers = choices;
            for (idx, resp) in responses.iter().enumerate() {
                material.push_str(&format!("\n{} [response{}]", resp.text, idx + 1));
            }
        }
    }

    // Matches
    let mut match_answers: IndexMap<String, String> = IndexMap::new();
    for m in &q.matches {
        match_answers.insert(m.code.clone(), m.answer_text.clone());
    }
    let valid_matches: Vec<&M19Match> = q
        .matches
        .iter()
        .filter(|m| m.question_text.as_deref().map(|t| !t.trim().is_empty()).unwrap_or(false))
        .collect();

    out.push_str(&format!(
        "<item title=\"{}\" ident=\"{}\">\n",
        xml_escape(&title),
        xml_escape(&ident)
    ));
    out.push_str("<itemmetadata><qtimetadata>\n");
    if !qtype.is_empty() {
        out.push_str(&format!(
            "<qtimetadatafield><fieldlabel>question_type</fieldlabel><fieldentry>{qtype}</fieldentry></qtimetadatafield>\n"
        ));
    }
    if let Some(pts) = q.grade {
        out.push_str(&format!(
            "<qtimetadatafield><fieldlabel>points_possible</fieldlabel><fieldentry>{pts}</fieldentry></qtimetadatafield>\n"
        ));
    }
    if let Some(ref aref) = aq_ref {
        out.push_str(&format!(
            "<qtimetadatafield><fieldlabel>assessment_question_identifierref</fieldlabel><fieldentry>{}</fieldentry></qtimetadatafield>\n",
            xml_escape(aref)
        ));
    }
    out.push_str("</qtimetadata></itemmetadata>\n");

    // Presentation
    out.push_str("<presentation>\n<material><mattext texttype=\"text/html\">");
    out.push_str(&xml_escape(&material));
    out.push_str("</mattext></material>\n");

    match qtype {
        "calculated_question" | "numerical_question" => {
            out.push_str("<response_str rcardinality=\"Single\" ident=\"response1\"><render_fib fibtype=\"Decimal\"><response_label ident=\"answer1\"/></render_fib></response_str>\n");
        }
        "essay_question" | "short_answer_question" | "embedded_answers_question" => {
            out.push_str("<response_str rcardinality=\"Single\" ident=\"response1\"><render_fib><response_label ident=\"answer1\" rshuffle=\"No\"/></render_fib></response_str>\n");
        }
        "matching_question" => {
            for m in &valid_matches {
                out.push_str(&format!(
                    "<response_lid ident=\"response_{}\"><material><mattext texttype=\"text/html\">{}</mattext></material><render_choice>",
                    xml_escape(&m.code),
                    xml_escape(m.question_text.as_deref().unwrap_or(""))
                ));
                for (aid, atxt) in &match_answers {
                    out.push_str(&format!(
                        "<response_label ident=\"{}\"><material><mattext>{}</mattext></material></response_label>",
                        xml_escape(aid),
                        xml_escape(atxt)
                    ));
                }
                out.push_str("</render_choice></response_lid>\n");
            }
        }
        "multiple_choice_question" | "true_false_question" => {
            out.push_str("<response_lid ident=\"response1\" rcardinality=\"Single\"><render_choice>");
            for a in &answers {
                out.push_str(&format!(
                    "<response_label ident=\"{}\"><material><mattext texttype=\"text/html\">{}</mattext></material></response_label>",
                    xml_escape(&a.id),
                    xml_escape(&a.text)
                ));
            }
            out.push_str("</render_choice></response_lid>\n");
        }
        "multiple_answers_question" => {
            out.push_str("<response_lid ident=\"response1\" rcardinality=\"Multiple\"><render_choice>");
            for a in &answers {
                out.push_str(&format!(
                    "<response_label ident=\"{}\"><material><mattext texttype=\"text/html\">{}</mattext></material></response_label>",
                    xml_escape(&a.id),
                    xml_escape(&a.text)
                ));
            }
            out.push_str("</render_choice></response_lid>\n");
        }
        "multiple_dropdowns_question" => {
            for (idx, _resp) in responses.iter().enumerate() {
                let rid = idx + 1;
                out.push_str(&format!(
                    "<response_lid ident=\"response_response{rid}\"><material><mattext>response{rid}</mattext></material><render_choice>"
                ));
                for a in &answers {
                    out.push_str(&format!(
                        "<response_label ident=\"{rid}{}\"><material><mattext texttype=\"text/html\">{}</mattext></material></response_label>",
                        xml_escape(&a.id),
                        xml_escape(&a.text)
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
    match qtype {
        "calculated_question" => {
            out.push_str("<respcondition title=\"correct\"><conditionvar><other/></conditionvar><setvar varname=\"SCORE\" action=\"Set\">100</setvar></respcondition>\n");
            out.push_str("<respcondition title=\"incorrect\"><conditionvar><other/></conditionvar><setvar varname=\"SCORE\" action=\"Set\">0</setvar></respcondition>\n");
        }
        "essay_question" | "embedded_answers_question" => {
            out.push_str("<respcondition continue=\"No\"><conditionvar><other/></conditionvar></respcondition>\n");
        }
        "matching_question" if !valid_matches.is_empty() => {
            let score = 100.0 / valid_matches.len() as f64;
            for m in &valid_matches {
                out.push_str(&format!(
                    "<respcondition><conditionvar><varequal respident=\"response_{}\">{}</varequal></conditionvar><setvar varname=\"SCORE\" action=\"Add\">{score:.2}</setvar></respcondition>\n",
                    xml_escape(&m.code),
                    xml_escape(&m.code)
                ));
            }
        }
        "multiple_choice_question" => {
            for a in &answers {
                if a.feedback.as_deref().map(|f| !f.trim().is_empty()).unwrap_or(false) {
                    out.push_str(&format!(
                        "<respcondition continue=\"Yes\"><conditionvar><varequal respident=\"response1\">{}</varequal></conditionvar><displayfeedback feedbacktype=\"Response\" linkrefid=\"{}_fb\"/></respcondition>\n",
                        xml_escape(&a.id),
                        xml_escape(&a.id)
                    ));
                }
            }
            for a in &answers {
                let sc = score_from_fraction(a.fraction);
                out.push_str(&format!(
                    "<respcondition continue=\"No\"><conditionvar><varequal respident=\"response1\">{}</varequal></conditionvar><setvar varname=\"SCORE\" action=\"Set\">{sc}</setvar></respcondition>\n",
                    xml_escape(&a.id)
                ));
            }
        }
        "multiple_answers_question" if !answers.is_empty() => {
            out.push_str("<respcondition continue=\"No\"><conditionvar><and>");
            out.push_str(&format!(
                "<varequal respident=\"response1\">{}</varequal>",
                xml_escape(&answers[0].id)
            ));
            for a in &answers[1..] {
                out.push_str(&format!(
                    "<not><varequal respident=\"response1\">{}</varequal></not>",
                    xml_escape(&a.id)
                ));
            }
            out.push_str("</and></conditionvar><setvar varname=\"SCORE\" action=\"Set\">100</setvar></respcondition>\n");
        }
        "multiple_dropdowns_question" if !responses.is_empty() && !answers.is_empty() => {
            let score = 100.0 / responses.len() as f64;
            let first_aid = &answers[0].id;
            for (idx, _resp) in responses.iter().enumerate() {
                let rid = idx + 1;
                out.push_str(&format!(
                    "<respcondition><conditionvar><varequal respident=\"response_response{rid}\">{rid}{}</varequal></conditionvar><setvar varname=\"SCORE\" action=\"Add\">{score:.2}</setvar></respcondition>\n",
                    xml_escape(first_aid)
                ));
            }
        }
        "numerical_question" => {
            for nu in &q.numericals {
                if let Some(ans) = answers.iter().find(|a| a.id == nu.answer_id) {
                    let val: f64 = ans.text.trim().parse().unwrap_or(0.0);
                    let tol = nu.tolerance.unwrap_or(0.0);
                    let sc = score_from_fraction(ans.fraction);
                    out.push_str(&format!(
                        "<respcondition continue=\"No\"><conditionvar><or><varequal respident=\"response1\">{}</varequal><and><vargte respident=\"response1\">{}</vargte><varlte respident=\"response1\">{}</varlte></and></or></conditionvar><setvar varname=\"SCORE\" action=\"Set\">{sc}</setvar>",
                        xml_escape(&ans.text),
                        val - tol,
                        val + tol
                    ));
                    if ans.feedback.as_deref().map(|f| !f.trim().is_empty()).unwrap_or(false) {
                        out.push_str(&format!(
                            "<displayfeedback feedbacktype=\"Response\" linkrefid=\"{}_fb\"/>",
                            xml_escape(&ans.id)
                        ));
                    }
                    out.push_str("</respcondition>\n");
                }
            }
        }
        "short_answer_question" => {
            for a in &answers {
                if a.feedback.as_deref().map(|f| !f.trim().is_empty()).unwrap_or(false) {
                    out.push_str(&format!(
                        "<respcondition continue=\"Yes\"><conditionvar><varequal respident=\"response1\">{}</varequal></conditionvar><displayfeedback feedbacktype=\"Response\" linkrefid=\"{}_fb\"/></respcondition>\n",
                        xml_escape(&a.text),
                        xml_escape(&a.id)
                    ));
                }
            }
            for a in &answers {
                let sc = score_from_fraction(a.fraction);
                out.push_str(&format!(
                    "<respcondition continue=\"No\"><conditionvar><varequal respident=\"response1\">{}</varequal></conditionvar><setvar varname=\"SCORE\" action=\"Set\">{sc}</setvar></respcondition>\n",
                    xml_escape(&a.text)
                ));
            }
        }
        "true_false_question" => {
            for a in &answers {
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

    // Feedback nodes
    if let Some(ref gfb) = q.general_feedback {
        out.push_str(&format!(
            "<itemfeedback ident=\"general_fb\"><flow_mat><material><mattext texttype=\"text/html\">{}</mattext></material></flow_mat></itemfeedback>\n",
            xml_escape(gfb)
        ));
    }
    if matches!(
        qtype,
        "multiple_choice_question"
            | "numerical_question"
            | "short_answer_question"
            | "true_false_question"
    ) {
        for a in &answers {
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

    // Calculated question extension
    if qtype == "calculated_question" {
        if let Some(calc) = q.calculations.first() {
            let dec_places = if calc.correct_answer_format == Some(1) {
                calc.correct_answer_length.unwrap_or(0)
            } else {
                0
            };
            out.push_str("<itemproc_extension><calculated>\n");
            if let Some(tol) = calc.tolerance {
                out.push_str(&format!("<answer_tolerance>{tol}</answer_tolerance>\n"));
            }
            out.push_str(&format!("<formulas decimal_places=\"{dec_places}\">"));
            for a in &answers {
                let f: String = a
                    .text
                    .chars()
                    .filter(|c| !matches!(c, '{' | '}' | ' ' | '\t' | '\n' | '\r'))
                    .collect();
                out.push_str(&format!("<formula>{}</formula>", xml_escape(&f)));
            }
            out.push_str("</formulas>\n<vars>");
            for ds in &calc.dataset_definitions {
                let parts: Vec<&str> = ds.options.split(':').collect();
                let min = parts.get(1).copied().unwrap_or("0");
                let max = parts.get(2).copied().unwrap_or("10");
                let scale = parts.get(3).copied().unwrap_or("0");
                out.push_str(&format!(
                    "<var name=\"{}\" scale=\"{}\"><min>{}</min><max>{}</max></var>",
                    xml_escape(&ds.name),
                    xml_escape(scale),
                    xml_escape(min),
                    xml_escape(max)
                ));
            }
            out.push_str("</vars>\n<var_sets>");
            let mut var_sets: Vec<IndexMap<String, f64>> = Vec::new();
            for ds in &calc.dataset_definitions {
                let mut items = ds.items.clone();
                items.sort_by_key(|it| it.number);
                for (idx, it) in items.iter().enumerate() {
                    if idx >= var_sets.len() {
                        var_sets.resize_with(idx + 1, IndexMap::new);
                    }
                    var_sets[idx].insert(ds.name.clone(), it.value);
                }
            }
            for vs in &var_sets {
                let mut sorted_keys: Vec<&String> = vs.keys().collect();
                sorted_keys.sort();
                let mut ident_str = String::new();
                for k in &sorted_keys {
                    ident_str.push_str(&vs[*k].to_string().replace('.', ""));
                }
                let answer_sum: f64 = vs.values().sum();
                out.push_str(&format!("<var_set ident=\"{}\">", xml_escape(&ident_str)));
                for (k, v) in vs {
                    out.push_str(&format!("<var name=\"{}\">{v}</var>", xml_escape(k)));
                }
                out.push_str(&format!("<answer>{answer_sum}</answer></var_set>"));
            }
            out.push_str("</var_sets>\n</calculated></itemproc_extension>\n");
        }
    }

    out.push_str("</item>\n");
}

pub fn build_canvas_cartridge(archive: &ArchiveContents) -> Result<ArchiveContents, String> {
    let xml = archive
        .get_text("moodle.xml")
        .ok_or_else(|| "missing moodle.xml".to_string())?;
    let course = parse_moodle_1_9(&xml)?;

    let mut files: BTreeMap<String, Vec<u8>> = BTreeMap::new();
    let mut resources_xml = String::new();

    // Copy course_files/* into web_resources/*
    let mut course_files: Vec<String> = Vec::new();
    for (path, bytes) in &archive.files {
        if let Some(rel) = path.strip_prefix("course_files/") {
            course_files.push(rel.to_string());
            files.insert(format!("web_resources/{rel}"), bytes.clone());
        }
    }
    course_files.sort();

    // 1. Course content resource + course_settings/*
    let syllabus_href = "course_settings/syllabus.html";
    let syllabus_res_id = create_key(syllabus_href, "resource_");
    resources_xml.push_str(&format!(
        "<resource intendeduse=\"syllabus\" href=\"{syllabus_href}\" type=\"{LOR}\" identifier=\"{syllabus_res_id}\">\n\
         <file href=\"course_settings/syllabus.html\"/>\n\
         <file href=\"course_settings/course_settings.xml\"/>\n\
         <file href=\"course_settings/files_meta.xml\"/>\n\
         <file href=\"course_settings/module_meta.xml\"/>\n\
         <file href=\"course_settings/assignment_groups.xml\"/>\n\
         </resource>\n"
    ));

    let syllabus_body = course
        .sections
        .first()
        .and_then(|s| s.summary.as_deref())
        .map(convert_file_path_tokens)
        .unwrap_or_default();
    files.insert(
        syllabus_href.to_string(),
        format!(
            "<html>\n<head>\n<meta http-equiv=\"Content-Type\" content=\"text/html; charset=utf-8\">\n<title>Syllabus</title>\n</head>\n<body>\n{syllabus_body}\n</body>\n</html>"
        )
        .into_bytes(),
    );

    let course_ident = create_key(&course.id, "course_");
    let start_at = ims_datetime(course.startdate);
    files.insert(
        "course_settings/course_settings.xml".to_string(),
        format!(
            "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n\
             <course identifier=\"{course_ident}\" xmlns=\"http://canvas.instructure.com/xsd/cccv1p0\">\n\
             <title>{}</title>\n\
             <course_code>{}</course_code>\n\
             <start_at>{start_at}</start_at>\n\
             <is_public>{}</is_public>\n\
             <license>private</license>\n\
             </course>\n",
            xml_escape(&course.fullname),
            xml_escape(&course.shortname),
            course.visible
        )
        .into_bytes(),
    );

    files.insert(
        "course_settings/files_meta.xml".to_string(),
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<filesMeta xmlns=\"http://canvas.instructure.com/xsd/cccv1p0\"/>\n"
            .as_bytes()
            .to_vec(),
    );

    // assignment_groups.xml
    let mut ag_xml = String::from(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<assignmentGroups xmlns=\"http://canvas.instructure.com/xsd/cccv1p0\">\n",
    );
    for sec in &course.sections {
        let has_asgn = sec.mods.iter().any(|sm| {
            course
                .find_mod(&sm.instance_id, &sm.mod_type)
                .is_some_and(|m| m.mod_type == "assignment" || m.mod_type == "workshop")
        });
        if has_asgn {
            let ag_id = create_key(&sec.id, "assignment_group_");
            ag_xml.push_str(&format!(
                "<assignmentGroup identifier=\"{ag_id}\"><title>Week {}</title></assignmentGroup>\n",
                sec.number
            ));
        }
    }
    ag_xml.push_str("</assignmentGroups>\n");
    files.insert("course_settings/assignment_groups.xml".to_string(), ag_xml.into_bytes());

    // module_meta.xml + organizations XML
    let mut mod_meta_xml = String::from(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<modules xmlns=\"http://canvas.instructure.com/xsd/cccv1p0\">\n",
    );
    let mut org_xml = String::from(
        "<organizations><organization identifier=\"org_1\" structure=\"rooted-hierarchy\"><item identifier=\"LearningModules\">\n",
    );
    for sec in &course.sections {
        if sec.mods.is_empty() {
            continue;
        }
        let sec_ident = create_key(&sec.id, "section_");
        let sec_title = format!("{} {}", course.format_label(), sec.number);
        mod_meta_xml.push_str(&format!(
            "<module identifier=\"{sec_ident}\"><title>{}</title><position>{}</position><require_sequential_progress>false</require_sequential_progress><items>\n",
            xml_escape(&sec_title),
            sec.number
        ));
        org_xml.push_str(&format!(
            "<item identifier=\"{sec_ident}\"><title>{}</title>\n",
            xml_escape(&sec_title)
        ));
        for (idx, sm) in sec.mods.iter().enumerate() {
            let Some(m) = course.find_mod(&sm.instance_id, &sm.mod_type) else {
                continue;
            };
            let Some(kind) = classify_mod(m) else {
                continue;
            };
            let item_ident = mod_key(m);
            let res_ident = resource_identifier_for_mod(m, &kind);
            let item_title = match &kind {
                ResourceKind::Label { stripped_title } => stripped_title.as_str(),
                _ => m.name.as_str(),
            };
            org_xml.push_str(&format!(
                "<item identifier=\"{item_ident}\" identifierref=\"{res_ident}\"><title>{}</title></item>\n",
                xml_escape(item_title)
            ));
            mod_meta_xml.push_str(&format!(
                "<item identifier=\"{item_ident}\"><title>{}</title><position>{idx}</position><new_tab></new_tab><indent>{}</indent>",
                xml_escape(item_title),
                sm.indent
            ));
            match &kind {
                ResourceKind::Assignment => {
                    mod_meta_xml.push_str(&format!(
                        "<content_type>Assignment</content_type><identifierref>{res_ident}</identifierref>"
                    ));
                }
                ResourceKind::DiscussionTopic => {
                    mod_meta_xml.push_str(&format!(
                        "<content_type>DiscussionTopic</content_type><identifierref>{res_ident}</identifierref>"
                    ));
                }
                ResourceKind::Assessment => {
                    mod_meta_xml.push_str(&format!(
                        "<content_type>Quiz</content_type><identifierref>{res_ident}</identifierref>"
                    ));
                }
                ResourceKind::Wiki | ResourceKind::WebContent => {
                    mod_meta_xml.push_str(&format!(
                        "<content_type>WikiPage</content_type><identifierref>{res_ident}</identifierref>"
                    ));
                }
                ResourceKind::WebLink { external, url } => {
                    mod_meta_xml.push_str(&format!("<identifierref>{res_ident}</identifierref>"));
                    if *external {
                        mod_meta_xml.push_str(&format!(
                            "<url>{}</url><content_type>ExternalUrl</content_type>",
                            xml_escape(url)
                        ));
                    } else {
                        mod_meta_xml.push_str("<content_type>Attachment</content_type>");
                    }
                }
                ResourceKind::Label { .. } => {
                    mod_meta_xml.push_str("<content_type>ContextModuleSubHeader</content_type>");
                }
            }
            mod_meta_xml.push_str("</item>\n");
        }
        mod_meta_xml.push_str("</items></module>\n");
        org_xml.push_str("</item>\n");
    }
    mod_meta_xml.push_str("</modules>\n");
    org_xml.push_str("</item></organization></organizations>\n");
    files.insert(
        "course_settings/module_meta.xml".to_string(),
        mod_meta_xml.into_bytes(),
    );

    // 2. Question Banks from QUESTION_CATEGORIES
    for qc in &course.question_categories {
        let bank_questions: Vec<&M19Question> = qc
            .questions
            .iter()
            .filter(|q| q.qtype.as_deref() != Some("random"))
            .collect();
        if bank_questions.is_empty() {
            continue;
        }
        let bank_ident = create_key(&qc.id, "objectbank_");
        let href = format!("non_cc_assessments/{bank_ident}.xml.qti");
        resources_xml.push_str(&format!(
            "<resource href=\"{href}\" type=\"{LOR}\" identifier=\"{bank_ident}\"><file href=\"{href}\"/></resource>\n"
        ));
        let mut qti = format!(
            "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n\
             <questestinterop xmlns=\"http://www.imsglobal.org/xsd/ims_qtiasiv1p2\">\n\
             <objectbank ident=\"{bank_ident}\">\n\
             <qtimetadata><qtimetadatafield><fieldlabel>bank_title</fieldlabel><fieldentry>{}</fieldentry></qtimetadatafield></qtimetadata>\n",
            xml_escape(&qc.name)
        );
        for q in bank_questions {
            write_m19_question_xml(&mut qti, q, None);
        }
        qti.push_str("</objectbank></questestinterop>\n");
        files.insert(href, qti.into_bytes());
    }

    // 3. Resources from course.mods
    let mut referenced_urls: Vec<String> = Vec::new();
    for (index, m) in course.mods.iter().enumerate() {
        let Some(kind) = classify_mod(m) else {
            continue;
        };
        let ident = resource_identifier_for_mod(m, &kind);
        match kind {
            ResourceKind::Assignment => {
                let rel_path = format!("{ident}/{}.html", file_slug(&m.name));
                let settings_href = format!("{ident}/assignment_settings.xml");
                resources_xml.push_str(&format!(
                    "<resource href=\"{rel_path}\" type=\"{LOR}\" identifier=\"{ident}\"><file href=\"{rel_path}\"/><file href=\"{settings_href}\"/></resource>\n"
                ));
                let body = convert_file_path_tokens(m.description.as_deref().unwrap_or(""));
                files.insert(
                    rel_path,
                    format!(
                        "<html>\n<head>\n<meta http-equiv=\"Content-Type\" content=\"text/html; charset=utf-8\">\n<title>Assignment: {}</title>\n</head>\n<body>\n{body}\n</body>\n</html>",
                        xml_escape(&m.name)
                    )
                    .into_bytes(),
                );

                let points = course
                    .find_grade_item(&m.id)
                    .and_then(|g| g.grade_max)
                    .or_else(|| m.grade.map(|g| g as f64));
                let mut due_at = None;
                let mut all_day = None;
                let mut all_day_date = None;
                let mut lock_at = None;
                let mut unlock_at = None;
                if let Some(td) = m.time_due.filter(|&t| t > 0) {
                    due_at = Some(ims_datetime(td));
                    let ad = is_all_day_utc(td);
                    all_day = Some(ad);
                    if ad {
                        all_day_date = Some(ims_date(td));
                    }
                    if m.prevent_late {
                        lock_at = due_at.clone();
                    }
                }
                if let Some(ta) = m.time_available.filter(|&t| t > 0) {
                    unlock_at = Some(ims_datetime(ta));
                }
                if let Some(se) = m.submission_end.filter(|&t| t > 0) {
                    due_at = Some(ims_datetime(se));
                }
                let sub_types = if m.mod_type == "assignment" {
                    match m.assignment_type.as_deref() {
                        Some("online") => "online_text_entry",
                        Some("upload") => {
                            if m.var2 == Some(1) {
                                "online_upload,online_text_entry"
                            } else {
                                "online_upload"
                            }
                        }
                        Some("uploadsingle") => "online_upload",
                        _ => "none",
                    }
                    .to_string()
                } else {
                    let mut v = vec!["online_text_entry"];
                    if m.nattachments.unwrap_or(0) > 0 {
                        v.insert(0, "online_upload");
                    }
                    v.join(",")
                };
                let is_workshop = m.mod_type == "workshop";
                let ag_ref = course
                    .find_section_mod(&m.id, &m.mod_type)
                    .map(|(sec, _)| create_key(&sec.id, "assignment_group_"));

                let mut sxml = format!(
                    "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<assignment identifier=\"{ident}\" xmlns=\"http://canvas.instructure.com/xsd/cccv1p0\">\n"
                );
                sxml.push_str(&format!("<title>{}</title>\n", xml_escape(&m.name)));
                if let Some(p) = points {
                    sxml.push_str(&format!("<points_possible>{p}</points_possible>\n"));
                }
                sxml.push_str("<grading_type>points</grading_type>\n");
                if let Some(v) = due_at {
                    sxml.push_str(&format!("<due_at>{v}</due_at>\n"));
                }
                if let Some(v) = lock_at {
                    sxml.push_str(&format!("<lock_at>{v}</lock_at>\n"));
                }
                if let Some(v) = unlock_at {
                    sxml.push_str(&format!("<unlock_at>{v}</unlock_at>\n"));
                }
                if let Some(v) = all_day {
                    sxml.push_str(&format!("<all_day>{v}</all_day>\n"));
                }
                if let Some(v) = all_day_date {
                    sxml.push_str(&format!("<all_day_date>{v}</all_day_date>\n"));
                }
                sxml.push_str(&format!("<submission_types>{sub_types}</submission_types>\n"));
                sxml.push_str(&format!("<position>{index}</position>\n"));
                sxml.push_str(&format!("<peer_reviews>{is_workshop}</peer_reviews>\n"));
                sxml.push_str(&format!(
                    "<automatic_peer_reviews>{is_workshop}</automatic_peer_reviews>\n"
                ));
                if let Some(prc) = m.nsassessments {
                    sxml.push_str(&format!("<peer_review_count>{prc}</peer_review_count>\n"));
                }
                if let Some(anon) = m.anonymous {
                    sxml.push_str(&format!(
                        "<anonymous_peer_reviews>{anon}</anonymous_peer_reviews>\n"
                    ));
                }
                if let Some(ag) = ag_ref {
                    sxml.push_str(&format!(
                        "<assignment_group_identifierref>{ag}</assignment_group_identifierref>\n"
                    ));
                }
                sxml.push_str("</assignment>\n");
                files.insert(settings_href, sxml.into_bytes());
            }
            ResourceKind::DiscussionTopic => {
                let meta_ident = create_key(&m.id, "topic_meta_");
                resources_xml.push_str(&format!(
                    "<resource type=\"{DISCUSSION_TOPIC}\" identifier=\"{ident}\"><file href=\"{ident}.xml\"/><dependency identifierref=\"{meta_ident}\"/></resource>\n\
                     <resource type=\"{LOR}\" identifier=\"{meta_ident}\" href=\"{meta_ident}.xml\"><file href=\"{meta_ident}.xml\"/></resource>\n"
                ));
                let text = convert_file_path_tokens(m.intro.as_deref().unwrap_or(""));
                let topic_xml = format!(
                    "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n\
                     <topicMeta identifier=\"{meta_ident}\" xmlns=\"http://www.imsglobal.org/xsd/imsccv1p1/imsdt_v1p1\">\n\
                     <title>{}</title>\n\
                     <text texttype=\"text/html\">{}</text>\n\
                     </topicMeta>\n",
                    xml_escape(&m.name),
                    xml_escape(&text)
                );
                files.insert(format!("{ident}.xml"), topic_xml.into_bytes());

                let posted_at = course
                    .find_section_mod(&m.id, &m.mod_type)
                    .and_then(|(_, sm)| sm.added)
                    .filter(|&a| a > 0)
                    .map(ims_datetime)
                    .unwrap_or_default();
                let meta_xml = format!(
                    "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n\
                     <topicMeta identifier=\"{meta_ident}\" xmlns=\"http://canvas.instructure.com/xsd/cccv1p0\">\n\
                     <topic_id>{ident}</topic_id>\n\
                     <title>{}</title>\n\
                     <posted_at>{posted_at}</posted_at>\n\
                     <position>{index}</position>\n\
                     <type>topic</type>\n\
                     </topicMeta>\n",
                    xml_escape(&m.name)
                );
                files.insert(format!("{meta_ident}.xml"), meta_xml.into_bytes());
            }
            ResourceKind::Assessment => {
                let non_cc_ident = create_key(&m.id, "non_cc_assessments_");
                let meta_href = format!("{ident}/assessment_meta.xml");
                let qti_href = format!("non_cc_assessments/{ident}.xml.qti");
                resources_xml.push_str(&format!(
                    "<resource identifier=\"{ident}\" type=\"{ASSESSMENT_TYPE}\"><dependency identifierref=\"{non_cc_ident}\"/></resource>\n\
                     <resource href=\"{meta_href}\" type=\"{LOR}\" identifier=\"{non_cc_ident}\"><file href=\"{meta_href}\"/><file href=\"{qti_href}\"/></resource>\n"
                ));

                let raw_desc = [
                    m.intro.as_deref(),
                    m.content.as_deref(),
                    m.text.as_deref(),
                    m.summary.as_deref(),
                ]
                .into_iter()
                .flatten()
                .find(|s| !s.is_empty())
                .unwrap_or("");
                let desc = convert_file_path_tokens(raw_desc);
                let scoring_policy = if m.grade_method == Some(4) {
                    "keep_latest"
                } else {
                    "keep_highest"
                };

                let mut mxml = format!(
                    "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<quiz identifier=\"{ident}\" xmlns=\"http://canvas.instructure.com/xsd/cccv1p0\">\n"
                );
                mxml.push_str(&format!("<title>{}</title>\n", xml_escape(&m.name)));
                mxml.push_str(&format!("<description>{}</description>\n", xml_escape(&desc)));
                if let Some(tc) = m.time_close.filter(|&t| t > 0) {
                    mxml.push_str(&format!("<lock_at>{}</lock_at>\n", ims_datetime(tc)));
                }
                if let Some(to) = m.time_open.filter(|&t| t > 0) {
                    mxml.push_str(&format!("<unlock_at>{}</unlock_at>\n", ims_datetime(to)));
                }
                if let Some(att) = m.attempts_number {
                    mxml.push_str(&format!("<allowed_attempts>{att}</allowed_attempts>\n"));
                }
                mxml.push_str(&format!("<scoring_policy>{scoring_policy}</scoring_policy>\n"));
                if let Some(ref pw) = m.password {
                    mxml.push_str(&format!("<access_code>{}</access_code>\n", xml_escape(pw)));
                }
                if let Some(ref sn) = m.subnet {
                    mxml.push_str(&format!("<ip_filter>{}</ip_filter>\n", xml_escape(sn)));
                }
                if let Some(sa) = m.shuffle_answers {
                    mxml.push_str(&format!("<shuffle_answers>{sa}</shuffle_answers>\n"));
                }
                if let Some(tl) = m.time_limit {
                    mxml.push_str(&format!("<time_limit>{tl}</time_limit>\n"));
                }
                if m.mod_type != "quiz" {
                    mxml.push_str("<quiz_type>survey</quiz_type>\n");
                }
                mxml.push_str("</quiz>\n");
                files.insert(meta_href, mxml.into_bytes());

                // Build questions / groups for this assessment
                enum AssessItem {
                    Question(M19Question),
                    Group {
                        id: usize,
                        sourcebank_ref: String,
                        selection_number: usize,
                        points_per_item: i64,
                    },
                }
                let mut items: Vec<AssessItem> = Vec::new();
                if m.mod_type == "questionnaire" {
                    let mut qs = m.questions.clone();
                    qs.sort_by_key(|q| q.position);
                    for q in qs {
                        items.push(AssessItem::Question(q));
                    }
                } else if m.mod_type == "choice" {
                    let q = M19Question {
                        id: format!("choice_question_{}", m.id),
                        name: Some(m.name.clone()),
                        text: m.text.clone(),
                        format: None,
                        content: None,
                        length: None,
                        general_feedback: None,
                        position: 0,
                        qtype: Some("choice".into()),
                        type_id: None,
                        image: None,
                        answers: m
                            .options
                            .iter()
                            .map(|o| M19Answer {
                                id: o.id.clone(),
                                text: o.text.clone(),
                                fraction: None,
                                feedback: None,
                            })
                            .collect(),
                        calculations: Vec::new(),
                        matches: Vec::new(),
                        numericals: Vec::new(),
                        choices: Vec::new(),
                        category_id: None,
                        grade: Some(1),
                        instance_id: None,
                    };
                    items.push(AssessItem::Question(q));
                } else {
                    for qi in &m.question_instances {
                        let Some((qc, q_ref)) = course.find_question(&qi.question_id) else {
                            continue;
                        };
                        let mut q = q_ref.clone();
                        q.grade = qi.grade;
                        q.instance_id = Some(qi.id.clone());
                        if q.qtype.as_deref() == Some("random") {
                            let bank_ref = create_key(&qc.id, "objectbank_");
                            let pts = qi.grade.unwrap_or(1);
                            if let Some(AssessItem::Group {
                                sourcebank_ref,
                                selection_number,
                                points_per_item,
                                ..
                            }) = items.last_mut()
                            {
                                if *sourcebank_ref == bank_ref && *points_per_item == pts {
                                    *selection_number += 1;
                                    continue;
                                }
                            }
                            let next_id = items
                                .iter()
                                .filter(|i| matches!(i, AssessItem::Group { .. }))
                                .count()
                                + 1;
                            items.push(AssessItem::Group {
                                id: next_id,
                                sourcebank_ref: bank_ref,
                                selection_number: 1,
                                points_per_item: pts,
                            });
                        } else {
                            items.push(AssessItem::Question(q));
                        }
                    }
                }

                let mut qti = format!(
                    "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n\
                     <questestinterop xmlns=\"http://www.imsglobal.org/xsd/ims_qtiasiv1p2\">\n\
                     <assessment title=\"{}\" ident=\"{ident}\">\n\
                     <qtimetadata>\n\
                     <qtimetadatafield><fieldlabel>qmd_timelimit</fieldlabel><fieldentry>{}</fieldentry></qtimetadatafield>\n\
                     <qtimetadatafield><fieldlabel>cc_maxattempts</fieldlabel><fieldentry>{}</fieldentry></qtimetadatafield>\n\
                     </qtimetadata>\n\
                     <section ident=\"root_section\">\n",
                    xml_escape(&m.name),
                    m.time_limit.map(|t| t.to_string()).unwrap_or_default(),
                    m.attempts_number.map(|a| a.to_string()).unwrap_or_default()
                );
                for it in &items {
                    match it {
                        AssessItem::Question(q) => {
                            write_m19_question_xml(&mut qti, q, Some(&m.mod_type));
                        }
                        AssessItem::Group {
                            id,
                            sourcebank_ref,
                            selection_number,
                            points_per_item,
                        } => {
                            let gident = create_key(&id.to_string(), "question_group_");
                            qti.push_str(&format!(
                                "<section title=\"Group {id}\" ident=\"{gident}\">\n\
                                 <selection_ordering><selection>\n\
                                 <sourcebank_ref>{sourcebank_ref}</sourcebank_ref>\n\
                                 <selection_number>{selection_number}</selection_number>\n\
                                 <selection_extension><points_per_item>{points_per_item}</points_per_item></selection_extension>\n\
                                 </selection></selection_ordering></section>\n"
                            ));
                        }
                    }
                }
                qti.push_str("</section></assessment></questestinterop>\n");
                files.insert(qti_href, qti.into_bytes());
            }
            ResourceKind::Wiki => {
                for (ptitle, pbody, phref, pident) in wiki_pages_for_mod(m) {
                    resources_xml.push_str(&format!(
                        "<resource href=\"{phref}\" type=\"{WEBCONTENT}\" identifier=\"{pident}\"><file href=\"{phref}\"/></resource>\n"
                    ));
                    files.insert(
                        phref,
                        format!(
                            "<html>\n<head>\n<meta http-equiv=\"Content-Type\" content=\"text/html; charset=utf-8\">\n<title>{}</title>\n<meta name=\"identifier\" content=\"{pident}\"/>\n</head>\n<body>\n{pbody}\n</body>\n</html>",
                            xml_escape(&ptitle)
                        )
                        .into_bytes(),
                    );
                }
            }
            ResourceKind::WebContent => {
                let rel_path = format!("wiki_content/{}.html", file_slug(&m.name));
                let mut body = m.alltext.clone().unwrap_or_default();
                if body.is_empty() {
                    body = m.content.clone().unwrap_or_default();
                }
                if body.is_empty() {
                    if let Some(ref sum) = m.summary {
                        body = sum.clone();
                        let url = m.reference.as_deref().unwrap_or("").trim();
                        let stripped_proto = url
                            .strip_prefix("https://")
                            .or_else(|| url.strip_prefix("http://"))
                            .unwrap_or(url);
                        if !stripped_proto.is_empty() {
                            body.push_str(&format!(
                                "<p><a href=\"{}\" title=\"{}\">{}</a></p>",
                                xml_escape(url),
                                xml_escape(&m.name),
                                m.name
                            ));
                        }
                    }
                }
                body = convert_file_path_tokens(&body);
                resources_xml.push_str(&format!(
                    "<resource type=\"{WEBCONTENT}\" identifier=\"{ident}\" href=\"{rel_path}\"><file href=\"{rel_path}\"/></resource>\n"
                ));
                files.insert(
                    rel_path,
                    format!(
                        "<html>\n<head>\n<meta http-equiv=\"Content-Type\" content=\"text/html; charset=utf-8\">\n<title>{}</title>\n<meta name=\"identifier\" content=\"{ident}\"/>\n</head>\n<body>\n{body}\n</body>\n</html>",
                        xml_escape(&m.name)
                    )
                    .into_bytes(),
                );
            }
            ResourceKind::WebLink { external, url } => {
                referenced_urls.push(url.clone());
                if external {
                    let href = format!("{ident}.xml");
                    resources_xml.push_str(&format!(
                        "<resource type=\"{WEB_LINK}\" identifier=\"{ident}\"><file href=\"{href}\"/></resource>\n"
                    ));
                    let wl_xml = format!(
                        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n\
                         <webLink identifier=\"{ident}\" xmlns=\"http://www.imsglobal.org/xsd/imsccv1p1/imswl_v1p1\">\n\
                         <title>{}</title>\n\
                         <url href=\"{}\"/>\n\
                         </webLink>\n",
                        xml_escape(&m.name),
                        xml_escape(&url)
                    );
                    files.insert(href, wl_xml.into_bytes());
                } else {
                    let href = format!("web_resources/{url}");
                    resources_xml.push_str(&format!(
                        "<resource type=\"{WEBCONTENT}\" href=\"{}\" identifier=\"{ident}\"><file href=\"{}\"/></resource>\n",
                        xml_escape(&href),
                        xml_escape(&href)
                    ));
                }
            }
            ResourceKind::Label { .. } => {}
        }
    }

    // 4. Unreferenced course_files/*
    for file in &course_files {
        if !referenced_urls.iter().any(|u| u == file) {
            let href = format!("web_resources/{file}");
            let ident = create_key(&href, "resource_");
            resources_xml.push_str(&format!(
                "<resource type=\"{WEBCONTENT}\" href=\"{}\" identifier=\"{ident}\"><file href=\"{}\"/></resource>\n",
                xml_escape(&href),
                xml_escape(&href)
            ));
        }
    }

    // 5. imsmanifest.xml
    let manifest_ident = create_key(&course.id, "common_cartridge_");
    let manifest_xml = format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n\
         <manifest identifier=\"{manifest_ident}\" \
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
    files.insert("imsmanifest.xml".to_string(), manifest_xml.into_bytes());

    Ok(ArchiveContents {
        files,
        filename: format!("{}.imscc", file_slug(&course.fullname)),
        warnings: archive.warnings.clone(),
    })
}
