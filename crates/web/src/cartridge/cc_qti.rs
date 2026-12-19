//! `CC::Qti::QtiGenerator` and `CC::Qti::QtiItems`: classic quiz and
//! question bank QTI, written byte for byte as Rails' Builder does.
use super::bx::{Bx, rf};
use canvas_jobs::worker::JobError;
use serde_json::{Map, Value as V};
use sqlx::{PgPool, Row};
use std::collections::HashMap;

const CC_SUPPORTED_TYPES: [&str; 5] = [
    "multiple_choice_question",
    "multiple_answers_question",
    "true_false_question",
    "short_answer_question",
    "essay_question",
];

fn cc_profile(t: &str) -> Option<&'static str> {
    Some(match t {
        "multiple_choice_question" => "cc.multiple_choice.v0p1",
        "multiple_answers_question" => "cc.multiple_response.v0p1",
        "true_false_question" => "cc.true_false.v0p1",
        "short_answer_question" => "cc.fib.v0p1",
        "essay_question" => "cc.essay.v0p1",
        _ => return None,
    })
}

const MULTI_ANSWER_TYPES: [&str; 3] = ["matching_question", "multiple_dropdowns_question", "fill_in_multiple_blanks_question"];

/// Ruby `to_s` of a JSON-decoded YAML value; nil is `None`.
pub(super) fn vs(v: Option<&V>) -> Option<String> {
    match v? {
        V::Null => None,
        V::String(s) => Some(s.clone()),
        V::Bool(b) => Some(b.to_string()),
        V::Number(n) => Some(match n.as_i64() {
            Some(i) => i.to_string(),
            None => match n.as_u64() {
                Some(u) => u.to_string(),
                None => rf(n.as_f64().unwrap_or(0.0)),
            },
        }),
        other => Some(other.to_string()),
    }
}

/// `Object#present?`
fn present(v: Option<&V>) -> bool {
    match v {
        None | Some(V::Null) | Some(V::Bool(false)) => false,
        Some(V::String(s)) => !s.trim().is_empty(),
        Some(V::Array(a)) => !a.is_empty(),
        Some(V::Object(o)) => !o.is_empty(),
        _ => true,
    }
}

fn blank(v: Option<&V>) -> bool {
    !present(v)
}

/// Ruby `to_i` (String#to_i reads a leading integer).
fn to_i(v: Option<&V>) -> i64 {
    match v {
        Some(V::Number(n)) => n.as_i64().unwrap_or_else(|| n.as_f64().unwrap_or(0.0) as i64),
        Some(V::String(s)) => {
            let t = s.trim_start();
            let (sign, rest) = match t.strip_prefix('-') {
                Some(r) => (-1, r),
                None => (1, t.strip_prefix('+').unwrap_or(t)),
            };
            let digits: String = rest.chars().take_while(|c| c.is_ascii_digit() || *c == '_').filter(|c| *c != '_').collect();
            sign * digits.parse::<i64>().unwrap_or(0)
        }
        Some(V::Bool(_)) | None | Some(V::Null) => 0,
        _ => 0,
    }
}

fn get<'a>(q: &'a Map<String, V>, k: &str) -> Option<&'a V> {
    q.get(k)
}

/// A decimal kept exactly as `BigDecimal(x.to_s)` does: mantissa and scale.
#[derive(Clone, Copy)]
struct Dec {
    m: i128,
    scale: u32,
}

impl Dec {
    fn parse(s: &str) -> Option<Dec> {
        let s = s.trim();
        let (mant, exp) = match s.find(['e', 'E']) {
            Some(i) => (&s[..i], s[i + 1..].parse::<i32>().ok()?),
            None => (s, 0),
        };
        let neg = mant.starts_with('-');
        let mant = mant.trim_start_matches(['-', '+']);
        let (int, frac) = mant.split_once('.').unwrap_or((mant, ""));
        let digits = format!("{int}{frac}");
        let mut m: i128 = if digits.is_empty() { 0 } else { digits.parse().ok()? };
        let mut scale = frac.len() as i32 - exp;
        while scale < 0 {
            m *= 10;
            scale += 1;
        }
        if neg {
            m = -m;
        }
        Some(Dec { m, scale: scale as u32 })
    }

    fn align(a: Dec, b: Dec) -> (i128, i128, u32) {
        let s = a.scale.max(b.scale);
        (a.m * 10i128.pow(s - a.scale), b.m * 10i128.pow(s - b.scale), s)
    }

    fn add(self, o: Dec) -> Dec {
        let (a, b, s) = Dec::align(self, o);
        Dec { m: a + b, scale: s }
    }

    fn sub(self, o: Dec) -> Dec {
        let (a, b, s) = Dec::align(self, o);
        Dec { m: a - b, scale: s }
    }

    fn to_f(self) -> f64 {
        self.plain().parse().unwrap_or(0.0)
    }

    fn plain(self) -> String {
        let neg = self.m < 0;
        let digits = self.m.unsigned_abs().to_string();
        let s = self.scale as usize;
        let body = if s == 0 {
            digits
        } else if digits.len() > s {
            format!("{}.{}", &digits[..digits.len() - s], &digits[digits.len() - s..])
        } else {
            format!("0.{}{}", "0".repeat(s - digits.len()), digits)
        };
        if neg { format!("-{body}") } else { body }
    }

    /// `BigDecimal#to_s`: `0.DIGITSeEXP`
    fn ruby_s(self) -> String {
        if self.m == 0 {
            return "0.0".into();
        }
        let neg = self.m < 0;
        let digits = self.m.unsigned_abs().to_string();
        let trimmed = digits.trim_end_matches('0');
        let exp = digits.len() as i64 - self.scale as i64;
        format!("{}0.{}e{}", if neg { "-" } else { "" }, trimmed, exp)
    }
}

fn dec_of(v: Option<&V>) -> Option<Dec> {
    Dec::parse(&vs(v)?)
}

/// One root entry of `quiz.root_entries`.
pub(super) enum Entry {
    Question(Map<String, V>),
    Group(Map<String, V>),
}

/// A course question bank (id, title, questions' `data`).
pub(super) struct Bank {
    pub id: i64,
    pub context_type: Option<String>,
    pub context_id: Option<i64>,
    pub context_uuid: Option<String>,
    pub title: Option<String>,
    pub deleted: bool,
    pub questions: Vec<Map<String, V>>,
}

fn decode_question(raw: Option<&str>) -> Map<String, V> {
    match raw.map(canvas_core::yaml::decode_ruby) {
        Some(Ok(v)) => match super::importer::ruby_to_json(&v) {
            V::Object(o) => o,
            _ => Map::new(),
        },
        _ => Map::new(),
    }
}

/// `QuizQuestion#data` / `AssessmentQuestion#data`
fn with_ids(mut q: Map<String, V>, id: i64, aq_id: Option<i64>) -> Map<String, V> {
    q.insert("assessment_question_id".into(), aq_id.map_or(V::Null, V::from));
    if blank(q.get("question_name")) {
        q.insert("question_name".into(), V::from("Question"));
    }
    q.insert("id".into(), V::from(id));
    q
}

async fn quiz_question_data(pool: &PgPool, where_sql: &str, id: i64) -> Result<Vec<(i64, Option<i32>, Map<String, V>)>, JobError> {
    let rows = sqlx::query(&format!(
        "SELECT qq.id, qq.position, qq.question_data, qq.assessment_question_id, aq.question_data AS aq_data
         FROM quiz_questions qq LEFT JOIN assessment_questions aq ON aq.id = qq.assessment_question_id
         WHERE {where_sql} AND qq.workflow_state <> 'deleted' ORDER BY qq.id"
    ))
    .bind(id)
    .fetch_all(pool)
    .await?;
    Ok(rows
        .iter()
        .map(|r| {
            let qd: Option<String> = r.get("question_data");
            let aqd: Option<String> = r.get("aq_data");
            let data = decode_question(qd.as_deref().filter(|s| !s.trim().is_empty() && s.trim() != "---").or(aqd.as_deref()));
            let id: i64 = r.get("id");
            (id, r.get("position"), with_ids(data, id, r.get("assessment_question_id")))
        })
        .collect())
}

/// Stable sort by position, nil last (`CanvasSort::Last`).
fn by_position<T>(v: &mut [(Option<i32>, T)]) {
    v.sort_by_key(|(p, _)| p.map_or((1, 0), |p| (0, p)));
}

/// `Quizzes::Quiz#root_entries`
pub(super) async fn root_entries(pool: &PgPool, quiz_id: i64) -> Result<Vec<Entry>, JobError> {
    let mut entries: Vec<(Option<i32>, Entry)> = Vec::new();
    for (_, pos, mut q) in quiz_question_data(pool, "qq.quiz_id = $1 AND qq.quiz_group_id IS NULL", quiz_id).await? {
        q.insert("position".into(), V::from(pos.unwrap_or(0)));
        entries.push((pos, Entry::Question(q)));
    }
    let groups = sqlx::query("SELECT * FROM quiz_groups WHERE quiz_id = $1 ORDER BY id").bind(quiz_id).fetch_all(pool).await?;
    for g in &groups {
        let gid: i64 = g.get("id");
        let pos: Option<i32> = g.get("position");
        let bank: Option<i64> = g.get("assessment_question_bank_id");
        let mut m = Map::new();
        m.insert("id".into(), V::from(gid));
        m.insert("name".into(), g.get::<Option<String>, _>("name").map_or(V::Null, V::from));
        m.insert("pick_count".into(), g.get::<Option<i32>, _>("pick_count").map_or(V::Null, V::from));
        m.insert("question_points".into(), g.get::<Option<f64>, _>("question_points").map_or(V::Null, V::from));
        m.insert("assessment_question_bank_id".into(), bank.map_or(V::Null, V::from));
        let questions = if bank.is_some() {
            Vec::new()
        } else {
            let mut qs: Vec<(Option<i32>, Map<String, V>)> = quiz_question_data(pool, "qq.quiz_group_id = $1", gid)
                .await?
                .into_iter()
                .map(|(_, p, q)| (p, q))
                .collect();
            by_position(&mut qs);
            qs.into_iter().map(|(_, q)| V::Object(q)).collect()
        };
        m.insert("questions".into(), V::Array(questions));
        m.insert("position".into(), V::from(pos.unwrap_or(0)));
        entries.push((pos, Entry::Group(m)));
    }
    by_position(&mut entries);
    Ok(entries.into_iter().map(|(_, e)| e).collect())
}

/// Active banks of the course, with their active questions.
pub(super) async fn course_banks(pool: &PgPool, course_id: i64) -> Result<Vec<Bank>, JobError> {
    let rows = sqlx::query(
        "SELECT b.id, b.context_type, b.context_id, b.title, b.deleted_at, c.uuid AS ctx_uuid
         FROM assessment_question_banks b LEFT JOIN courses c ON b.context_type = 'Course' AND c.id = b.context_id
         WHERE b.context_type = 'Course' AND b.context_id = $1 AND b.workflow_state = 'active' ORDER BY b.id",
    )
    .bind(course_id)
    .fetch_all(pool)
    .await?;
    let mut out = Vec::new();
    for r in rows {
        let id: i64 = r.get("id");
        let qs = sqlx::query(
            "SELECT id, question_data FROM assessment_questions WHERE assessment_question_bank_id = $1 AND workflow_state <> 'deleted' ORDER BY name, position, created_at, id",
        )
        .bind(id)
        .fetch_all(pool)
        .await?;
        out.push(Bank {
            id,
            context_type: r.get("context_type"),
            context_id: r.get("context_id"),
            context_uuid: r.get("ctx_uuid"),
            title: r.get("title"),
            deleted: r.get::<Option<chrono::NaiveDateTime>, _>("deleted_at").is_some(),
            questions: qs
                .iter()
                .map(|q| {
                    let id: i64 = q.get("id");
                    with_ids(decode_question(q.get::<Option<String>, _>("question_data").as_deref()), id, Some(id))
                })
                .collect(),
        });
    }
    Ok(out)
}

/// A bank outside the course a group pulls from: (context asset string).
pub(super) async fn external_bank(pool: &PgPool, id: i64) -> Result<Option<(i64, Option<String>)>, JobError> {
    let r: Option<(i64, Option<String>, Option<i64>)> =
        sqlx::query_as("SELECT id, context_type, context_id FROM assessment_question_banks WHERE id = $1")
            .bind(id)
            .fetch_optional(pool)
            .await?;
    Ok(r.map(|(id, ct, cid)| {
        let asset = ct.zip(cid).map(|(ct, cid)| format!("{}_{cid}", canvas_web_core::inflector::underscore(&ct)));
        (id, asset)
    }))
}

pub(super) struct Gen<'a> {
    pub key: &'a (dyn Fn(&str) -> String + Sync),
    pub html: &'a mut (dyn FnMut(&str) -> String + Send),
    pub for_master: bool,
    pub shard_id: i64,
    pub banks: &'a [Bank],
    /// banks outside the course, by id: context asset string
    pub external: &'a HashMap<i64, Option<String>>,
}

impl Gen<'_> {
    fn global(&self, id: i64) -> i64 {
        if self.shard_id > 0 && id < canvas_core::id::IDS_PER_SHARD { self.shard_id * canvas_core::id::IDS_PER_SHARD + id } else { id }
    }

    fn qq_mig_id(&self, q: &Map<String, V>) -> String {
        let id = vs(get(q, "id")).unwrap_or_default();
        if self.for_master {
            let gid = id.parse::<i64>().map(|i| self.global(i).to_string()).unwrap_or(id);
            (self.key)(&format!("quizzes/quiz_question_{gid}"))
        } else {
            (self.key)(&format!("quiz_question_{id}"))
        }
    }

    fn aq_mig_id(&self, q: &Map<String, V>) -> String {
        let mut id = vs(get(q, "assessment_question_id")).unwrap_or_default();
        if self.for_master {
            if let Ok(i) = id.parse::<i64>() {
                id = self.global(i).to_string();
            }
        }
        (self.key)(&format!("assessment_question_{id}"))
    }

    fn html_content(&mut self, html: &str) -> String {
        if html.trim().is_empty() { html.to_string() } else { (self.html)(html) }
    }

    fn meta_field(x: &mut Bx, label: &str, entry: Option<&str>) {
        x.open("qtimetadatafield", &[]);
        x.s("fieldlabel", label);
        x.tag("fieldentry", entry);
        x.close();
    }

    fn html_mat_text(&mut self, x: &mut Bx, html_val: Option<&V>, text_val: Option<&V>) {
        if present(html_val) {
            let h = self.html_content(&vs(html_val).unwrap_or_default());
            x.tag_a("mattext", &[("texttype", "text/html")], Some(&h));
        } else {
            x.tag_a("mattext", &[("texttype", "text/plain")], vs(text_val).as_deref());
        }
    }

    /// `generate_assessment`
    pub fn assessment(&mut self, quiz_title: Option<&str>, time_limit: Option<i64>, allowed_attempts: Option<i64>, mig_id: &str, entries: &mut [Entry], for_cc: bool) -> String {
        let xsd = if for_cc { "http://www.imsglobal.org/profile/cc/ccv1p1/ccv1p1_qtiasiv1p2p1_v1p0.xsd" } else { "http://www.imsglobal.org/xsd/ims_qtiasiv1p2p1.xsd" };
        let mut x = Bx::instruct();
        x.open("questestinterop", &[
            ("xmlns", "http://www.imsglobal.org/xsd/ims_qtiasiv1p2"),
            ("xmlns:xsi", super::bx::XSI),
            ("xsi:schemaLocation", &format!("http://www.imsglobal.org/xsd/ims_qtiasiv1p2 {xsd}")),
        ]);
        let mut attrs = vec![("ident", mig_id)];
        if let Some(t) = quiz_title {
            attrs.push(("title", t));
        }
        x.open("assessment", &attrs);
        x.open("qtimetadata", &[]);
        if for_cc {
            Self::meta_field(&mut x, "cc_profile", Some("cc.exam.v0p1"));
            Self::meta_field(&mut x, "qmd_assessmenttype", Some("Examination"));
            Self::meta_field(&mut x, "qmd_scoretype", Some("Percentage"));
        }
        if let Some(t) = time_limit {
            Self::meta_field(&mut x, "qmd_timelimit", Some(&t.to_string()));
        }
        let allowed = match allowed_attempts {
            Some(-1) => Some("unlimited".to_string()),
            other => other.map(|a| a.to_string()),
        };
        Self::meta_field(&mut x, "cc_maxattempts", allowed.as_deref());
        x.close();
        x.open("section", &[("ident", "root_section")]);
        for e in entries.iter_mut() {
            match e {
                Entry::Question(q) => {
                    if q.contains_key("answers") {
                        if for_cc {
                            self.add_cc_question(&mut x, q);
                        } else {
                            self.add_quiz_question(&mut x, q);
                        }
                    }
                }
                Entry::Group(g) => {
                    if for_cc {
                        self.add_cc_group(&mut x, g);
                    } else {
                        self.add_group(&mut x, g);
                    }
                }
            }
        }
        x.close();
        x.close();
        x.close();
        x.finish()
    }

    /// `generate_bank`
    pub fn bank(&mut self, bank: &Bank, mig_id: &str) -> String {
        let mut x = Bx::instruct();
        x.open("questestinterop", &[
            ("xmlns", "http://www.imsglobal.org/xsd/ims_qtiasiv1p2"),
            ("xmlns:xsi", super::bx::XSI),
            ("xsi:schemaLocation", "http://www.imsglobal.org/xsd/ims_qtiasiv1p2 http://www.imsglobal.org/xsd/ims_qtiasiv1p2p1.xsd"),
        ]);
        x.open("objectbank", &[("ident", mig_id)]);
        x.open("qtimetadata", &[]);
        Self::meta_field(&mut x, "bank_title", bank.title.as_deref());
        Self::meta_field(&mut x, "bank_context_uuid", bank.context_uuid.as_deref());
        Self::meta_field(&mut x, "bank_state", Some(if bank.deleted { "deleted" } else { "active" }));
        x.close();
        for q in &bank.questions {
            let mut q = q.clone();
            self.add_question(&mut x, &mut q, false);
        }
        x.close();
        x.close();
        x.finish()
    }

    fn add_cc_group(&mut self, x: &mut Bx, g: &Map<String, V>) {
        let pick = to_i(get(g, "pick_count"));
        let mut chosen = 0;
        if present(get(g, "assessment_question_bank_id")) {
            // `bank.assessment_questions` are records: `question["question_type"]` is
            // nil on them, so none is a supported CC type and nothing is added.
            return;
        }
        if let Some(V::Array(qs)) = get(g, "questions") {
            for q in qs.clone() {
                if let V::Object(mut q) = q {
                    if self.add_cc_question(x, &mut q) {
                        chosen += 1;
                    }
                    if chosen == pick {
                        break;
                    }
                }
            }
        }
    }

    fn add_group(&mut self, x: &mut Bx, g: &Map<String, V>) {
        let id = (self.key)(&format!("quizzes/quiz_group_{}", vs(get(g, "id")).unwrap_or_default()));
        let name = vs(get(g, "name"));
        let mut attrs = vec![("ident", id.as_str())];
        if let Some(n) = name.as_deref() {
            attrs.push(("title", n));
        }
        x.open("section", &attrs);
        x.open("selection_ordering", &[]);
        x.open("selection", &[]);
        let bank_id = get(g, "assessment_question_bank_id").and_then(|v| v.as_i64());
        let mut external_ctx: Option<Option<String>> = None;
        if let Some(bid) = bank_id {
            if self.banks.iter().any(|b| b.id == bid) {
                x.s("sourcebank_ref", &(self.key)(&format!("assessment_question_bank_{bid}")));
            } else if let Some(ctx) = self.external.get(&bid) {
                x.i("sourcebank_ref", bid);
                x.s("sourcebank_export_id", &(self.key)(&format!("assessment_question_bank_{bid}")));
                external_ctx = Some(ctx.clone());
            }
        }
        x.opt_s("selection_number", vs(get(g, "pick_count")).as_deref());
        x.open("selection_extension", &[]);
        x.opt_s("points_per_item", vs(get(g, "question_points")).as_deref());
        if let Some(Some(ctx)) = external_ctx {
            x.s("sourcebank_context", &ctx);
            x.s("sourcebank_is_external", "true");
        }
        x.close();
        x.close();
        x.close();
        if bank_id.is_none() {
            if let Some(V::Array(qs)) = get(g, "questions") {
                for q in qs.clone() {
                    if let V::Object(mut q) = q {
                        self.add_quiz_question(x, &mut q);
                    }
                }
            }
        }
        x.close();
    }

    fn add_cc_question(&mut self, x: &mut Bx, q: &mut Map<String, V>) -> bool {
        let t = vs(get(q, "question_type")).unwrap_or_default();
        if !CC_SUPPORTED_TYPES.contains(&t.as_str()) {
            return false;
        }
        self.add_question(x, q, true);
        true
    }

    fn add_quiz_question(&mut self, x: &mut Bx, q: &mut Map<String, V>) {
        q.insert("is_quiz_question".into(), V::Bool(true));
        self.add_question(x, q, false);
    }

    fn add_question(&mut self, x: &mut Bx, q: &mut Map<String, V>, for_cc: bool) {
        let is_qq = matches!(q.get("is_quiz_question"), Some(V::Bool(true)));
        let mig = if is_qq { self.qq_mig_id(q) } else { self.aq_mig_id(q) };
        q.insert("migration_id".into(), V::from(mig.clone()));
        if !matches!(q.get("answers"), Some(v) if !v.is_null()) {
            q.insert("answers".into(), V::Array(Vec::new()));
        }
        if vs(get(q, "question_type")).as_deref() == Some("missing_word_question") {
            change_missing_word(q);
        }
        let qtype = vs(get(q, "question_type")).unwrap_or_default();
        let title = if present(get(q, "name")) { vs(get(q, "name")) } else { vs(get(q, "question_name")) };
        let mut attrs = vec![("ident", mig.as_str())];
        if let Some(t) = title.as_deref() {
            attrs.push(("title", t));
        }
        x.open("item", &attrs);
        x.open("itemmetadata", &[]);
        x.open("qtimetadata", &[]);
        if for_cc {
            Self::meta_field(x, "cc_profile", cc_profile(&qtype));
            if qtype == "essay_question" {
                Self::meta_field(x, "qmd_computerscored", Some("No"));
            }
        } else {
            Self::meta_field(x, "question_type", vs(get(q, "question_type")).as_deref());
            Self::meta_field(x, "points_possible", vs(get(q, "points_possible")).as_deref());
            let ids: Vec<String> = answers(q).iter().map(|a| vs(a.get("id")).unwrap_or_default()).collect();
            Self::meta_field(x, "original_answer_ids", Some(&ids.join(",")));
            if qtype == "text_only_question" {
                Self::meta_field(x, "passage", Some("true"));
            }
            if is_qq {
                Self::meta_field(x, "assessment_question_identifierref", Some(&self.aq_mig_id(q)));
            }
        }
        x.close();
        x.close();
        x.open("presentation", &[]);
        x.open("material", &[]);
        let qt = V::from(format!("<div>{}</div>", vs(get(q, "question_text")).unwrap_or_default()));
        self.html_mat_text(x, Some(&qt), Some(&V::from("")));
        x.close();
        self.presentation_options(x, q, &qtype);
        x.close();
        if qtype != "text_only_question" {
            x.open("resprocessing", &[]);
            x.open("outcomes", &[]);
            x.tag_a("decvar", &[("maxvalue", "100"), ("minvalue", "0"), ("varname", "SCORE"), ("vartype", "Decimal")], None);
            x.close();
            self.resprocessing(x, q, &qtype);
            x.close();
            if qtype == "calculated_question" {
                // itemproc_extenstion(node, ...) writes into the parent (section) node,
                // which at this point is still the item's builder level.
                self.calculated_extension(x, q);
            }
            self.item_feedback(x, "general_fb", q, "neutral_comments");
            self.item_feedback(x, "correct_fb", q, "correct_comments");
            self.item_feedback(x, "general_incorrect_fb", q, "incorrect_comments");
            for a in answers(q).clone() {
                let id = format!("{}_fb", vs(a.get("id")).unwrap_or_default());
                self.item_feedback(x, &id, &a, "comments");
            }
        }
        x.close();
    }

    fn presentation_options(&mut self, x: &mut Bx, q: &Map<String, V>, t: &str) {
        match t {
            "multiple_choice_question" | "true_false_question" | "multiple_answers_question" => {
                let card = if t == "multiple_answers_question" { "Multiple" } else { "Single" };
                x.open("response_lid", &[("ident", "response1"), ("rcardinality", card)]);
                x.open("render_choice", &[]);
                for a in answers(q).clone() {
                    let id = vs(a.get("id")).unwrap_or_default();
                    x.open("response_label", &[("ident", &id)]);
                    x.open("material", &[]);
                    self.html_mat_text(x, a.get("html"), a.get("text"));
                    x.close();
                    x.close();
                }
                x.close();
                x.close();
            }
            "short_answer_question" | "essay_question" => {
                x.open("response_str", &[("ident", "response1"), ("rcardinality", "Single")]);
                x.open("render_fib", &[]);
                x.tag_a("response_label", &[("ident", "answer1"), ("rshuffle", "No")], None);
                x.close();
                x.close();
            }
            "matching_question" => {
                for a in answers(q).clone() {
                    let id = format!("response_{}", vs(a.get("id")).unwrap_or_default());
                    x.open("response_lid", &[("ident", &id)]);
                    x.open("material", &[]);
                    self.html_mat_text(x, a.get("html"), a.get("text"));
                    x.close();
                    x.open("render_choice", &[]);
                    if let Some(V::Array(matches)) = q.get("matches") {
                        for m in matches {
                            let mid = vs(m.get("match_id")).unwrap_or_default();
                            x.open("response_label", &[("ident", &mid)]);
                            x.open("material", &[]);
                            x.tag("mattext", vs(m.get("text")).as_deref());
                            x.close();
                            x.close();
                        }
                    }
                    x.close();
                    x.close();
                }
            }
            "multiple_dropdowns_question" | "fill_in_multiple_blanks_question" => {
                for (id, group) in blank_groups(q) {
                    let ident = format!("response_{}", id.clone().unwrap_or_default());
                    x.open("response_lid", &[("ident", &ident)]);
                    x.open("material", &[]);
                    x.tag("mattext", id.as_deref());
                    x.close();
                    x.open("render_choice", &[]);
                    for a in group {
                        let aid = vs(a.get("id")).unwrap_or_default();
                        x.open("response_label", &[("ident", &aid)]);
                        x.open("material", &[]);
                        self.html_mat_text(x, a.get("html"), a.get("text"));
                        x.close();
                        x.close();
                    }
                    x.close();
                    x.close();
                }
            }
            "calculated_question" | "numerical_question" => {
                x.open("response_str", &[("ident", "response1"), ("rcardinality", "Single")]);
                x.open("render_fib", &[("fibtype", "Decimal")]);
                x.tag_a("response_label", &[("ident", "answer1")], None);
                x.close();
                x.close();
            }
            _ => {}
        }
    }

    fn resprocessing(&mut self, x: &mut Bx, q: &Map<String, V>, t: &str) {
        if present(q.get("neutral_comments")) || present(q.get("neutral_comments_html")) {
            other_respcondition(x, "Yes", Some("general_fb"));
        }
        if !matches!(t, "matching_question" | "numerical_question") {
            answer_feedback_respconditions(x, q, t);
        }
        match t {
            "multiple_choice_question" | "true_false_question" => {
                let correct = answers(q).iter().find(|a| to_i(a.get("weight")) > 0).and_then(|a| vs(a.get("id")));
                x.open("respcondition", &[("continue", "No")]);
                x.open("conditionvar", &[]);
                x.tag_a("varequal", &[("respident", "response1")], correct.as_deref());
                x.close();
                x.tag_a("setvar", &[("action", "Set"), ("varname", "SCORE")], Some("100"));
                correct_feedback_ref(x, q);
                x.close();
            }
            "multiple_answers_question" => {
                x.open("respcondition", &[("continue", "No")]);
                x.open("conditionvar", &[]);
                x.open("and", &[]);
                for a in answers(q) {
                    let id = vs(a.get("id"));
                    if to_i(a.get("weight")) > 0 {
                        x.tag_a("varequal", &[("respident", "response1")], id.as_deref());
                    } else {
                        x.open("not", &[]);
                        x.tag_a("varequal", &[("respident", "response1")], id.as_deref());
                        x.close();
                    }
                }
                x.close();
                x.close();
                x.tag_a("setvar", &[("action", "Set"), ("varname", "SCORE")], Some("100"));
                correct_feedback_ref(x, q);
                x.close();
            }
            "short_answer_question" => {
                x.open("respcondition", &[("continue", "No")]);
                x.open("conditionvar", &[]);
                for a in answers(q) {
                    x.tag_a("varequal", &[("respident", "response1")], vs(a.get("text")).as_deref());
                }
                x.close();
                x.tag_a("setvar", &[("action", "Set"), ("varname", "SCORE")], Some("100"));
                correct_feedback_ref(x, q);
                x.close();
            }
            "essay_question" => other_respcondition(x, "No", None),
            "matching_question" => {
                let ans = answers(q);
                if !ans.is_empty() {
                    let pts = format!("{:.2}", 100.0 / ans.len() as f64);
                    for a in ans {
                        let ident = format!("response_{}", vs(a.get("id")).unwrap_or_default());
                        let mid = vs(a.get("match_id"));
                        x.open("respcondition", &[]);
                        x.open("conditionvar", &[]);
                        x.tag_a("varequal", &[("respident", &ident)], mid.as_deref());
                        x.close();
                        x.tag_a("setvar", &[("varname", "SCORE"), ("action", "Add")], Some(&pts));
                        x.close();
                        if blank(a.get("comments")) && blank(a.get("comments_html")) {
                            continue;
                        }
                        x.open("respcondition", &[]);
                        x.open("conditionvar", &[]);
                        x.open("not", &[]);
                        x.tag_a("varequal", &[("respident", &ident)], mid.as_deref());
                        x.close();
                        x.close();
                        let fb = format!("{}_fb", vs(a.get("id")).unwrap_or_default());
                        x.tag_a("displayfeedback", &[("feedbacktype", "Response"), ("linkrefid", &fb)], None);
                        x.close();
                    }
                }
            }
            "multiple_dropdowns_question" | "fill_in_multiple_blanks_question" => {
                let groups = blank_groups(q);
                let pts = format!("{:.2}", 100.0 / groups.len() as f64);
                for (id, group) in groups {
                    let Some(a) = group.iter().find(|a| to_i(a.get("weight")) > 0) else { continue };
                    let ident = format!("response_{}", id.unwrap_or_default());
                    x.open("respcondition", &[]);
                    x.open("conditionvar", &[]);
                    x.tag_a("varequal", &[("respident", &ident)], vs(a.get("id")).as_deref());
                    x.close();
                    x.tag_a("setvar", &[("varname", "SCORE"), ("action", "Add")], Some(&pts));
                    x.close();
                }
            }
            "calculated_question" => {
                x.open("respcondition", &[("title", "correct")]);
                x.open("conditionvar", &[]);
                x.tag("other", None);
                x.close();
                x.tag_a("setvar", &[("varname", "SCORE"), ("action", "Set")], Some("100"));
                x.close();
                x.open("respcondition", &[("title", "incorrect")]);
                x.open("conditionvar", &[]);
                x.open("not", &[]);
                x.tag("other", None);
                x.close();
                x.close();
                x.tag_a("setvar", &[("varname", "SCORE"), ("action", "Set")], Some("0"));
                x.close();
            }
            "numerical_question" => {
                for a in answers(q) {
                    x.open("respcondition", &[("continue", "No")]);
                    x.open("conditionvar", &[]);
                    if a.get("exact").is_some_and(|v| !v.is_null() && v != &V::Bool(false)) {
                        x.open("or", &[]);
                        let exact = vs(a.get("exact")).and_then(|s| s.trim().parse::<f64>().ok()).unwrap_or(0.0);
                        x.tag_a("varequal", &[("respident", "response1")], Some(&rf(exact)));
                        if !blank(a.get("margin")) {
                            x.open("and", &[]);
                            let e = dec_of(a.get("exact")).unwrap_or(Dec { m: 0, scale: 0 });
                            let m = dec_of(a.get("margin")).unwrap_or(Dec { m: 0, scale: 0 });
                            x.tag_a("vargte", &[("respident", "response1")], Some(&rf(e.sub(m).to_f())));
                            x.tag_a("varlte", &[("respident", "response1")], Some(&rf(e.add(m).to_f())));
                            x.close();
                        }
                        x.close();
                    } else if vs(a.get("numerical_answer_type")).as_deref() == Some("precision_answer") {
                        x.open("or", &[]);
                        let approx = dec_of(a.get("approximate")).unwrap_or(Dec { m: 0, scale: 0 });
                        x.tag_a("varequal", &[("respident", "response1")], Some(&approx.ruby_s()));
                        let precision = to_i(a.get("precision"));
                        if precision > 0 {
                            let sci = format!("{:.*E}", (precision - 1) as usize, approx.to_f());
                            let (prefix, exp) = sci.split_once('E').unwrap_or((&sci, "0"));
                            let range = Dec::parse(&format!("5E-{precision}")).unwrap_or(Dec { m: 0, scale: 0 });
                            let p = Dec::parse(prefix).unwrap_or(Dec { m: 0, scale: 0 });
                            let floor = Dec::parse(&format!("{}E{exp}", p.sub(range).plain())).unwrap_or(Dec { m: 0, scale: 0 });
                            let ceil = Dec::parse(&format!("{}E{exp}", p.add(range).plain())).unwrap_or(Dec { m: 0, scale: 0 });
                            x.open("and", &[]);
                            x.tag_a("vargt", &[("respident", "response1")], Some(&floor.ruby_s()));
                            x.tag_a("varlte", &[("respident", "response1")], Some(&ceil.ruby_s()));
                            x.close();
                        }
                        x.close();
                    } else {
                        x.tag_a("vargte", &[("respident", "response1")], vs(a.get("start")).as_deref());
                        x.tag_a("varlte", &[("respident", "response1")], vs(a.get("end")).as_deref());
                    }
                    x.close();
                    x.tag_a("setvar", &[("action", "Set"), ("varname", "SCORE")], Some("100"));
                    if !(blank(a.get("comments")) && blank(a.get("comments_html"))) {
                        let fb = format!("{}_fb", vs(a.get("id")).unwrap_or_default());
                        x.tag_a("displayfeedback", &[("feedbacktype", "Response"), ("linkrefid", &fb)], None);
                    }
                    correct_feedback_ref(x, q);
                    x.close();
                }
            }
            _ => {}
        }
        if (present(q.get("incorrect_comments")) || present(q.get("incorrect_comments_html"))) && !MULTI_ANSWER_TYPES.contains(&t) {
            other_respcondition(x, "Yes", Some("general_incorrect_fb"));
        }
    }

    fn item_feedback(&mut self, x: &mut Bx, id: &str, q: &Map<String, V>, key: &str) {
        let html_key = format!("{key}_html");
        if !(present(q.get(key)) || present(q.get(&html_key))) {
            return;
        }
        x.open("itemfeedback", &[("ident", id)]);
        x.open("flow_mat", &[]);
        x.open("material", &[]);
        self.html_mat_text(x, q.get(&html_key), q.get(key));
        x.close();
        x.close();
        x.close();
    }

    fn calculated_extension(&mut self, x: &mut Bx, q: &Map<String, V>) {
        x.open("itemproc_extension", &[]);
        x.open("calculated", &[]);
        x.tag("answer_tolerance", vs(q.get("answer_tolerance")).as_deref());
        let dp = vs(q.get("formula_decimal_places"));
        let attrs: Vec<(&str, &str)> = dp.as_deref().map(|d| vec![("decimal_places", d)]).unwrap_or_default();
        x.open("formulas", &attrs);
        if let Some(V::Array(fs)) = q.get("formulas") {
            for f in fs {
                x.tag("formula", vs(f.get("formula")).as_deref());
            }
        }
        x.close();
        x.open("vars", &[]);
        if let Some(V::Array(vars)) = q.get("variables") {
            for v in vars {
                let name = vs(v.get("name"));
                let scale = vs(v.get("scale"));
                let mut attrs = Vec::new();
                if let Some(n) = name.as_deref() {
                    attrs.push(("name", n));
                }
                if let Some(s) = scale.as_deref() {
                    attrs.push(("scale", s));
                }
                x.open("var", &attrs);
                x.tag("min", vs(v.get("min")).as_deref());
                x.tag("max", vs(v.get("max")).as_deref());
                x.close();
            }
        }
        x.close();
        x.open("var_sets", &[]);
        for a in answers(q) {
            let id = vs(a.get("id")).unwrap_or_default();
            x.open("var_set", &[("ident", &id)]);
            if let Some(V::Array(vars)) = a.get("variables") {
                for v in vars {
                    let name = vs(v.get("name"));
                    let attrs: Vec<(&str, &str)> = name.as_deref().map(|n| vec![("name", n)]).unwrap_or_default();
                    x.tag_a("var", &attrs, vs(v.get("value")).as_deref());
                }
            }
            x.tag("answer", vs(a.get("answer")).as_deref());
            x.close();
        }
        x.close();
        x.close();
        x.close();
    }
}

fn answers(q: &Map<String, V>) -> Vec<Map<String, V>> {
    match q.get("answers") {
        Some(V::Array(a)) => a.iter().filter_map(|v| v.as_object().cloned()).collect(),
        _ => Vec::new(),
    }
}

/// `answers.group_by { |a| a[:blank_id] }` in first-seen order.
fn blank_groups(q: &Map<String, V>) -> Vec<(Option<String>, Vec<Map<String, V>>)> {
    let mut out: Vec<(Option<String>, Vec<Map<String, V>>)> = Vec::new();
    for a in answers(q) {
        let id = vs(a.get("blank_id"));
        match out.iter_mut().find(|(k, _)| *k == id) {
            Some((_, g)) => g.push(a),
            None => out.push((id, vec![a])),
        }
    }
    out
}

fn change_missing_word(q: &mut Map<String, V>) {
    let strip = |s: &str| {
        let s = s.strip_prefix("<p>").unwrap_or(s);
        s.strip_suffix("</p>").unwrap_or(s).to_string()
    };
    let text = strip(&vs(q.get("question_text")).unwrap_or_default());
    let after = strip(&vs(q.get("text_after_answers")).unwrap_or_default());
    q.insert("question_text".into(), V::from(format!("{text} [drop1] {after}")));
    if let Some(V::Array(ans)) = q.get_mut("answers") {
        for a in ans {
            if let Some(o) = a.as_object_mut() {
                o.insert("blank_id".into(), V::from("drop1"));
            }
        }
    }
    q.insert("question_type".into(), V::from("multiple_dropdowns_question"));
}

fn answer_feedback_respconditions(x: &mut Bx, q: &Map<String, V>, t: &str) {
    for a in answers(q) {
        if blank(a.get("comments")) && blank(a.get("comments_html")) {
            continue;
        }
        let respident = if MULTI_ANSWER_TYPES.contains(&t) {
            format!("response_{}", vs(a.get("blank_id")).unwrap_or_default())
        } else {
            "response1".to_string()
        };
        x.open("respcondition", &[("continue", "Yes")]);
        x.open("conditionvar", &[]);
        let val = if t == "short_answer_question" { vs(a.get("text")) } else { vs(a.get("id")) };
        x.tag_a("varequal", &[("respident", &respident)], val.as_deref());
        x.close();
        let fb = format!("{}_fb", vs(a.get("id")).unwrap_or_default());
        x.tag_a("displayfeedback", &[("feedbacktype", "Response"), ("linkrefid", &fb)], None);
        x.close();
    }
}

fn other_respcondition(x: &mut Bx, cont: &str, feedback: Option<&str>) {
    x.open("respcondition", &[("continue", cont)]);
    x.open("conditionvar", &[]);
    x.tag("other", None);
    x.close();
    if let Some(fb) = feedback {
        x.tag_a("displayfeedback", &[("feedbacktype", "Response"), ("linkrefid", fb)], None);
    }
    x.close();
}

fn correct_feedback_ref(x: &mut Bx, q: &Map<String, V>) {
    if !(blank(q.get("correct_comments")) && blank(q.get("correct_comments_html"))) {
        x.tag_a("displayfeedback", &[("feedbacktype", "Response"), ("linkrefid", "correct_fb")], None);
    }
}
