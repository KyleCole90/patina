//! Port of Rails' `AbstractAssignment#grade_student`, `AbstractAssignment#post_submissions`,
//! `Submission` grading/late-policy/versioning/auditing callbacks, `GradingStandard`
//! grade/score conversions, and `Checkpoints::SubmissionAggregatorService`.
//!
//! Designed to be reusable across `submissions_api#update`, `submissions#update` (web
//! comment auto-post), and `gradebook#update_submission`.

use crate::civil_date::WideTime;
use std::collections::{HashMap, HashSet};
use std::io::Read as _;

use canvas_core::yaml::{self, Time as YamlTime, Value as Yaml};
use chrono::{Datelike, NaiveDateTime, Timelike};
use sqlx::{FromRow, PgPool};

use crate::auditors;
use crate::grade_calculator::{
    self, RecomputeOptions, late_policy_points_deducted, late_policy_points_for_missing, ruby_round,
};
use crate::submissions_rows as sdb;

mod basic_outcomes;
pub use basic_outcomes::{BasicOutcome, save_basic_outcome};

// ---------------------------------------------------------------------------
// Error type
// ---------------------------------------------------------------------------

#[derive(Debug)]
pub enum GradeError {
    /// `Assignment::GradeError` -> HTTP 400 `{ "error": msg }`
    BadRequest(String),
    /// `Assignment::GradeError(..., :forbidden)` -> HTTP 403 / 401
    Forbidden(String),
    /// Resource not found (e.g. invalid `custom_grade_status_id`) -> HTTP 404
    NotFound,
    /// A missing quiz attempt or completed score aborts Submission#save.
    NilMethod(&'static str),
    Db(sqlx::Error),
}

impl From<sqlx::Error> for GradeError {
    fn from(e: sqlx::Error) -> Self {
        Self::Db(e)
    }
}

// ---------------------------------------------------------------------------
// Constants & validation
// ---------------------------------------------------------------------------

pub const VALID_STICKERS: &[&str] = &[
    "apple", "basketball", "bell", "book", "bookbag", "briefcase", "bus", "calendar", "chem",
    "design", "pencil", "beaker", "paintbrush", "computer", "column", "pen", "tablet", "telescope",
    "calculator", "paperclip", "composite_notebook", "scissors", "ruler", "clock", "globe", "grad",
    "gym", "mail", "microscope", "mouse", "music", "notebook", "page", "panda1", "panda2",
    "panda3", "panda4", "panda5", "panda6", "panda7", "panda8", "panda9", "presentation",
    "science", "science2", "star", "tag", "tape", "target", "trophy",
];

pub fn is_valid_sticker(s: &str) -> bool {
    VALID_STICKERS.contains(&s)
}

pub fn is_valid_late_policy_status(s: &str) -> bool {
    matches!(s, "none" | "missing" | "late" | "extended")
}

// ---------------------------------------------------------------------------
// Random helpers (zero external crate dependencies)
// ---------------------------------------------------------------------------

fn random_bytes<const N: usize>() -> [u8; N] {
    let mut buf = [0u8; N];
    if let Ok(mut f) = std::fs::File::open("/dev/urandom") {
        let _ = f.read_exact(&mut buf);
    }
    buf
}

pub fn generate_uuid_v4() -> String {
    let mut b = random_bytes::<16>();
    b[6] = (b[6] & 0x0f) | 0x40;
    b[8] = (b[8] & 0x3f) | 0x80;
    format!(
        "{:02x}{:02x}{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}{:02x}{:02x}{:02x}{:02x}",
        b[0], b[1], b[2], b[3], b[4], b[5], b[6], b[7],
        b[8], b[9], b[10], b[11], b[12], b[13], b[14], b[15]
    )
}

const BASE58: &[u8] = b"123456789ABCDEFGHJKLMNPQRSTUVWXYZabcdefghijkmnopqrstuvwxyz";

fn generate_anonymous_id(existing: &HashSet<String>) -> String {
    loop {
        let raw = random_bytes::<5>();
        let candidate: String = raw
            .iter()
            .map(|&b| BASE58[(b as usize) % BASE58.len()] as char)
            .collect();
        if !existing.contains(&candidate) {
            return candidate;
        }
    }
}

// ---------------------------------------------------------------------------
// Decimal & GradingStandard math (mirrors Ruby BigDecimal + GradingStandard)
// ---------------------------------------------------------------------------

/// Formats a 4-decimal-place rounded finite `f64` as Ruby's `BigDecimal#_dump`
/// (e.g. `0.9 -> "9:0.9e0"`, `0.0 -> "9:0.0"`, `1.25 -> "18:0.125e1"`).
pub fn ruby_bigdecimal(v: f64) -> Option<String> {
    if !v.is_finite() {
        return None;
    }
    let scaled = (v * 10_000.0).round() as i64;
    if scaled == 0 {
        return Some("9:0.0".to_string());
    }
    let neg = scaled < 0;
    let abs = scaled.unsigned_abs();
    let int_part = abs / 10_000;
    let frac_part = abs % 10_000;
    let prec = if int_part > 0 && frac_part > 0 { 18 } else { 9 };
    let full = format!("{int_part}{frac_part:04}");
    let trimmed_lead = full.trim_start_matches('0');
    let lead_zeros = full.len() - trimmed_lead.len();
    let exp = (full.len() as i32 - 4) - (lead_zeros as i32);
    let sig = trimmed_lead.trim_end_matches('0');
    let sign = if neg { "-" } else { "" };
    Some(format!("{prec}:{sign}0.{sig}e{exp}"))
}

const SCALE: i128 = 1_000_000;

fn parse_decimal_scaled(s: &str) -> Option<i128> {
    let s = s.trim();
    if s.is_empty() {
        return None;
    }
    let (neg, rest) = if let Some(r) = s.strip_prefix('-') {
        (true, r)
    } else if let Some(r) = s.strip_prefix('+') {
        (false, r)
    } else {
        (false, s)
    };
    let (int_part, frac_part) = match rest.split_once('.') {
        Some((a, b)) => (a, b),
        None => (rest, ""),
    };
    if int_part.is_empty() && frac_part.is_empty() {
        return None;
    }
    if !int_part.bytes().all(|b| b.is_ascii_digit())
        || !frac_part.bytes().all(|b| b.is_ascii_digit())
    {
        return None;
    }
    let whole: i128 = if int_part.is_empty() {
        0
    } else {
        int_part.parse().ok()?
    };
    let mut frac: i128 = 0;
    let mut factor = SCALE / 10;
    for b in frac_part.bytes().take(6) {
        frac += i128::from(b - b'0') * factor;
        factor /= 10;
    }
    // Round half-up if there is a 7th digit >= 5
    if frac_part.len() > 6 && frac_part.as_bytes()[6] >= b'5' {
        frac += 1;
    }
    let total = whole.checked_mul(SCALE)?.checked_add(frac)?;
    Some(if neg { -total } else { total })
}

fn f64_to_scaled(v: f64) -> i128 {
    // Round to 6 decimal places using Ruby's round-half-up semantics
    ruby_round(v * (SCALE as f64), 0) as i128
}

fn scaled_to_f64(v: i128) -> f64 {
    (v as f64) / (SCALE as f64)
}

/// `TextHelper.round_if_whole(value).to_s`
pub fn round_if_whole_string(value: f64) -> String {
    if !value.is_nan() && value.is_finite() {
        let i = value as i64;
        if (i as f64) == value {
            return i.to_string();
        }
    }
    format!("{value}")
}

fn is_unsigned_decimal(s: &str) -> bool {
    if s.is_empty() {
        return false;
    }
    let mut dots = 0usize;
    let mut digits_after_dot = 0usize;
    let mut total_digits = 0usize;
    for b in s.bytes() {
        if b == b'.' {
            dots += 1;
            if dots > 1 {
                return false;
            }
        } else if b.is_ascii_digit() {
            total_digits += 1;
            if dots == 1 {
                digits_after_dot += 1;
            }
        } else {
            return false;
        }
    }
    if dots == 1 && digits_after_dot == 0 {
        return false;
    }
    total_digits > 0
}

fn is_signed_decimal(s: &str) -> bool {
    let rest = s
        .strip_prefix('+')
        .or_else(|| s.strip_prefix('-'))
        .unwrap_or(s);
    is_unsigned_decimal(rest)
}

#[derive(Clone, Debug)]
pub struct GradingStandardData {
    /// Sorted descending by `lower_bound` (scaled by `SCALE`, e.g. `0.94 -> 940_000`).
    pub ordered_scheme: Vec<(String, i128)>,
    pub points_based: bool,
    pub scaling_factor: f64,
}

impl GradingStandardData {
    /// `GradingStandard#grading_scheme` serializes even integral bounds as floats.
    pub fn grading_scheme(&self) -> impl Iterator<Item = (&str, f64)> {
        self.ordered_scheme.iter().map(|(name, bound)| (name.as_str(), scaled_to_f64(*bound)))
    }

    pub fn default_scheme() -> Self {
        let raw = [
            ("A", 940_000),
            ("A-", 900_000),
            ("B+", 870_000),
            ("B", 840_000),
            ("B-", 800_000),
            ("C+", 770_000),
            ("C", 740_000),
            ("C-", 700_000),
            ("D+", 670_000),
            ("D", 640_000),
            ("D-", 610_000),
            ("F", 0),
        ];
        Self {
            ordered_scheme: raw.into_iter().map(|(k, v)| (k.to_string(), v)).collect(),
            points_based: false,
            scaling_factor: 1.0,
        }
    }

    pub fn from_yaml(
        raw_yaml: Option<&str>,
        version: Option<i32>,
        points_based: bool,
        scaling_factor: f64,
    ) -> Option<Self> {
        let s = raw_yaml?.trim();
        if s.is_empty() {
            return None;
        }
        let doc = yaml::decode(s).ok()?;
        let mut pairs: Vec<(String, f64)> = Vec::new();
        match doc {
            Yaml::Array(rows) => {
                for row in rows {
                    if let Yaml::Array(items) = row {
                        if items.len() >= 2 {
                            let name = yaml_key_string(&items[0])?;
                            let val = items[1].as_f64()?;
                            pairs.push((name, val));
                        }
                    }
                }
            }
            Yaml::Hash(entries) | Yaml::HashWithIndifferentAccess(entries) => {
                for (k, v) in entries {
                    let name = yaml_key_string(&k)?;
                    let val = v.as_f64()?;
                    pairs.push((name, val));
                }
            }
            _ => return None,
        }
        if pairs.is_empty() {
            return None;
        }
        if version.unwrap_or(1) == 1 {
            let len = pairs.len();
            for i in 0..len.saturating_sub(1) {
                pairs[i].1 = pairs[i + 1].1 + 0.01;
            }
            pairs[len - 1].1 = 0.0;
        }
        // GradingStandard#data= rounds lower_bound to 4 decimal places
        let mut ordered: Vec<(String, i128)> = pairs
            .into_iter()
            .map(|(k, v)| (k, f64_to_scaled(ruby_round(v, 4))))
            .collect();
        ordered.sort_by(|a, b| b.1.cmp(&a.1));
        Some(Self {
            ordered_scheme: ordered,
            points_based,
            scaling_factor: if scaling_factor > 0.0 {
                scaling_factor
            } else {
                1.0
            },
        })
    }

    fn index_of_key(&self, key: &str) -> Option<usize> {
        self.ordered_scheme
            .iter()
            .position(|(k, _)| k.eq_ignore_ascii_case(key))
    }

    /// `GradingStandard#place_in_scheme`
    pub fn place_in_scheme(&self, key_name: &str) -> Option<usize> {
        if is_unsigned_decimal(key_name) {
            let target = parse_decimal_scaled(key_name)?;
            self.ordered_scheme.iter().position(|(g, _)| {
                is_unsigned_decimal(g) && parse_decimal_scaled(g) == Some(target)
            })
        } else {
            let mut idx = self.index_of_key(key_name);
            if idx.is_none() && key_name.ends_with('\u{2212}') && key_name.len() > '\u{2212}'.len_utf8() {
                let replaced = format!(
                    "{}-",
                    &key_name[..key_name.len() - '\u{2212}'.len_utf8()]
                );
                idx = self.index_of_key(&replaced);
            }
            idx
        }
    }

    /// `GradingStandard#matching_scheme_key`
    pub fn matching_scheme_key(&self, lookup_key: &str) -> Option<String> {
        self.ordered_scheme
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(lookup_key))
            .map(|(k, _)| k.clone())
    }

    /// `GradingStandard#grade_to_score` (returns percentage 0..=100)
    pub fn grade_to_score(&self, grade: &str) -> Option<f64> {
        let idx = self.place_in_scheme(grade)?;
        if idx == 0 {
            return Some(100.0);
        }
        let curr = self.ordered_scheme[idx].1;
        let prev = self.ordered_scheme[idx - 1].1;
        let diff = (curr - prev).abs();
        if self.points_based {
            let sf = self.scaling_factor;
            let prev_f = scaled_to_f64(prev);
            let res = (((prev_f * sf) - 0.1) / sf) * 100.0;
            Some(res)
        } else if diff >= SCALE / 100 {
            // (prev * 100) - 1.0
            let pct_scaled = prev * 100 - SCALE;
            Some(scaled_to_f64(pct_scaled))
        } else {
            // (prev * 100) - 0.1
            let pct_scaled = prev * 100 - SCALE / 10;
            Some(scaled_to_f64(pct_scaled))
        }
    }

    /// `GradingStandard#score_to_grade` (input `score` is percentage 0..100+)
    pub fn score_to_grade(&self, mut score: f64) -> String {
        if score < 0.0 {
            score = 0.0;
        }
        if self.points_based {
            if self.scaling_factor != 100.0 && self.scaling_factor > 0.0 {
                let scaled = score / (100.0 / self.scaling_factor);
                let rounded = ruby_round(scaled, 2);
                score = (rounded / self.scaling_factor) * 100.0;
            }
            score = ruby_round(score, 2);
        }
        let score_scaled = f64_to_scaled(score);
        // Ruby: ordered_scheme.max_by { |_, lb| score >= lb * 100 ? lb : -lb }[0]
        // Note Ruby's max_by returns the FIRST element with the maximum key.
        let mut best_idx = 0usize;
        let mut best_key = i128::MIN;
        for (i, (_, lb)) in self.ordered_scheme.iter().enumerate() {
            let key = if score_scaled >= *lb * 100 { *lb } else { -*lb };
            if i == 0 || key > best_key {
                best_key = key;
                best_idx = i;
            }
        }
        self.ordered_scheme
            .get(best_idx)
            .map(|(k, _)| k.clone())
            .unwrap_or_default()
    }
}

fn yaml_key_string(v: &Yaml) -> Option<String> {
    match v {
        Yaml::Str(s) | Yaml::Symbol(s) => Some(s.clone()),
        Yaml::Int(n) => Some(n.to_string()),
        Yaml::Float(f) => Some(format!("{f}")),
        _ => None,
    }
}

pub fn uses_grading_standard(grading_type: &str) -> bool {
    matches!(grading_type, "letter_grade" | "gpa_scale")
}

/// `AbstractAssignment#score_to_grade_percent`
pub fn score_to_grade_percent(score: f64, points_possible: Option<f64>) -> f64 {
    match points_possible {
        Some(pp) if pp > 0.0 => ruby_round((score / pp) * 100.0, 2),
        _ => score,
    }
}

/// `AbstractAssignment#score_to_grade`
pub fn score_to_grade(
    score: f64,
    given_grade: Option<&str>,
    points_possible: Option<f64>,
    grading_type: &str,
    gs: &GradingStandardData,
) -> String {
    match grading_type {
        "percent" => format!(
            "{}%",
            round_if_whole_string(score_to_grade_percent(score, points_possible))
        ),
        "pass_fail" => {
            let passed = match points_possible {
                Some(pp) if pp > 0.0 => score > 0.0,
                _ => matches!(given_grade, Some("complete" | "pass")),
            };
            if passed { "complete" } else { "incomplete" }.to_string()
        }
        "letter_grade" | "gpa_scale" => {
            if let Some(pp) = points_possible.filter(|&p| p > 0.0) {
                let pct = (score / pp) * 100.0;
                gs.score_to_grade(pct)
            } else if let Some(gg) = given_grade {
                gs.matching_scheme_key(gg).unwrap_or_else(|| gg.to_string())
            } else {
                gs.score_to_grade(score)
            }
        }
        _ => round_if_whole_string(score),
    }
}

/// `AbstractAssignment#interpret_grade`
pub fn interpret_grade(
    grade: &str,
    points_possible: Option<f64>,
    grading_type: &str,
    gs: &GradingStandardData,
    prefer_points_over_scheme: bool,
) -> Option<f64> {
    let pp = points_possible.unwrap_or(0.0);
    if let Some(pct_str) = grade.strip_suffix('%') {
        if is_signed_decimal(pct_str) {
            let pct_num: f64 = pct_str.parse().ok()?;
            // points_possible.to_f * (grade.to_f / BigDecimal("100.0"))
            let pct_scaled = f64_to_scaled(pct_num);
            let pp_scaled = f64_to_scaled(pp);
            let res = (pp_scaled as f64) * (pct_scaled as f64) / ((SCALE as f64) * (SCALE as f64) * 100.0);
            return Some(ruby_round(res, 10));
        }
    }
    if is_signed_decimal(grade) {
        if !prefer_points_over_scheme && uses_grading_standard(grading_type) {
            if let Some(std_score) = gs.grade_to_score(grade) {
                return Some(pp * std_score / 100.0);
            }
        }
        return grade.parse::<f64>().ok();
    }
    match grade {
        "pass" | "complete" => Some(pp),
        "fail" | "incomplete" => Some(0.0),
        _ => {
            if uses_grading_standard(grading_type) {
                if let Some(std_score) = gs.grade_to_score(grade) {
                    // ((points_possible || 0.0).to_d * standard_based_score.to_d / 100.0).to_f
                    let pp_s = f64_to_scaled(pp);
                    let std_s = f64_to_scaled(std_score);
                    let prod = pp_s.checked_mul(std_s).map(|p| {
                        (p as f64) / ((SCALE as f64) * (SCALE as f64) * 100.0)
                    });
                    return prod.or(Some(pp * std_score / 100.0));
                }
            }
            None
        }
    }
}

/// `AbstractAssignment#grade_to_score`
pub fn grade_to_score(
    grade: Option<&str>,
    points_possible: Option<f64>,
    grading_type: &str,
    gs: &GradingStandardData,
    prefer_points_over_scheme: bool,
) -> Option<f64> {
    let grade = grade?.trim();
    if grade.is_empty() {
        return None;
    }
    let parsed = interpret_grade(grade, points_possible, grading_type, gs, prefer_points_over_scheme);
    match grading_type {
        "points" | "percent" | "letter_grade" | "gpa_scale" => parsed,
        "pass_fail" => {
            // Ruby: case parsed_grade.to_f when points_possible ... when 0.0 ...
            let v = parsed.unwrap_or(0.0);
            if let Some(pp) = points_possible {
                if (v - pp).abs() < f64::EPSILON {
                    return Some(pp);
                }
            }
            if v == 0.0 {
                Some(0.0)
            } else {
                None
            }
        }
        "not_graded" => None,
        _ => None,
    }
}

/// `AbstractAssignment#compute_grade_and_score`
pub fn compute_grade_and_score(
    grade_in: Option<&str>,
    score_in: Option<f64>,
    points_possible: Option<f64>,
    grading_type: &str,
    gs: &GradingStandardData,
    prefer_points_over_scheme: bool,
) -> (Option<String>, Option<f64>) {
    let mut grade = grade_in.filter(|g| !g.is_empty()).map(str::to_string);
    let mut score = score_in;
    if let Some(ref g) = grade {
        score = grade_to_score(
            Some(g.as_str()),
            points_possible,
            grading_type,
            gs,
            prefer_points_over_scheme,
        );
    }
    if let Some(s) = score {
        grade = Some(score_to_grade(
            s,
            grade.as_deref(),
            points_possible,
            grading_type,
            gs,
        ));
    }
    (grade, score)
}

// ---------------------------------------------------------------------------
// DB rows for grading
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, FromRow)]
pub struct GradingAssignmentRow {
    pub id: i64,
    pub context_id: i64,
    pub root_account_id: i64,
    #[sqlx(rename = "type")]
    pub kind: String,
    pub workflow_state: String,
    pub points_possible: Option<f64>,
    pub grading_type: Option<String>,
    pub grading_standard_id: Option<i64>,
    pub submission_types: Option<String>,
    pub group_category_id: Option<i64>,
    pub grade_group_students_individually: bool,
    pub moderated_grading: bool,
    pub anonymous_grading: bool,
    pub grades_published_at: Option<NaiveDateTime>,
    pub muted: bool,
    pub has_sub_assignments: bool,
    pub parent_assignment_id: Option<i64>,
    pub sub_assignment_tag: Option<String>,
    pub anonymous_peer_reviews: bool,
    pub peer_reviews: bool,
    pub external_tool_tag_has_quiz_lti: bool,
}

impl GradingAssignmentRow {
    pub fn grading_type_str(&self) -> &str {
        self.grading_type.as_deref().unwrap_or("points")
    }

    pub fn expects_submission(&self) -> bool {
        let st = self.submission_types.as_deref().unwrap_or("");
        !st.is_empty()
            && !matches!(
                st,
                "on_paper" | "external_tool" | "none" | "not_graded" | "wiki_page"
            )
    }

    pub fn external_tool(&self) -> bool {
        self.submission_types.as_deref() == Some("external_tool")
    }

    pub fn auditable(&self) -> bool {
        self.anonymous_grading || self.moderated_grading
    }
}

pub async fn load_grading_assignment(
    pool: &PgPool,
    assignment_id: i64,
) -> Result<Option<GradingAssignmentRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT a.id, a.context_id, a.root_account_id, a.type, a.workflow_state,
                a.points_possible, a.grading_type, a.grading_standard_id,
                a.submission_types, a.group_category_id,
                COALESCE(a.grade_group_students_individually, FALSE) AS grade_group_students_individually,
                COALESCE(a.moderated_grading, FALSE) AS moderated_grading,
                COALESCE(a.anonymous_grading, FALSE) AS anonymous_grading,
                a.grades_published_at,
                COALESCE(a.muted, FALSE) AS muted,
                COALESCE(a.has_sub_assignments, FALSE) AS has_sub_assignments,
                a.parent_assignment_id, a.sub_assignment_tag,
                COALESCE(a.anonymous_peer_reviews, FALSE) AS anonymous_peer_reviews,
                COALESCE(a.peer_reviews, FALSE) AS peer_reviews,
                COALESCE(a.submission_types = 'external_tool' AND EXISTS (
                  SELECT 1 FROM content_tags ct
                  WHERE ct.content_type = 'Assignment' AND ct.content_id = a.id
                    AND ct.tag_type = 'external_tool' AND ct.workflow_state <> 'deleted'
                    AND ct.url LIKE '%quizzes-next%'
                ), FALSE) AS external_tool_tag_has_quiz_lti
         FROM assignments a
         WHERE a.id = $1",
    )
    .bind(assignment_id)
    .fetch_optional(pool)
    .await
}

#[derive(Clone, Debug, FromRow)]
pub struct GradingCourseRow {
    pub id: i64,
    pub account_id: i64,
    pub root_account_id: i64,
    pub workflow_state: String,
    pub grading_standard_id: Option<i64>,
    pub conclude_at: Option<NaiveDateTime>,
    pub restrict_enrollments_to_course_dates: bool,
    pub term_end_at: Option<NaiveDateTime>,
}

impl GradingCourseRow {
    pub fn is_concluded(&self, now: NaiveDateTime) -> bool {
        if self.workflow_state == "completed" {
            return true;
        }
        if self.restrict_enrollments_to_course_dates {
            self.conclude_at.is_some_and(|c| c <= now)
        } else {
            self.term_end_at.is_some_and(|e| e <= now)
        }
    }
}

pub async fn load_grading_course(
    pool: &PgPool,
    course_id: i64,
) -> Result<Option<GradingCourseRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT c.id, c.account_id, c.root_account_id, c.workflow_state,
                c.grading_standard_id, c.conclude_at,
                COALESCE(c.restrict_enrollments_to_course_dates, FALSE) AS restrict_enrollments_to_course_dates,
                et.end_at AS term_end_at
         FROM courses c
         LEFT JOIN enrollment_terms et ON et.id = c.enrollment_term_id
         WHERE c.id = $1",
    )
    .bind(course_id)
    .fetch_optional(pool)
    .await
}

#[derive(Clone, Debug, FromRow)]
struct RawGradingStandardRow {
    data: Option<String>,
    version: Option<i32>,
    points_based: bool,
    scaling_factor: f64,
}

pub async fn load_grading_standard_by_id(
    pool: &PgPool,
    id: i64,
) -> Result<Option<GradingStandardData>, sqlx::Error> {
    if id <= 0 {
        return Ok(None);
    }
    let row: Option<RawGradingStandardRow> = sqlx::query_as(
        "SELECT data, version, COALESCE(points_based, FALSE) AS points_based,
                COALESCE(scaling_factor::float8, 1.0) AS scaling_factor
         FROM grading_standards
         WHERE id = $1",
    )
    .bind(id)
    .fetch_optional(pool)
    .await?;
    Ok(row.and_then(|r| {
        GradingStandardData::from_yaml(r.data.as_deref(), r.version, r.points_based, r.scaling_factor)
    }))
}

pub async fn resolve_grading_standard_or_default(
    pool: &PgPool,
    asg: &GradingAssignmentRow,
    course: &GradingCourseRow,
    now: NaiveDateTime,
) -> Result<GradingStandardData, sqlx::Error> {
    resolve_grading_standard_id_or_default(pool, asg.grading_standard_id, course, now).await
}

/// Resolve an assignment's scheme when a projection already has its
/// `grading_standard_id` (conditional release trigger assignments).
pub async fn resolve_grading_standard_id_or_default(
    pool: &PgPool,
    grading_standard_id: Option<i64>,
    course: &GradingCourseRow,
    now: NaiveDateTime,
) -> Result<GradingStandardData, sqlx::Error> {
    if let Some(id) = grading_standard_id.filter(|&i| i > 0) {
        if let Some(gs) = load_grading_standard_by_id(pool, id).await? {
            return Ok(gs);
        }
    }
    course_standard_or_default(pool, course, now).await
}

/// Course#grading_standard_or_default, including the inherited account scheme.
pub async fn course_standard_or_default(
    pool: &PgPool,
    course: &GradingCourseRow,
    now: NaiveDateTime,
) -> Result<GradingStandardData, sqlx::Error> {
    if let Some(id) = course.grading_standard_id.filter(|&i| i > 0) {
        if let Some(gs) = load_grading_standard_by_id(pool, id).await? {
            return Ok(gs);
        }
    }
    if !course.is_concluded(now) {
        // Walk account_chain starting from course.account_id
        let mut acct_id = Some(course.account_id);
        let mut seen = HashSet::new();
        while let Some(aid) = acct_id {
            if !seen.insert(aid) {
                break;
            }
            let row: Option<(Option<i64>, Option<i64>)> = sqlx::query_as(
                "SELECT grading_standard_id, parent_account_id FROM accounts WHERE id = $1",
            )
            .bind(aid)
            .fetch_optional(pool)
            .await?;
            let Some((gs_id, parent)) = row else { break };
            if let Some(id) = gs_id.filter(|&i| i > 0) {
                if let Some(gs) = load_grading_standard_by_id(pool, id).await? {
                    return Ok(gs);
                }
            }
            acct_id = parent;
        }
    }
    Ok(GradingStandardData::default_scheme())
}

#[derive(Clone, Debug, FromRow)]
pub struct LatePolicyRow {
    pub missing_submission_deduction_enabled: bool,
    pub missing_submission_deduction: f64,
    pub late_submission_deduction_enabled: bool,
    pub late_submission_deduction: f64,
    pub late_submission_interval: String,
    pub late_submission_minimum_percent_enabled: bool,
    pub late_submission_minimum_percent: f64,
}

pub async fn load_late_policy(
    pool: &PgPool,
    course_id: i64,
) -> Result<Option<LatePolicyRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT missing_submission_deduction_enabled,
                missing_submission_deduction::float8 AS missing_submission_deduction,
                late_submission_deduction_enabled,
                late_submission_deduction::float8 AS late_submission_deduction,
                late_submission_interval,
                late_submission_minimum_percent_enabled,
                late_submission_minimum_percent::float8 AS late_submission_minimum_percent
         FROM late_policies
         WHERE course_id = $1
         LIMIT 1",
    )
    .bind(course_id)
    .fetch_optional(pool)
    .await
}

/// Full `public.submissions` row for mutation & `simply_versioned` YAML snapshots.
#[derive(Clone, Debug, FromRow)]
pub struct SubmissionFullRow {
    pub id: i64,
    pub body: Option<String>,
    pub url: Option<String>,
    pub attachment_id: Option<i64>,
    pub grade: Option<String>,
    pub score: Option<f64>,
    pub submitted_at: Option<WideTime>,
    pub assignment_id: i64,
    pub user_id: i64,
    pub submission_type: Option<String>,
    pub workflow_state: String,
    pub created_at: Option<NaiveDateTime>,
    pub updated_at: Option<NaiveDateTime>,
    pub group_id: Option<i64>,
    pub attachment_ids: Option<String>,
    pub processed: Option<bool>,
    pub grade_matches_current_submission: Option<bool>,
    pub published_score: Option<f64>,
    pub published_grade: Option<String>,
    pub graded_at: Option<WideTime>,
    pub student_entered_score: Option<f64>,
    pub grader_id: Option<i64>,
    pub media_comment_id: Option<String>,
    pub media_comment_type: Option<String>,
    pub quiz_submission_id: Option<i64>,
    pub submission_comments_count: Option<i32>,
    pub attempt: Option<i32>,
    pub media_object_id: Option<i64>,
    pub turnitin_data: Option<String>,
    pub cached_due_date: Option<crate::civil_date::WideTime>,
    pub excused: Option<bool>,
    pub graded_anonymously: Option<bool>,
    pub late_policy_status: Option<String>,
    pub points_deducted: Option<f64>,
    pub grading_period_id: Option<i64>,
    pub seconds_late_override: Option<i64>,
    pub lti_user_id: Option<String>,
    pub anonymous_id: Option<String>,
    pub last_comment_at: Option<NaiveDateTime>,
    pub extra_attempts: Option<i32>,
    pub posted_at: Option<WideTime>,
    pub cached_quiz_lti: bool,
    pub cached_tardiness: Option<String>,
    pub course_id: i64,
    pub root_account_id: Option<i64>,
    pub redo_request: bool,
    pub resource_link_lookup_uuid: Option<String>,
    pub proxy_submitter_id: Option<i64>,
    pub custom_grade_status_id: Option<i64>,
    pub sticker: Option<String>,
    pub body_word_count: Option<i32>,
    pub lti_id: Option<String>,
    pub real_submitter_id: Option<i64>,
    pub posted_comments_at: Option<NaiveDateTime>,
}

const SUB_FULL_COLS: &str = "id, body, url, attachment_id, grade, score, submitted_at,
    assignment_id, user_id, submission_type, workflow_state, created_at, updated_at,
    group_id, attachment_ids, processed, grade_matches_current_submission,
    published_score, published_grade, graded_at, student_entered_score, grader_id,
    media_comment_id, media_comment_type, quiz_submission_id, submission_comments_count,
    attempt, media_object_id, turnitin_data, cached_due_date, excused, graded_anonymously,
    late_policy_status, points_deducted::float8 AS points_deducted, grading_period_id,
    seconds_late_override, lti_user_id, anonymous_id, last_comment_at, extra_attempts,
    posted_at, cached_quiz_lti, cached_tardiness, course_id, root_account_id,
    redo_request, resource_link_lookup_uuid::text AS resource_link_lookup_uuid,
    proxy_submitter_id, custom_grade_status_id, sticker, body_word_count, lti_id,
    real_submitter_id, posted_comments_at";

pub async fn load_submission_by_id(
    pool: &PgPool,
    id: i64,
) -> Result<Option<SubmissionFullRow>, sqlx::Error> {
    sqlx::query_as(&format!(
        "SELECT {SUB_FULL_COLS} FROM submissions WHERE id = $1"
    ))
    .bind(id)
    .fetch_optional(pool)
    .await
}

pub async fn load_submission_any_state(
    pool: &PgPool,
    assignment_id: i64,
    user_id: i64,
) -> Result<Option<SubmissionFullRow>, sqlx::Error> {
    sqlx::query_as(&format!(
        "SELECT {SUB_FULL_COLS} FROM submissions
         WHERE assignment_id = $1 AND user_id = $2
         ORDER BY id ASC LIMIT 1"
    ))
    .bind(assignment_id)
    .bind(user_id)
    .fetch_optional(pool)
    .await
}

/// Find or create a `Submission` matching `AbstractAssignment#find_or_create_submission`
/// (with `anonymous_id` and `lti_id` populated).
// write-safety: a lazy find-or-create; Rails' rerun finds the row
pub async fn find_or_create_submission_full(
    pool: &PgPool,
    course_id: i64,
    assignment_id: i64,
    user_id: i64,
    root_account_id: i64,
    now: NaiveDateTime,
) -> Result<SubmissionFullRow, sqlx::Error> {
    if let Some(sub) = load_submission_any_state(pool, assignment_id, user_id).await? {
        return Ok(sub);
    }
    let existing_anons: Vec<String> = sqlx::query_scalar(
        "SELECT anonymous_id FROM submissions
         WHERE assignment_id = $1 AND anonymous_id IS NOT NULL",
    )
    .bind(assignment_id)
    .fetch_all(pool)
    .await?;
    let anon_set: HashSet<String> = existing_anons.into_iter().collect();
    let anon_id = generate_anonymous_id(&anon_set);
    let lti_id = generate_uuid_v4();

    let id: i64 = { let mut scope = crate::shards::WriteScope::for_parent(pool, course_id).await?; let __raw = sqlx::query_scalar(
        "INSERT INTO submissions
            (assignment_id, user_id, course_id, root_account_id, workflow_state,
             anonymous_id, lti_id, created_at, updated_at)
         VALUES ($1, $2, $3, $4, 'unsubmitted', $5, $6, $7, $7)
         ON CONFLICT (assignment_id, user_id) DO UPDATE SET updated_at = submissions.updated_at
         RETURNING id",
    )
    .bind(scope.stored(assignment_id)?)
    .bind(scope.stored(user_id)?)
    .bind(scope.stored(course_id)?)
    .bind(scope.stored(root_account_id)?)
    .bind(&anon_id)
    .bind(&lti_id)
    .bind(now)
    .fetch_one(&mut *scope.tx)
    .await?; let __r = scope.returned(__raw)?; scope.tx.commit().await?; __r };
    Ok(load_submission_by_id(pool, id)
        .await?
        .expect("just inserted submission"))
}

/// The two proxy timestamps share a zone within the serialized webhook.
/// When loaded back into a submission version, that zone is distinct
/// from the surrounding submission's zone.
fn turnitin_yaml(value: Yaml, anchor: u32) -> yaml::RubyValue {
    use yaml::RubyValue as R;
    let mut data = R::from(value);
    if let R::Hash(entries) = &mut data
        && let Some((_, R::Hash(info))) = entries.iter_mut().find(|(k, _)| matches!(k, R::Symbol(s) if s == "webhook_info"))
    {
        let mut written = false;
        for (key, value) in info {
            if !matches!(key, R::Symbol(s) if matches!(s.as_str(), "tool_proxy_created_at" | "tool_proxy_updated_at")) {
                continue;
            }
            restore_time_zone(value, &mut written, anchor);
        }
    }
    data
}

fn restore_time_zone(value: &mut yaml::RubyValue, written: &mut bool, anchor: u32) {
    use yaml::RubyValue as R;
    if let R::Time(time) = value {
        *value = submission_time(*time, written, anchor);
    } else if let R::Object { class, ivars } = value
        && class == "ActiveSupport::TimeWithZone"
        && let Some((_, zone)) = ivars.iter_mut().find(|(k, _)| matches!(k, R::Str(s) if s == "zone"))
    {
        // YAML decoding has expanded the alias.
        *zone = if *written { R::Alias(anchor) } else { R::Anchor(anchor, Box::new(zone.clone())) };
        *written = true;
    }
}

fn submission_time(t: YamlTime, written: &mut bool, anchor: u32) -> yaml::RubyValue {
    use yaml::RubyValue as R;
    let zone = if *written {
        R::Alias(anchor)
    } else {
        *written = true;
        R::Anchor(anchor, Box::new(R::Object {
            class: "ActiveSupport::TimeZone".into(),
            ivars: vec![(R::Str("name".into()), R::Str("Etc/UTC".into()))],
        }))
    };
    R::Object {
        class: "ActiveSupport::TimeWithZone".into(),
        ivars: vec![
            (R::Str("utc".into()), R::Time(t)),
            (R::Str("zone".into()), zone),
            (R::Str("time".into()), R::Time(t)),
        ],
    }
}

impl SubmissionFullRow {
    pub fn has_submission(&self) -> bool {
        self.submission_type.is_some()
    }

    pub fn excused_bool(&self) -> bool {
        self.excused.unwrap_or(false)
    }

    pub fn graded(&self) -> bool {
        self.excused_bool() || (self.score.is_some() && self.workflow_state == "graded")
    }

    pub fn needs_grading(&self) -> bool {
        self.submission_type.is_some()
            && (self.workflow_state == "pending_review"
                || (matches!(self.workflow_state.as_str(), "submitted" | "graded")
                    && (self.score.is_none()
                        || !self.grade_matches_current_submission.unwrap_or(false))))
    }

    pub fn entered_score(&self) -> Option<f64> {
        self.score.map(|s| s + self.points_deducted.unwrap_or(0.0))
    }

    pub fn seconds_late(&self, now: NaiveDateTime, checkpoint_completion_time: Option<WideTime>) -> i64 {
        if self.late_policy_status.as_deref() == Some("late") {
            return self.seconds_late_override.unwrap_or(0);
        }
        let Some(due) = self.cached_due_date else {
            return 0;
        };
        let mut t = self.submitted_at.unwrap_or_else(|| now.into()).unix_nanos();
        if self.submission_type.as_deref() == Some("online_quiz") || self.cached_quiz_lti {
            t -= 60_000_000_000;
        }
        if let Some(ct) = checkpoint_completion_time {
            t = ct.unix_nanos();
        }
        ((t - WideTime::from(due).unix_nanos()).max(0) / 1_000_000_000) as i64
    }

    pub fn late(&self, now: NaiveDateTime, checkpoint_completion_time: Option<WideTime>) -> bool {
        if self.excused_bool() || self.custom_grade_status_id.is_some() {
            return false;
        }
        if let Some(ref lps) = self.late_policy_status {
            return lps == "late";
        }
        self.submitted_at.is_some() && self.seconds_late(now, checkpoint_completion_time) > 0
    }

    pub fn missing(
        &self,
        asg: &GradingAssignmentRow,
        now: NaiveDateTime,
        checkpoint_completion_time: Option<WideTime>,
    ) -> bool {
        if self.excused_bool() || self.custom_grade_status_id.is_some() {
            return false;
        }
        if self.grader_id.is_some() && self.late_policy_status.is_none() {
            return false;
        }
        if let Some(ref lps) = self.late_policy_status {
            return lps == "missing";
        }
        if self.submitted_at.is_some() {
            return false;
        }
        if self.seconds_late(now, checkpoint_completion_time) <= 0 {
            return false;
        }
        self.cached_quiz_lti || asg.external_tool_tag_has_quiz_lti || asg.expects_submission()
    }

    pub fn extended(&self) -> bool {
        if self.excused_bool() || self.custom_grade_status_id.is_some() {
            return false;
        }
        self.late_policy_status.as_deref() == Some("extended")
    }

    /// Encode attributes to Psych YAML matching `SimplyVersioned::Version`.
    pub fn to_version_yaml(&self) -> String {
        if self.turnitin_data.as_deref().is_some_and(|s| s.contains(":webhook_info:")) {
            use yaml::RubyValue as R;
            let entries = self.version_entries().into_iter().map(|(k, v)| {
                let value = if matches!(&k, Yaml::Str(name) if name == "turnitin_data") {
                    turnitin_yaml(v, 1)
                } else {
                    R::from(v)
                };
                (R::from(k), value)
            }).collect();
            return yaml::encode_ruby(&R::Hash(entries));
        }
        yaml::encode(&Yaml::Hash(self.version_entries()))
    }

    /// [`Self::to_version_yaml`] for a record loaded from the database and
    /// saved: Rails lists the attributes the save assigned (`leading`) first,
    /// and its times are `ActiveSupport::TimeWithZone`s sharing one zone.
    pub fn to_loaded_version_yaml(&self, leading: &[&str]) -> String {
        yaml::encode_ruby(&canvas_core::yaml::RubyValue::Hash(self.loaded_ruby_entries(leading)))
    }

    /// [`Self::to_loaded_version_yaml`] where two attributes hold one
    /// `TimeWithZone` object. Psych numbers anchors on the second visit, so
    /// the pair's anchor follows the zone's when the zone repeats first.
    pub fn to_loaded_version_yaml_sharing(&self, leading: &[&str], a: &str, b: &str) -> String {
        use canvas_core::yaml::RubyValue as R;
        let mut entries = self.loaded_ruby_entries(leading);
        let is_twz = |v: &R| matches!(v, R::Object { class, .. } if class == "ActiveSupport::TimeWithZone");
        let pos = |name: &str| entries.iter().position(|(k, v)| matches!(k, R::Str(s) if s == name) && is_twz(v));
        let (Some(x), Some(y)) = (pos(a), pos(b)) else {
            return yaml::encode_ruby(&R::Hash(entries));
        };
        let (first, second) = (x.min(y), x.max(y));
        let zone_repeats_first = entries[..second].iter().filter(|(_, v)| is_twz(v)).count() >= 2;
        let id = if zone_repeats_first {
            2
        } else {
            fn renumber(v: &mut R) {
                match v {
                    R::Anchor(n, inner) => {
                        *n = 2;
                        renumber(inner);
                    }
                    R::Alias(n) => *n = 2,
                    R::Object { ivars: kv, .. } | R::Hash(kv) | R::HashWithIndifferentAccess(kv) => {
                        kv.iter_mut().for_each(|(_, x)| renumber(x));
                    }
                    R::Array(items) => items.iter_mut().for_each(renumber),
                    _ => {}
                }
            }
            entries.iter_mut().for_each(|(_, v)| renumber(v));
            1
        };
        let shared = std::mem::replace(&mut entries[first].1, R::Nil);
        entries[first].1 = R::Anchor(id, Box::new(shared));
        entries[second].1 = R::Alias(id);
        yaml::encode_ruby(&R::Hash(entries))
    }

    /// The in-memory `attributes` of [`Self::to_loaded_version_yaml`], for
    /// documents that embed them (the submission's stream item data).
    pub fn loaded_ruby_entries(&self, leading: &[&str]) -> Vec<(canvas_core::yaml::RubyValue, canvas_core::yaml::RubyValue)> {
        let mut entries = self.version_entries();
        let key_is = |k: &Yaml, name: &str| matches!(k, Yaml::Str(s) if s == name);
        let mut ordered = Vec::with_capacity(entries.len());
        for name in leading {
            if let Some(i) = entries.iter().position(|(k, _)| key_is(k, name)) {
                ordered.push(entries.remove(i));
            }
        }
        ordered.extend(entries);
        Self::loaded_version_attributes(ordered)
    }

    /// Serialize historical attributes with the same time zone anchors
    /// as a freshly loaded Submission, retaining the historical values.
    pub fn loaded_version_attributes(ordered: Vec<(Yaml, Yaml)>) -> Vec<(yaml::RubyValue, yaml::RubyValue)> {
        use canvas_core::yaml::RubyValue as R;
        let key_is = |k: &Yaml, name: &str| matches!(k, Yaml::Str(s) if s == name);
        let mut zone_written = false;
        let out: Vec<(R, R)> = ordered
            .into_iter()
            .map(|(k, v)| {
                let v = match v {
                    other if key_is(&k, "turnitin_data") => turnitin_yaml(other, 2),
                    other => {
                        let mut value = R::from(other);
                        restore_time_zone(&mut value, &mut zone_written, 1);
                        value
                    }
                };
                (R::from(k), v)
            })
            .collect();
        out
    }

    fn version_entries(&self) -> Vec<(Yaml, Yaml)> {
        let opt_str = |v: &Option<String>| match v {
            Some(s) => Yaml::Str(s.clone()),
            None => Yaml::Nil,
        };
        let opt_i64 = |v: Option<i64>| match v {
            Some(n) => Yaml::Int(n),
            None => Yaml::Nil,
        };
        let opt_i32 = |v: Option<i32>| match v {
            Some(n) => Yaml::Int(i64::from(n)),
            None => Yaml::Nil,
        };
        let opt_f64 = |v: Option<f64>| match v {
            Some(x) => Yaml::Float(x),
            None => Yaml::Nil,
        };
        let opt_bool = |v: Option<bool>| match v {
            Some(b) => Yaml::Bool(b),
            None => Yaml::Nil,
        };
        let opt_time = |v: Option<NaiveDateTime>| match v {
            Some(dt) => Yaml::Time(YamlTime {
                year: dt.year(),
                month: dt.month() as u8,
                day: dt.day() as u8,
                hour: dt.hour() as u8,
                min: dt.minute() as u8,
                sec: dt.second() as u8,
                nsec: dt.nanosecond(),
                utc: true,
                utc_offset: 0,
            }),
            None => Yaml::Nil,
        };
        let wide_time = |v: Option<WideTime>| match v {
            Some(t) => {
                let mut value = opt_time(Some(t.representative));
                if let Yaml::Time(ref mut utc) = value {
                    utc.year = t.year as i32;
                }
                value
            }
            None => Yaml::Nil,
        };
        let turnitin_val = self
            .turnitin_data
            .as_deref()
            .filter(|s| !s.trim().is_empty())
            .and_then(|s| yaml::decode(s).ok())
            .unwrap_or_else(|| Yaml::Hash(vec![]));

        let entries: Vec<(Yaml, Yaml)> = vec![
            (Yaml::Str("id".into()), Yaml::Int(self.id)),
            (Yaml::Str("body".into()), opt_str(&self.body)),
            (Yaml::Str("url".into()), opt_str(&self.url)),
            (Yaml::Str("attachment_id".into()), opt_i64(self.attachment_id)),
            (Yaml::Str("grade".into()), opt_str(&self.grade)),
            (Yaml::Str("score".into()), opt_f64(self.score)),
            (Yaml::Str("submitted_at".into()), wide_time(self.submitted_at)),
            (Yaml::Str("assignment_id".into()), Yaml::Int(self.assignment_id)),
            (Yaml::Str("user_id".into()), Yaml::Int(self.user_id)),
            (Yaml::Str("submission_type".into()), opt_str(&self.submission_type)),
            (Yaml::Str("workflow_state".into()), Yaml::Str(self.workflow_state.clone())),
            (Yaml::Str("created_at".into()), opt_time(self.created_at)),
            (Yaml::Str("updated_at".into()), opt_time(self.updated_at)),
            (Yaml::Str("group_id".into()), opt_i64(self.group_id)),
            (Yaml::Str("attachment_ids".into()), opt_str(&self.attachment_ids)),
            (Yaml::Str("processed".into()), opt_bool(self.processed)),
            (
                Yaml::Str("grade_matches_current_submission".into()),
                opt_bool(self.grade_matches_current_submission),
            ),
            (Yaml::Str("published_score".into()), opt_f64(self.published_score)),
            (Yaml::Str("published_grade".into()), opt_str(&self.published_grade)),
            (Yaml::Str("graded_at".into()), wide_time(self.graded_at)),
            (Yaml::Str("student_entered_score".into()), opt_f64(self.student_entered_score)),
            (Yaml::Str("grader_id".into()), opt_i64(self.grader_id)),
            (Yaml::Str("media_comment_id".into()), opt_str(&self.media_comment_id)),
            (Yaml::Str("media_comment_type".into()), opt_str(&self.media_comment_type)),
            (Yaml::Str("quiz_submission_id".into()), opt_i64(self.quiz_submission_id)),
            (
                Yaml::Str("submission_comments_count".into()),
                opt_i32(self.submission_comments_count),
            ),
            (Yaml::Str("attempt".into()), opt_i32(self.attempt)),
            (Yaml::Str("media_object_id".into()), opt_i64(self.media_object_id)),
            (Yaml::Str("turnitin_data".into()), turnitin_val),
            (Yaml::Str("cached_due_date".into()), self.cached_due_date.map_or(Yaml::Nil, crate::assignment_versions::yaml_time)),
            (Yaml::Str("excused".into()), opt_bool(self.excused)),
            (Yaml::Str("graded_anonymously".into()), opt_bool(self.graded_anonymously)),
            (Yaml::Str("late_policy_status".into()), opt_str(&self.late_policy_status)),
            (Yaml::Str("points_deducted".into()), self.points_deducted.and_then(ruby_bigdecimal).map_or(Yaml::Nil, Yaml::BigDecimal)),
            (Yaml::Str("grading_period_id".into()), opt_i64(self.grading_period_id)),
            (Yaml::Str("seconds_late_override".into()), opt_i64(self.seconds_late_override)),
            (Yaml::Str("lti_user_id".into()), opt_str(&self.lti_user_id)),
            (Yaml::Str("anonymous_id".into()), opt_str(&self.anonymous_id)),
            (Yaml::Str("last_comment_at".into()), opt_time(self.last_comment_at)),
            (Yaml::Str("extra_attempts".into()), opt_i32(self.extra_attempts)),
            (Yaml::Str("posted_at".into()), wide_time(self.posted_at)),
            (Yaml::Str("cached_quiz_lti".into()), Yaml::Bool(self.cached_quiz_lti)),
            (Yaml::Str("cached_tardiness".into()), opt_str(&self.cached_tardiness)),
            (Yaml::Str("course_id".into()), Yaml::Int(self.course_id)),
            (Yaml::Str("root_account_id".into()), opt_i64(self.root_account_id)),
            (Yaml::Str("redo_request".into()), Yaml::Bool(self.redo_request)),
            (
                Yaml::Str("resource_link_lookup_uuid".into()),
                opt_str(&self.resource_link_lookup_uuid),
            ),
            (Yaml::Str("proxy_submitter_id".into()), opt_i64(self.proxy_submitter_id)),
            (Yaml::Str("custom_grade_status_id".into()), opt_i64(self.custom_grade_status_id)),
            (Yaml::Str("sticker".into()), opt_str(&self.sticker)),
            (Yaml::Str("body_word_count".into()), opt_i32(self.body_word_count)),
            (Yaml::Str("lti_id".into()), opt_str(&self.lti_id)),
            (Yaml::Str("real_submitter_id".into()), opt_i64(self.real_submitter_id)),
            (Yaml::Str("posted_comments_at".into()), opt_time(self.posted_comments_at)),
        ];
        entries
    }
}

// ---------------------------------------------------------------------------
// Pre-write guards (no DB side effects if any guard fires)
// ---------------------------------------------------------------------------

/// `Submission#update_line_item_result`: give the submission a result on the
/// assignment's first line item, then `Lti::Result.update_score_for_submission`.
async fn update_line_item_result(
    pool: &PgPool,
    assignment_id: i64,
    sub: &SubmissionFullRow,
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, assignment_id).await?;
    let has_result: bool = sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM lti_results WHERE submission_id = $1)")
        .bind(scope.stored(sub.id)?)
        .fetch_one(&mut *scope.tx)
        .await?;
    if !has_result {
        // `assignment.line_items.first&.results&.create!`; `set_root_account`
        sqlx::query(
            "INSERT INTO lti_results (lti_line_item_id, user_id, submission_id, root_account_id, created_at, updated_at)
             SELECT li.id, $2, $3, COALESCE($4, li.root_account_id), $5, $5
             FROM lti_line_items li WHERE li.assignment_id = $1 ORDER BY li.id LIMIT 1",
        )
        .bind(scope.stored(assignment_id)?)
        .bind(scope.stored(sub.user_id)?)
        .bind(scope.stored(sub.id)?)
        .bind(scope.stored_opt(sub.root_account_id)?)
        .bind(now)
        .execute(&mut *scope.tx)
        .await?;
    }
    sqlx::query(
        "UPDATE lti_results SET result_score = $2,
           result_maximum = COALESCE(result_maximum,
             (SELECT a.points_possible FROM assignments a, submissions s
              WHERE a.id = s.assignment_id AND s.id = $1), 0)
         WHERE submission_id = $1",
    )
    .bind(scope.stored(sub.id)?)
    .bind(sub.score)
    .execute(&mut *scope.tx)
    .await?;
    scope.tx.commit().await?;
    Ok(())
}

/// Submission writes run inside the request's module-action collector.
/// It drains the conditional-release, progression, notification and observer
/// callbacks after saving. Preflight-only callers need no collector.
fn require_module_actions() -> Result<(), GradeError> {
    if !crate::module_events::active() {
        return Err(GradeError::Db(sqlx::Error::Protocol(
            "submission save without a module action collector".into(),
        )));
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// Enrollment, group, grading period, and post-policy helpers
// ---------------------------------------------------------------------------

pub async fn is_admin_visible_student(
    pool: &PgPool,
    course_id: i64,
    user_id: i64,
) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT EXISTS(
            SELECT 1 FROM enrollments
            WHERE course_id = $1 AND user_id = $2
              AND workflow_state NOT IN ('rejected', 'completed', 'deleted')
              AND type IN ('StudentEnrollment', 'StudentViewEnrollment')
         )",
    )
    .bind(course_id)
    .bind(user_id)
    .fetch_one(pool)
    .await
}

/// `AbstractAssignment#group_students(student)` -> `(Option<group_id>, Vec<user_id>)`.
pub async fn group_students(
    pool: &PgPool,
    course_id: i64,
    group_category_id: Option<i64>,
    student_id: i64,
) -> Result<(Option<i64>, Vec<i64>), sqlx::Error> {
    let Some(cat_id) = group_category_id else {
        return Ok((None, vec![student_id]));
    };
    let group_id = sdb::find_user_group_in_category(pool, cat_id, student_id).await?;
    let Some(gid) = group_id else {
        return Ok((None, vec![student_id]));
    };
    let members: Vec<i64> = sqlx::query_scalar(
        "SELECT DISTINCT u.id
         FROM users u
         INNER JOIN group_memberships gm ON gm.user_id = u.id
         INNER JOIN enrollments e ON e.user_id = u.id
         WHERE gm.group_id = $1 AND gm.workflow_state = 'accepted'
           AND e.course_id = $2
           AND e.workflow_state NOT IN ('rejected', 'completed', 'deleted')
           AND e.type IN ('StudentEnrollment', 'StudentViewEnrollment')
         ORDER BY u.id ASC",
    )
    .bind(gid)
    .bind(course_id)
    .fetch_all(pool)
    .await?;
    if members.is_empty() {
        Ok((Some(gid), vec![student_id]))
    } else {
        Ok((Some(gid), members))
    }
}

pub async fn grading_period_is_closed(
    pool: &PgPool,
    grading_period_id: Option<i64>,
    now: NaiveDateTime,
) -> Result<bool, sqlx::Error> {
    let Some(gp_id) = grading_period_id else {
        return Ok(false);
    };
    let close_date: Option<Option<NaiveDateTime>> = sqlx::query_scalar(
        "SELECT close_date FROM grading_periods
         WHERE id = $1 AND workflow_state = 'active'",
    )
    .bind(gp_id)
    .fetch_optional(pool)
    .await?;
    Ok(close_date.flatten().is_some_and(|cd| cd <= now))
}

pub async fn find_active_custom_grade_status(
    pool: &PgPool,
    root_account_id: i64,
    status_id: i64,
) -> Result<Option<i64>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT id FROM custom_grade_statuses
         WHERE id = $1 AND root_account_id = $2 AND workflow_state = 'active'",
    )
    .bind(status_id)
    .bind(root_account_id)
    .fetch_optional(pool)
    .await
}

pub async fn find_checkpoint_assignment(
    pool: &PgPool,
    parent_assignment_id: i64,
    tag: &str,
) -> Result<Option<i64>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT id FROM assignments
         WHERE parent_assignment_id = $1
           AND type = 'SubAssignment'
           AND sub_assignment_tag = $2
           AND workflow_state <> 'deleted'
         ORDER BY id ASC LIMIT 1",
    )
    .bind(parent_assignment_id)
    .bind(tag)
    .fetch_optional(pool)
    .await
}

async fn has_previous_graded_version(pool: &PgPool, sub_id: i64) -> Result<bool, sqlx::Error> {
    let yamls: Vec<Option<String>> = sqlx::query_scalar(
        "SELECT yaml FROM versions
         WHERE versionable_type = 'Submission' AND versionable_id = $1",
    )
    .bind(sub_id)
    .fetch_all(pool)
    .await?;
    for y in yamls.into_iter().flatten() {
        if let Ok(doc) = yaml::decode(&y) {
            if let Some(Yaml::Str(g)) = doc.get("grade") {
                if !g.is_empty() {
                    return Ok(true);
                }
            }
        }
    }
    Ok(false)
}

async fn previous_version_grade_snapshot(
    pool: &PgPool,
    sub_id: i64,
    current_version_number: i32,
) -> Result<(Option<String>, Option<f64>, bool), sqlx::Error> {
    // `submission.versions.previous`: version with largest number < current_version_number
    let prev_yaml: Option<Option<String>> = sqlx::query_scalar(
        "SELECT yaml FROM versions
         WHERE versionable_type = 'Submission' AND versionable_id = $1 AND number < $2
         ORDER BY number DESC LIMIT 1",
    )
    .bind(sub_id)
    .bind(current_version_number)
    .fetch_optional(pool)
    .await?;
    let Some(raw) = prev_yaml.flatten() else {
        return Ok((None, None, false));
    };
    let Ok(doc) = yaml::decode(&raw) else {
        return Ok((None, None, false));
    };
    let grade = doc.get("grade").and_then(|v| v.as_str()).map(str::to_string);
    let score = doc.get("score").and_then(|v| v.as_f64());
    let excused = doc.get("excused").and_then(|v| v.as_bool()).unwrap_or(false);
    Ok((grade, score, excused))
}

async fn insert_submission_version_and_index(
    pool: &PgPool,
    sub: &SubmissionFullRow,
    yaml_body: String,
    now: NaiveDateTime,
) -> Result<i32, sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, sub.id).await?;
    let local_yaml = scope.localize_yaml_ids(&yaml_body);
    let (ver_id, ver_num): (i64, i32) = sqlx::query_as(
        &format!(
        "INSERT INTO {table} (versionable_id, versionable_type, number, yaml, created_at)
         VALUES ($1, 'Submission',
                 COALESCE((SELECT MAX(number) FROM versions
                           WHERE versionable_id = $1 AND versionable_type = 'Submission'), 0) + 1,
                 $2, $3)
         RETURNING id, number",
        table = crate::assignment_versions::versions_table(sub.id),
    ),
    )
    .bind(scope.stored(sub.id)?)
    .bind(&local_yaml)
    .bind(now)
    .fetch_one(&mut *scope.tx)
    .await?;

    sqlx::query(
        "INSERT INTO submission_versions
            (context_id, context_type, user_id, assignment_id, version_id, root_account_id, created_at, updated_at)
         VALUES ($1, 'Course', $2, $3, $4, $5, $6, $6)",
    )
    .bind(scope.stored(sub.course_id)?)
    .bind(scope.stored(sub.user_id)?)
    .bind(scope.stored(sub.assignment_id)?)
    .bind(ver_id)
    .bind(scope.stored_opt(sub.root_account_id)?)
    .bind(now)
    .execute(&mut *scope.tx)
    .await?;

    let __res = ver_num;
    scope.tx.commit().await?;
    Ok(__res)
}

/// `versions.current.yaml = ...; save` (no `on_update` callback, so no index row).
async fn update_current_submission_version(
    pool: &PgPool,
    sub: &SubmissionFullRow,
    yaml_body: String,
    number: i32,
) -> Result<(), sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, sub.id).await?;
    sqlx::query(
        "UPDATE versions SET yaml = $3
         WHERE versionable_type = 'Submission' AND versionable_id = $1 AND number = $2",
    )
    .bind(scope.stored(sub.id)?)
    .bind(number)
    .bind(scope.localize_yaml_ids(&yaml_body))
    .execute(&mut *scope.tx)
    .await?;
    scope.tx.commit().await?;
    Ok(())
}

async fn max_submission_version_number(pool: &PgPool, sub_id: i64) -> Result<i32, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT COALESCE(MAX(number), 0)::int FROM versions
         WHERE versionable_type = 'Submission' AND versionable_id = $1",
    )
    .bind(sub_id)
    .fetch_one(pool)
    .await
}

/// Auditors::GradeChange.bulk_record_submission_events uses insert_all
/// on the parent table. Its request ID is the current delayed job ID.
pub async fn record_bulk_grade_changes(
    pool: &PgPool, ids: &[i64], request: &str, now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    let mut events = Vec::with_capacity(ids.len());
    for &id in ids {
        let sub = load_submission_by_id(pool, id).await?.ok_or(sqlx::Error::RowNotFound)?;
        let asg = load_grading_assignment(pool, sub.assignment_id).await?.ok_or(sqlx::Error::RowNotFound)?;
        let course = load_grading_course(pool, asg.context_id).await?.ok_or(sqlx::Error::RowNotFound)?;
        let version = max_submission_version_number(pool, id).await?;
        let previous = previous_version_grade_snapshot(pool, id, version).await?;
        events.push((course, asg, sub, version, previous));
    }
    for (course, asg, sub, version, (grade, score, excused)) in events {
        let mut scope = crate::shards::WriteScope::for_parent(pool, course.id).await?;
        write_grade_change_audit(
            &mut scope, "auditor_grade_change_records", &course, &asg, &sub, version, grade.as_deref(),
            score, excused, asg.points_possible, request, now,
        ).await?;
        scope.tx.commit().await?;
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
async fn insert_grade_change_audit(
    pool: &PgPool,
    course: &GradingCourseRow,
    asg: &GradingAssignmentRow,
    sub: &SubmissionFullRow,
    version_number: i32,
    grade_before: Option<&str>,
    score_before: Option<f64>,
    excused_before: bool,
    points_possible_before: Option<f64>,
    request_id: &str,
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, course.id).await?;
    let table = auditors::ensure_grade_change_partition(&mut scope.tx, now).await?;
    write_grade_change_audit(
        &mut scope, &table, course, asg, sub, version_number, grade_before, score_before,
        excused_before, points_possible_before, request_id, now,
    ).await?;
    scope.tx.commit().await
}

#[allow(clippy::too_many_arguments)]
async fn write_grade_change_audit(
    scope: &mut crate::shards::WriteScope,
    table: &str,
    course: &GradingCourseRow,
    asg: &GradingAssignmentRow,
    sub: &SubmissionFullRow,
    version_number: i32,
    grade_before: Option<&str>,
    score_before: Option<f64>,
    excused_before: bool,
    points_possible_before: Option<f64>,
    request_id: &str,
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    let uuid = generate_uuid_v4();
    let autograded = sub.grader_id.is_some_and(|g| g < 0);
    let grader_id = if autograded { None } else { sub.grader_id };
    // Auditors::Record truncates created_at to whole seconds
    let created_at = now.with_nanosecond(0).unwrap_or(now);

    sqlx::query(&format!(
        "INSERT INTO {table} (
             uuid, account_id, root_account_id, assignment_id, context_id, context_type,
             event_type, excused_after, excused_before, grade_after, grade_before,
             graded_anonymously, grader_id, points_possible_after, points_possible_before,
             request_id, score_after, score_before, student_id, submission_id,
             submission_version_number, created_at, grading_period_id
         ) VALUES (
             $1, $2, $3, $4, $5, 'Course',
             'grade_change', $6, $7, $8, $9,
             $10, $11, $12, $21,
             $13, $14, $15, $16, $17,
             $18, $19, $20
         )"
    ))
    .bind(&uuid)
    .bind(scope.stored(course.account_id)?)
    .bind(scope.stored(course.root_account_id)?)
    .bind(scope.stored(asg.id)?)
    .bind(scope.stored(course.id)?)
    .bind(sub.excused_bool())
    .bind(excused_before)
    .bind(&sub.grade)
    .bind(grade_before)
    .bind(sub.graded_anonymously.unwrap_or(false))
    .bind(scope.stored_opt(grader_id)?)
    .bind(asg.points_possible)
    .bind(if request_id.is_empty() { "MISSING" } else { request_id })
    .bind(sub.score)
    .bind(score_before)
    .bind(scope.stored(sub.user_id)?)
    .bind(scope.stored(sub.id)?)
    .bind(version_number)
    .bind(created_at)
    .bind(scope.stored_opt(sub.grading_period_id)?)
    .bind(points_possible_before)
    .execute(&mut *scope.tx)
    .await?;
    Ok(())
}

async fn insert_anonymous_or_moderation_event(
    pool: &PgPool,
    asg: &GradingAssignmentRow,
    sub: &SubmissionFullRow,
    old_score: Option<f64>,
    old_grade: Option<&str>,
    old_excused: Option<bool>,
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    let mut parts: Vec<String> = Vec::new();
    if old_score != sub.score {
        parts.push(format!(
            "\"score\":[{},{}]",
            json_opt_f64(old_score),
            json_opt_f64(sub.score)
        ));
    }
    if old_grade != sub.grade.as_deref() {
        parts.push(format!(
            "\"grade\":[{},{}]",
            json_opt_str(old_grade),
            json_opt_str(sub.grade.as_deref())
        ));
    }
    if old_excused != sub.excused {
        parts.push(format!(
            "\"excused\":[{},{}]",
            json_opt_bool(old_excused),
            json_opt_bool(sub.excused)
        ));
    }
    if parts.is_empty() {
        return Ok(());
    }

    let mut scope = crate::shards::WriteScope::for_parent(pool, asg.id).await?;    let payload = format!("{{{}}}", parts.join(","));
    let autograded = sub.grader_id.is_some_and(|g| g < 0);
    let user_id = if autograded { None } else { sub.grader_id };
    sqlx::query(
        "INSERT INTO anonymous_or_moderation_events
            (assignment_id, user_id, submission_id, event_type, payload, created_at, updated_at)
         VALUES ($1, $2, $3, 'submission_updated', $4::jsonb, $5, $5)",
    )
    .bind(scope.stored(asg.id)?)
    .bind(user_id)
    .bind(scope.stored(sub.id)?)
    .bind(&payload)
    .bind(now)
    .execute(&mut *scope.tx)
    .await?;
    scope.tx.commit().await?;
    Ok(())
}

fn json_opt_f64(v: Option<f64>) -> String {
    match v {
        Some(x) if x.is_finite() => format!("{x}"),
        _ => "null".to_string(),
    }
}

fn json_opt_bool(v: Option<bool>) -> &'static str {
    match v {
        Some(true) => "true",
        Some(false) => "false",
        None => "null",
    }
}

fn json_opt_str(v: Option<&str>) -> String {
    match v {
        Some(s) => {
            let mut out = String::with_capacity(s.len() + 2);
            out.push('"');
            for c in s.chars() {
                match c {
                    '"' => out.push_str("\\\""),
                    '\\' => out.push_str("\\\\"),
                    '\n' => out.push_str("\\n"),
                    '\r' => out.push_str("\\r"),
                    '\t' => out.push_str("\\t"),
                    c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
                    c => out.push(c),
                }
            }
            out.push('"');
            out
        }
        None => "null".to_string(),
    }
}

async fn delete_ignores_after_save(
    pool: &PgPool,
    sub: &SubmissionFullRow,
) -> Result<(), sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, sub.id).await?;
    if sub.submission_type.is_some() || sub.excused_bool() {
        sqlx::query(
            "DELETE FROM ignores
             WHERE asset_type = 'Assignment' AND asset_id = $1 AND user_id = $2 AND purpose = 'submitting'",
        )
        .bind(scope.stored(sub.assignment_id)?)
        .bind(scope.stored(sub.user_id)?)
        .execute(&mut *scope.tx)
        .await?;

        let any_needs_grading: bool = sqlx::query_scalar(
            "SELECT EXISTS(
                SELECT 1 FROM submissions
                WHERE assignment_id = $1
                  AND submission_type IS NOT NULL
                  AND (excused = FALSE OR excused IS NULL)
                  AND (workflow_state = 'pending_review'
                       OR (workflow_state IN ('submitted', 'graded')
                           AND (score IS NULL OR grade_matches_current_submission = FALSE)))
             )",
        )
        .bind(scope.stored(sub.assignment_id)?)
        .fetch_one(&mut *scope.tx)
        .await?;
        if !any_needs_grading {
            sqlx::query(
                "DELETE FROM ignores
                 WHERE asset_type = 'Assignment' AND asset_id = $1
                   AND purpose = 'grading' AND permanent = FALSE",
            )
            .bind(scope.stored(sub.assignment_id)?)
            .execute(&mut *scope.tx)
            .await?;
        }
    }
    scope.tx.commit().await?;
    Ok(())
}

// ---------------------------------------------------------------------------
// Checkpoints::SubmissionAggregatorService
// ---------------------------------------------------------------------------

pub async fn aggregate_checkpoint_submissions(
    pool: &PgPool,
    parent_assignment_id: i64,
    student_id: i64,
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    let Some(parent_asg) = load_grading_assignment(pool, parent_assignment_id).await? else {
        return Ok(());
    };
    let Some(course) = load_grading_course(pool, parent_asg.context_id).await? else {
        return Ok(());
    };
    let parent_sub = find_or_create_submission_full(
        pool,
        parent_asg.context_id,
        parent_asg.id,
        student_id,
        parent_asg.root_account_id,
        now,
    )
    .await?;

    let child_subs: Vec<SubmissionFullRow> = sqlx::query_as(&format!(
        "SELECT {} FROM submissions s
         INNER JOIN assignments a ON a.id = s.assignment_id
         WHERE a.parent_assignment_id = $1 AND a.type = 'SubAssignment'
           AND a.workflow_state <> 'deleted'
           AND s.user_id = $2 AND s.workflow_state <> 'deleted'
         ORDER BY s.updated_at DESC",
        SUB_FULL_COLS
            .split(',')
            .map(|c| format!("s.{}", c.trim()))
            .collect::<Vec<_>>()
            .join(", ")
    ))
    .bind(parent_asg.id)
    .bind(student_id)
    .fetch_all(pool)
    .await?;

    if child_subs.is_empty() {
        return Ok(());
    }

    let gs = resolve_grading_standard_or_default(pool, &parent_asg, &course, now).await?;

    // sum(child_submissions, :score): nil if all nil, else sum of non-nil
    let sum_opt = |vals: Vec<Option<f64>>| -> Option<f64> {
        let mut any = false;
        let mut total = 0.0;
        for v in vals.into_iter().flatten() {
            any = true;
            total += v;
        }
        any.then_some(total)
    };
    let agg_score = sum_opt(child_subs.iter().map(|s| s.score).collect());
    let agg_pub_score = sum_opt(child_subs.iter().map(|s| s.published_score).collect());
    let agg_updated_at = child_subs.iter().filter_map(|s| s.updated_at).max();

    let most_recently_graded = child_subs
        .iter()
        .filter(|s| s.graded_at.is_some())
        .max_by_key(|s| s.graded_at);
    let agg_graded_anon = most_recently_graded.and_then(|s| s.graded_anonymously);
    let agg_graded_at = most_recently_graded.and_then(|s| s.graded_at);
    let agg_grader_id = most_recently_graded.and_then(|s| s.grader_id);

    let agg_excused = child_subs.iter().any(|s| s.excused_bool());

    let compute_agg_grade = |score: Option<f64>| -> Option<String> {
        if parent_asg.grading_type_str() == "pass_fail" {
            if child_subs.iter().all(|s| s.grade.is_none()) {
                return None;
            }
            return Some(
                if child_subs.iter().all(|s| s.grade.as_deref() == Some("complete")) {
                    "complete"
                } else {
                    "incomplete"
                }
                .to_string(),
            );
        }
        score.map(|sc| {
            score_to_grade(
                sc,
                None,
                parent_asg.points_possible,
                parent_asg.grading_type_str(),
                &gs,
            )
        })
    };
    let agg_grade = compute_agg_grade(agg_score);
    let agg_pub_grade = compute_agg_grade(agg_pub_score);

    // shared_attribute: if all equal (uniq.len == 1) -> that value, else None
    let agg_gp_id = {
        let set: HashSet<Option<i64>> = child_subs.iter().map(|s| s.grading_period_id).collect();
        if set.len() == 1 {
            child_subs[0].grading_period_id
        } else {
            None
        }
    };
    let agg_sub_type = {
        let set: HashSet<Option<&str>> = child_subs
            .iter()
            .map(|s| s.submission_type.as_deref())
            .collect();
        if set.len() == 1 {
            child_subs[0].submission_type.clone()
        } else {
            None
        }
    };

    // late_policy_status
    let mut child_asgs: HashMap<i64, GradingAssignmentRow> = HashMap::new();
    for s in &child_subs {
        if !child_asgs.contains_key(&s.assignment_id) {
            if let Some(ca) = load_grading_assignment(pool, s.assignment_id).await? {
                child_asgs.insert(ca.id, ca);
            }
        }
    }
    let agg_lps = if child_subs.iter().any(|s| s.late(now, None)) {
        Some("late".to_string())
    } else if child_subs
        .iter()
        .any(|s| child_asgs.get(&s.assignment_id).is_some_and(|ca| s.missing(ca, now, None)))
    {
        Some("missing".to_string())
    } else if child_subs.iter().any(|s| s.extended()) {
        Some("extended".to_string())
    } else if child_subs
        .iter()
        .any(|s| s.late_policy_status.as_deref() == Some("none"))
    {
        Some("none".to_string())
    } else {
        None
    };

    let agg_gmcs = if child_subs
        .iter()
        .any(|s| s.grade_matches_current_submission == Some(false))
    {
        Some(false)
    } else {
        child_subs
            .iter()
            .find_map(|s| s.grade_matches_current_submission)
    };

    let agg_posted_at = if child_subs.iter().all(|s| s.posted_at.is_some()) {
        child_subs.iter().filter_map(|s| s.posted_at).max()
    } else {
        None
    };

    let agg_wf = if child_subs.iter().any(|s| s.needs_grading()) {
        "pending_review".to_string()
    } else {
        let prio = |w: &str| match w {
            "pending_review" => 4,
            "unsubmitted" => 3,
            "submitted" => 2,
            "graded" => 1,
            _ => 0,
        };
        child_subs
            .iter()
            .max_by_key(|s| prio(&s.workflow_state))
            .map(|s| s.workflow_state.clone())
            .unwrap_or_else(|| "unsubmitted".to_string())
    };

    let agg_submitted_at = match agg_wf.as_str() {
        "unsubmitted" => None,
        "pending_review" | "submitted" => child_subs.iter().filter_map(|s| s.submitted_at).max(),
        _ => {
            if child_subs.iter().all(|s| s.submitted_at.is_some()) {
                child_subs.iter().filter_map(|s| s.submitted_at).max()
            } else {
                None
            }
        }
    };

    { let mut scope = crate::shards::WriteScope::for_parent(pool, student_id).await?; let __r = sqlx::query(
        "UPDATE submissions SET
            excused = $2,
            grade = $3,
            graded_at = $4::text::timestamp,
            graded_anonymously = $5,
            grader_id = $6,
            grade_matches_current_submission = $7,
            grading_period_id = $8,
            late_policy_status = $9,
            published_grade = $10,
            published_score = $11,
            posted_at = $12::text::timestamp,
            score = $13,
            submission_type = $14,
            submitted_at = $15::text::timestamp,
            updated_at = $16,
            workflow_state = $17
         WHERE id = $1",
    )
    .bind(parent_sub.id)
    .bind(agg_excused)
    .bind(&agg_grade)
    .bind(agg_graded_at.map(WideTime::pg_literal))
    .bind(agg_graded_anon)
    .bind(agg_grader_id)
    .bind(agg_gmcs)
    .bind(agg_gp_id)
    .bind(&agg_lps)
    .bind(&agg_pub_grade)
    .bind(agg_pub_score)
    .bind(agg_posted_at.map(WideTime::pg_literal))
    .bind(agg_score)
    .bind(&agg_sub_type)
    .bind(agg_submitted_at.map(WideTime::pg_literal))
    .bind(agg_updated_at.unwrap_or(now))
    .bind(&agg_wf)
    .execute(&mut *scope.tx)
    .await?; scope.tx.commit().await?; __r };

    Ok(())
}

// ---------------------------------------------------------------------------
// Core Submission save pipeline (mirrors Submission callbacks)
// ---------------------------------------------------------------------------

/// How `simply_versioned` treats this save (`explicit: true` on `Submission`).
#[derive(Clone, Copy, Default, PartialEq)]
enum Versioning {
    Disabled,
    /// plain `save!`: if `new_version_needed?`, update the current version,
    /// or create the first one
    #[default]
    Save,
    /// `with_versioning(explicit: false)`: always version; update the current one if any
    Forced,
    /// `with_versioning(explicit: true)`: always create a new version
    Explicit,
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum GradingMode {
    #[default]
    Individual,
    ApplyScore,
    Bulk,
    BulkRubric,
    ImportedRubric,
}

#[derive(Default)]
struct SaveOpts<'a> {
    /// Completing a pending classic quiz invokes grade_submission! within this save.
    completes_quiz: bool,
    regraded: bool,
    mode: GradingMode,
    audit_grade_changes: bool,
    versioning: Versioning,
    graded_anonymously_set: bool,
    post_manually: bool,
    discussion_checkpoints_enabled: bool,
    ignore_unposted_anonymous: bool,
    suspend_delete_submission_drafts: bool,
    request_id: &'a str,
    /// a record loaded and then saved: version yaml with these keys first
    /// (see [`SubmissionFullRow::to_loaded_version_yaml`])
    loaded_version_leading: Option<&'a [&'a str]>,
    /// `@already_sent_to_stream`: an earlier save of the same instance sent it
    already_sent_to_stream: bool,
    /// `update_submissions` suspends `update_assignment` and `touch_graders`
    suspend_assignment_callbacks: bool,
    /// `update_student_submissions`: `assignment_changed_not_sub` and `skip_grade_calc`
    assignment_changed: Option<AssignmentChanged>,
    /// `skip_grade_calc`: the caller recomputes scores
    skip_grade_calc: bool,
    /// `ProvisionalGrade#publish!`: a nested save leaves `saved_changes`
    /// empty by `grade_change_audit`, so no audit record is written
    skip_grade_change_audit: bool,
    /// the stream item's attribute order, when it differs from the version's
    stream_leading: Option<&'a [&'a str]>,
    /// `posted_at = graded_at`: both attributes hold one Time object
    posted_at_is_graded_at: bool,
}

/// An assignment change saving its graded submissions.
#[derive(Clone, Copy)]
struct AssignmentChanged {
    points_possible_before: Option<f64>,
}

/// `find_or_create_submissions` assigns `assignment` and `user`, then
/// `grade_student` the grade: the in-memory attribute order Rails versions.
const GRADE_LEADING: &[&str] = &["assignment_id", "user_id", "grade", "grader_id", "excused", "score"];
/// An excuse grades one student through `find_or_create_submission`, which
/// assigns no user to a submission it finds.
const EXCUSE_FOUND_LEADING: &[&str] = &["assignment_id", "grade", "grader_id", "excused", "score"];
/// `submit_homework`'s assignments, in order.
pub const SUBMIT_LEADING: &[&str] = &[
    "assignment_id",
    "user_id",
    "body",
    "url",
    "submission_type",
    "media_comment_id",
    "media_comment_type",
    "submitted_at",
    "attachment_ids",
    "late_policy_status",
    "seconds_late_override",
    "proxy_submitter_id",
    "grade_matches_current_submission",
    "attachment_id",
    "processed",
    "workflow_state",
    "group_id",
    "lti_user_id",
    "resource_link_lookup_uuid",
    "grade",
];

async fn save_submission_with_callbacks(
    pool: &PgPool,
    course: &GradingCourseRow,
    asg: &GradingAssignmentRow,
    gs: &GradingStandardData,
    late_policy: Option<&LatePolicyRow>,
    before: &SubmissionFullRow,
    sub: &mut SubmissionFullRow,
    opts: &SaveOpts<'_>,
    now: NaiveDateTime,
) -> Result<(), GradeError> {
    // Track changes relative to `before`
    let score_changed_initial = sub.score != before.score;
    let excused_changed_to_true = sub.excused == Some(true) && before.excused != Some(true);
    let custom_status_changed = sub.custom_grade_status_id != before.custom_grade_status_id;
    let lps_changed_initial = sub.late_policy_status != before.late_policy_status;
    let submitted_at_changed = sub.submitted_at != before.submitted_at;
    let slo_changed_initial = sub.seconds_late_override != before.seconds_late_override;

    // 1. before_save :set_status_attributes
    if excused_changed_to_true {
        sub.late_policy_status = None;
        sub.custom_grade_status_id = None;
    } else if custom_status_changed && sub.custom_grade_status_id.is_some() {
        sub.excused = Some(false);
        sub.late_policy_status = None;
    } else if lps_changed_initial && sub.late_policy_status.as_deref().is_some_and(|s| !s.is_empty()) {
        sub.excused = Some(false);
        sub.custom_grade_status_id = None;
    }
    if sub.late_policy_status.as_deref() != Some("late") {
        sub.seconds_late_override = None;
    }

    // 2. before_save :apply_late_policy (if :late_policy_relevant_changes?)
    let late_policy_relevant = opts.regraded
        || (sub.grade_matches_current_submission != Some(false)
            && !asg.has_sub_assignments
            && (score_changed_initial
                || submitted_at_changed
                || slo_changed_initial
                || sub.late_policy_status != before.late_policy_status
                || sub.custom_grade_status_id != before.custom_grade_status_id));

    if opts.mode != GradingMode::ApplyScore && late_policy_relevant && sub.points_deducted == before.points_deducted {
        let gp_closed = grading_period_is_closed(pool, sub.grading_period_id, now).await?;
        if !gp_closed {
            let cleared_late = before.late_policy_status.as_deref() == Some("late")
                && matches!(sub.late_policy_status.as_deref(), Some("none") | None);
            let cleared_none = before.late_policy_status.as_deref() == Some("none")
                && sub.late_policy_status.is_none();
            let manually_applied = matches!(
                sub.late_policy_status.as_deref(),
                Some("missing" | "late" | "extended")
            ) || cleared_late
                || cleared_none;
            let submitted_to_lti = sub.submitted_at.is_some() && asg.external_tool();
            let for_new_quiz = sub.cached_quiz_lti || asg.external_tool_tag_has_quiz_lti;

            if manually_applied || asg.expects_submission() || for_new_quiz || submitted_to_lti {
                let is_missing = sub.missing(asg, now, None);
                if is_missing {
                    if sub.points_deducted.is_some() {
                        if !score_changed_initial {
                            sub.score = sub.entered_score();
                        }
                        sub.points_deducted = None;
                    }
                    if let Some(lp) = late_policy {
                        if lp.missing_submission_deduction_enabled {
                            if sub.score.is_none() {
                                sub.grade_matches_current_submission = Some(true);
                                sub.score = Some(late_policy_points_for_missing(
                                    lp.missing_submission_deduction,
                                    asg.points_possible.unwrap_or(0.0),
                                    asg.grading_type_str(),
                                ));
                                sub.workflow_state = "graded".to_string();
                            }
                            if !opts.post_manually && sub.posted_at.is_none() {
                                sub.posted_at = Some(now.into());
                            }
                        }
                    }
                } else {
                    let raw_score = if score_changed_initial || opts.regraded {
                        sub.score
                    } else {
                        sub.entered_score()
                    };
                    let is_late = sub.late(now, None);
                    let deducted = if let (Some(lp), true) = (late_policy, is_late) {
                        let secs = sub.seconds_late(now, None) as f64;
                        ruby_round(
                            late_policy_points_deducted(
                                lp.late_submission_deduction_enabled,
                                lp.late_submission_deduction,
                                &lp.late_submission_interval,
                                lp.late_submission_minimum_percent_enabled,
                                lp.late_submission_minimum_percent,
                                raw_score,
                                asg.points_possible.unwrap_or(0.0),
                                secs,
                                asg.grading_type_str(),
                            ),
                            2,
                        )
                    } else {
                        0.0
                    };
                    let new_score = raw_score.map(|rs| {
                        if deducted > rs {
                            rs.min(0.0)
                        } else {
                            rs - deducted
                        }
                    });
                    sub.points_deducted = if is_late { Some(deducted) } else { None };
                    sub.score = new_score;
                }
            }
        }
    }

    // 3. before_save :validate_single_submission
    if let Some(ref u) = sub.url.clone() {
        if u.len() > 250 {
            sub.body = Some(u.clone());
            sub.url = Some(u.chars().take(251).collect());
        }
    }
    if sub.submission_type.is_none() {
        if sub.url.is_some() {
            sub.submission_type = Some("online_url".to_string());
        } else if sub.body.is_some() {
            sub.submission_type = Some("online_text_entry".to_string());
        } else if sub.attachment_ids.as_deref().is_some_and(|s| !s.is_empty()) {
            sub.submission_type = Some("online_upload".to_string());
        }
    }

    // 4. before_save :infer_values
    sub.course_id = asg.context_id;
    // `submitted_at ||= now` reads through the `submitted_at` reader, which
    // backfills `updated_at` once a submission type is set
    if sub.has_submission() && sub.submitted_at.is_none() {
        sub.submitted_at = Some(sub.updated_at.unwrap_or(now).into());
    }
    // inferred_workflow_state
    if !(sub.workflow_state == "pending_review" && sub.cached_quiz_lti) {
        if sub.workflow_state == "unsubmitted" && sub.submitted_at.is_some() {
            sub.workflow_state = "submitted".to_string();
        }
        if sub.workflow_state == "submitted" && !sub.has_submission() {
            sub.workflow_state = "unsubmitted".to_string();
        }
        if sub.grade.is_some()
            && sub.score.is_some()
            && sub.grade_matches_current_submission == Some(true)
        {
            sub.workflow_state = "graded".to_string();
        }
        // `infer_review_needed?`: the quiz's latest submitted attempt or an
        // LTI AGS result awaits review
        if sub.submission_type.as_deref() == Some("online_quiz") {
            if let Some(qs_id) = sub.quiz_submission_id {
                if quiz_latest_attempt_pending_review(pool, qs_id).await? {
                    sub.workflow_state = "pending_review".to_string();
                }
            }
        }
        if lti_result_needs_review(pool, sub.id).await? {
            sub.workflow_state = "pending_review".to_string();
        }
    }
    if (sub.workflow_state != before.workflow_state && sub.workflow_state == "graded")
        || sub.late_policy_status != before.late_policy_status
    {
        sub.graded_at = Some(now.into());
    }
    if sub.submitted_at.is_some() {
        let mut att = sub.attempt.unwrap_or(0);
        if sub.submitted_at != before.submitted_at {
            att += 1;
        }
        if att < 1 {
            att = 1;
        }
        sub.attempt = Some(att);
    }
    if sub.score != before.score || sub.grade != before.grade {
        sub.grade = sub.score.map(|sc| {
            score_to_grade(
                sc,
                sub.grade.as_deref(),
                asg.points_possible,
                asg.grading_type_str(),
                gs,
            )
        });
    }
    if sub.score.is_none() {
        sub.grade = None;
    }
    sub.published_score = sub.score;
    sub.published_grade = sub.grade.clone();

    // 5. before_save :check_reset_graded_anonymously
    if sub.grade != before.grade && !opts.graded_anonymously_set {
        sub.graded_anonymously = Some(false);
    }

    // 6. before_save :reset_redo_request, :remove_sticker, :set_lti_id
    if sub.attempt != before.attempt {
        if sub.redo_request {
            sub.redo_request = false;
        }
        sub.sticker = None;
    }
    if sub.body.is_none() {
        sub.body_word_count = None;
    }
    if sub.root_account_id.is_none() {
        sub.root_account_id = Some(course.root_account_id);
    }
    if sub.lti_id.is_none() {
        sub.lti_id = Some(generate_uuid_v4());
    }

    // Determine whether anything changed (to avoid no-op version/audit/timestamp writes)
    let score_changed = sub.score != before.score;
    let grade_changed = sub.grade != before.grade;
    let excused_changed = sub.excused != before.excused;
    let wf_changed = sub.workflow_state != before.workflow_state;
    let posted_at_changed = sub.posted_at != before.posted_at;

    // `new_version_needed?`: changes excluding updated_at, posted_at, processed,
    // grade_matches_current_submission, published_score, published_grade, lti_id
    let versionable_changed = score_changed
        || sub.student_entered_score != before.student_entered_score
        || grade_changed
        || excused_changed
        || wf_changed
        || sub.grader_id != before.grader_id
        || sub.graded_at != before.graded_at
        || sub.graded_anonymously != before.graded_anonymously
        || sub.late_policy_status != before.late_policy_status
        || sub.points_deducted != before.points_deducted
        || sub.seconds_late_override != before.seconds_late_override
        || sub.custom_grade_status_id != before.custom_grade_status_id
        || sub.sticker != before.sticker
        || sub.submission_type != before.submission_type
        || sub.url != before.url
        || sub.body != before.body
        || sub.group_id != before.group_id
        || sub.submitted_at != before.submitted_at
        || sub.attempt != before.attempt
        || sub.attachment_id != before.attachment_id
        || sub.attachment_ids != before.attachment_ids
        || sub.media_comment_id != before.media_comment_id
        || sub.media_comment_type != before.media_comment_type
        || sub.media_object_id != before.media_object_id
        || sub.turnitin_data != before.turnitin_data
        || sub.lti_user_id != before.lti_user_id
        || sub.proxy_submitter_id != before.proxy_submitter_id
        || sub.real_submitter_id != before.real_submitter_id
        || sub.resource_link_lookup_uuid != before.resource_link_lookup_uuid;

    let any_changed = versionable_changed
        || posted_at_changed
        || sub.processed != before.processed
        || sub.grade_matches_current_submission != before.grade_matches_current_submission
        || sub.published_score != before.published_score
        || sub.published_grade != before.published_grade
        || sub.lti_id != before.lti_id;

    // `ContentParticipationCount.unread_count_for` reads on the secondary,
    // which can't see this save's transaction: count before writing
    let unread_before = if score_changed || grade_changed || excused_changed {
        Some(crate::submissions_rows::compute_unread_submission_count(pool, course.id, sub.user_id).await?)
    } else {
        None
    };

    if any_changed && sub.posted_at.is_some() && before.posted_at.is_none() {
        // `after_save :handle_posted_at_changed` calls `post_submissions` inside the
        // transaction, where `update_score_statistics` reads on the secondary connection
        // and sees only the committed scores before this update.
        crate::score_statistics::update(pool, course.id, now).await?;
    }

    if any_changed {
        sub.updated_at = Some(now);
        { let mut scope = crate::shards::WriteScope::for_parent(pool, course.id).await?; let __r = sqlx::query(
            "UPDATE submissions SET
                body = $2,
                url = $3,
                grade = $4,
                score = $5,
                submitted_at = $6::text::timestamp,
                submission_type = $7,
                workflow_state = $8,
                updated_at = $9,
                group_id = $10,
                grade_matches_current_submission = $11,
                published_score = $12,
                published_grade = $13,
                graded_at = $14::text::timestamp,
                grader_id = $15,
                attempt = $16,
                excused = $17,
                graded_anonymously = $18,
                late_policy_status = $19,
                points_deducted = $20::float8::numeric(12,2),
                seconds_late_override = $21,
                posted_at = $22::text::timestamp,
                course_id = $23,
                root_account_id = $24,
                redo_request = $25,
                custom_grade_status_id = $26,
                sticker = $27,
                body_word_count = $28,
                lti_id = $29,
                attachment_id = $30,
                attachment_ids = $31,
                processed = $32,
                media_comment_id = $33,
                media_comment_type = $34,
                media_object_id = $35,
                turnitin_data = $36,
                lti_user_id = $37,
                proxy_submitter_id = $38,
                real_submitter_id = $39,
                resource_link_lookup_uuid = $40::uuid,
                quiz_submission_id = $41,
                student_entered_score = CASE WHEN $42 THEN $43 ELSE student_entered_score END
             WHERE id = $1",
        )
        .bind(scope.stored(sub.id)?)
        .bind(&sub.body)
        .bind(&sub.url)
        .bind(&sub.grade)
        .bind(sub.score)
        .bind(sub.submitted_at.map(WideTime::pg_literal))
        .bind(&sub.submission_type)
        .bind(&sub.workflow_state)
        .bind(now)
        .bind(scope.stored_opt(sub.group_id)?)
        .bind(sub.grade_matches_current_submission)
        .bind(sub.published_score)
        .bind(&sub.published_grade)
        .bind(sub.graded_at.map(WideTime::pg_literal))
        .bind(scope.stored_opt(sub.grader_id)?)
        .bind(sub.attempt)
        .bind(sub.excused)
        .bind(sub.graded_anonymously)
        .bind(&sub.late_policy_status)
        .bind(sub.points_deducted)
        .bind(sub.seconds_late_override)
        .bind(sub.posted_at.map(WideTime::pg_literal))
        .bind(scope.stored(sub.course_id)?)
        .bind(scope.stored_opt(sub.root_account_id)?)
        .bind(sub.redo_request)
        .bind(scope.stored_opt(sub.custom_grade_status_id)?)
        .bind(&sub.sticker)
        .bind(sub.body_word_count)
        .bind(&sub.lti_id)
        .bind(scope.stored_opt(sub.attachment_id)?)
        .bind(&sub.attachment_ids)
        .bind(sub.processed)
        .bind(&sub.media_comment_id)
        .bind(&sub.media_comment_type)
        .bind(scope.stored_opt(sub.media_object_id)?)
        .bind(&sub.turnitin_data)
        .bind(&sub.lti_user_id)
        .bind(scope.stored_opt(sub.proxy_submitter_id)?)
        .bind(scope.stored_opt(sub.real_submitter_id)?)
        .bind(&sub.resource_link_lookup_uuid)
        .bind(scope.stored_opt(sub.quiz_submission_id)?)
        .bind(sub.student_entered_score != before.student_entered_score)
        .bind(sub.student_entered_score)
        .execute(&mut *scope.tx)
        .await?; scope.tx.commit().await?; __r };
    }
    if !any_changed {
        sub.updated_at = before.updated_at;
    }

    // after_update `queue_update_stream_items` (before the after_save callbacks)
    // Rails validates a loaded, non-null decimal before reading grade.
    // That access fixes its place even if apply_late_policy later clears it.
    let mut with_deduction;
    let mut leading = opts.loaded_version_leading.unwrap_or(&[]);
    if before.points_deducted.is_some()
        && let Some(prefix) = leading.strip_suffix(&["grade"])
        && !prefix.contains(&"points_deducted")
    {
        with_deduction = prefix.to_vec();
        with_deduction.extend(["points_deducted", "grade"]);
        leading = &with_deduction;
    }
    if !opts.already_sent_to_stream {
        crate::submission_callbacks::send_to_stream(pool, sub, opts.stream_leading.unwrap_or(leading), now).await?;
    }
    // after_save `update_body_word_count_later`, `touch_user`, `touch_graders`,
    // `update_assignment`, `queue_websnap`
    crate::submission_callbacks::touch_user(pool, sub.user_id, now).await?;
    crate::submission_callbacks::enqueue_after_save_jobs_with_graders(
        pool,
        sub,
        course.id,
        course.root_account_id,
        &crate::submission_callbacks::SavedChanges {
            attempt_changed: sub.attempt != before.attempt,
            body_changed: sub.body != before.body,
            suspend_assignment_callbacks: opts.suspend_assignment_callbacks,
            skip_update_assignment: opts.assignment_changed.is_some(),
        },
        !matches!(opts.mode, GradingMode::Bulk | GradingMode::BulkRubric),
        now,
    )
    .await?;

    // 7. the version's YAML; `simply_versioned`'s after_save (declared after
    // the callbacks below) writes it before `grade_change_audit`
    let version_yaml = match opts.loaded_version_leading {
        Some(_) if opts.posted_at_is_graded_at => sub.to_loaded_version_yaml_sharing(leading, "graded_at", "posted_at"),
        Some(_) => sub.to_loaded_version_yaml(leading),
        None => sub.to_version_yaml(),
    };

    // QuizSubmission#grade_submission! reloads the linked submission.
    // Its save updates the current version before the outer explicit
    // version is inserted, and final-score callbacks see a graded row.
    if opts.completes_quiz {
        sub.workflow_state = "graded".to_string();
        sub.graded_at = Some(now.into());
        { let mut scope = crate::shards::WriteScope::for_parent(pool, course.id).await?; let __r = sqlx::query("UPDATE submissions SET workflow_state = 'graded', graded_at = $2 WHERE id = $1")
            .bind(scope.stored(sub.id)?)
            .bind(now)
            .execute(&mut *scope.tx)
            .await?; scope.tx.commit().await?; __r };
        let nested = &[
            "updated_at",
            "workflow_state",
            "body",
            "excused",
            "custom_grade_status_id",
            "late_policy_status",
            "seconds_late_override",
        ];
        crate::submission_callbacks::send_to_stream(pool, sub, nested, now).await?;
        let current = max_submission_version_number(pool, sub.id).await?;
        let yaml = sub.to_loaded_version_yaml(nested);
        if current == 0 {
            insert_submission_version_and_index(pool, sub, yaml, now).await?;
        } else {
            update_current_submission_version(pool, sub, yaml, current).await?;
        }
    }

    // 8. after_save :aggregate_checkpoint_submissions
    if asg.kind == "SubAssignment" && opts.discussion_checkpoints_enabled {
        if let Some(parent_id) = asg.parent_assignment_id {
            let agg_changed = excused_changed
                || grade_changed
                || score_changed
                || wf_changed
                || posted_at_changed
                || sub.graded_at != before.graded_at
                || sub.graded_anonymously != before.graded_anonymously
                || sub.grader_id != before.grader_id
                || sub.grade_matches_current_submission != before.grade_matches_current_submission
                || sub.late_policy_status != before.late_policy_status
                || sub.submission_type != before.submission_type
                || sub.submitted_at != before.submitted_at;
            if agg_changed {
                aggregate_checkpoint_submissions(pool, parent_id, sub.user_id, now).await?;
            }
        }
    }

    // 9. after_save :update_final_score (`skip_grade_calc`: the caller recomputes)
    if matches!(opts.mode, GradingMode::Individual | GradingMode::BulkRubric | GradingMode::ImportedRubric) && opts.assignment_changed.is_none()
        && !opts.skip_grade_calc
        && (score_changed
            || excused_changed
            || (before.workflow_state == "pending_review" && sub.workflow_state == "graded"))
    {
        grade_calculator::recompute_final_score(
            pool,
            &[sub.user_id],
            course.id,
            now,
            RecomputeOptions {
                grading_period_id: sub.grading_period_id,
                ignore_unposted_anonymous: opts.ignore_unposted_anonymous,
                ..RecomputeOptions::default()
            },
        )
        .await?;
    }

    // (update_final_score) `assignment.delay_if_production.multiple_module_actions(
    //  [user_id], :scored, score)`, inline outside production; trigger assignments
    //  wait for the conditional release handler (guarded before any write)
    let is_trigger =
        crate::module_events::active() && crate::module_events::is_trigger_assignment(pool, asg.id).await?;
    if (score_changed
        || excused_changed
        || (before.workflow_state == "pending_review" && sub.workflow_state == "graded"))
        && !is_trigger
    {
        crate::module_events::push(crate::module_events::ModuleEvent::Action {
            assignment_id: asg.id,
            user_id: sub.user_id,
            action: "scored".into(),
            points: sub.score,
            students_only: true,
        });
    }

    // 10. after_save :update_participation
    if score_changed || grade_changed || excused_changed {
        // `participate_as_student`: an active-by-date student in an available
        // course, or the student view student with a current enrollment
        let is_student: bool = sqlx::query_scalar(
            "SELECT EXISTS(
                SELECT 1 FROM enrollments e
                LEFT JOIN enrollment_states es ON es.enrollment_id = e.id
                WHERE e.course_id = $1 AND e.user_id = $2
                  AND ((e.type = 'StudentEnrollment' AND $3 AND es.state = 'active')
                    OR (e.type = 'StudentViewEnrollment'
                        AND e.workflow_state NOT IN ('rejected', 'completed', 'deleted', 'inactive')))
             )",
        )
        .bind(course.id)
        .bind(sub.user_id)
        .bind(course.workflow_state == "available")
        .fetch_one(pool)
        .await?;
        if is_student {
            let content_posted = if opts.post_manually {
                sub.posted_at.is_some()
            } else {
                true
            };
            sdb::participate_submission_counted(
                pool,
                sub.id,
                course.id,
                sub.user_id,
                course.root_account_id,
                "grade",
                "unread",
                content_posted,
                unread_before,
                now,
            )
            .await?;
            // `change_item_read_state`: the stream item follows the new read state
            crate::submission_callbacks::update_stream_read_state(pool, sub).await?;
        }
    }

    // after_save :update_line_item_result (a tool's own grade sets its result)
    if score_changed && !sub.grader_id.is_some_and(|g| g < 0) {
        update_line_item_result(pool, asg.id, sub, now).await?;
    }

    // 11. after_save :delete_ignores
    delete_ignores_after_save(pool, sub).await?;

    // after_save :create_alert (the guards fell back before any write without a collector)
    if crate::module_events::active() {
        // `hide_grade_from_student?`
        let posted = sub.posted_at.is_some();
        let resubmitted = sub.needs_grading() && sub.grade_matches_current_submission == Some(false);
        let hidden = if opts.post_manually { !posted } else { (sub.graded() || resubmitted) && !posted };
        let ctx_type = if asg.parent_assignment_id.is_some() { "SubAssignment" } else { "Assignment" };
        if let Some(alert) = crate::observer_grade_alerts::on_save(
            sub.user_id,
            asg.id,
            ctx_type,
            course.id,
            asg.points_possible,
            sub.grader_id,
            before.score,
            sub.score,
            sub.grade.as_deref(),
            sub.graded_at,
            hidden,
        ) {
            crate::module_events::push(crate::module_events::ModuleEvent::GradeAlert(Box::new(alert)));
        }
    }

    // 12. after_save :create_audit_event!
    if asg.auditable() && opts.audit_grade_changes {
        insert_anonymous_or_moderation_event(
            pool,
            asg,
            sub,
            before.score,
            before.grade.as_deref(),
            before.excused,
            now,
        )
        .await?;
    }

    // 13. after_save :handle_posted_at_changed
    if posted_at_changed {
        let was_posted = before.posted_at.is_some();
        let now_posted = sub.posted_at.is_some();
        if now_posted && !was_posted {
            // handle_posted_at_changed already set posted_at. Its recompute's
            // statistics ran above, before this save's UPDATE (the stale read)
            post_submissions_with(
                pool,
                asg.id,
                course.id,
                Some(&[sub.id]),
                true,
                true,
                true,
                RecomputeOptions { score_statistics: false, ..RecomputeOptions::default() },
                Vec::new(),
                now,
            )
            .await?;
        }
    }

    // 14. after_save :delete_submission_drafts!, if: :saved_change_to_attempt?
    if !opts.suspend_delete_submission_drafts && sub.attempt != before.attempt {
        { let mut scope = crate::shards::WriteScope::for_parent(pool, course.id).await?; let __r = sqlx::query("DELETE FROM submission_drafts WHERE submission_id = $1")
            .bind(scope.stored(sub.id)?)
            .execute(&mut *scope.tx)
            .await?; scope.tx.commit().await?; __r };
    }

    // simply_versioned
    let current = max_submission_version_number(pool, sub.id).await?;
    let version_number = match opts.versioning {
        Versioning::Disabled => current,
        Versioning::Explicit => insert_submission_version_and_index(pool, sub, version_yaml, now).await?,
        Versioning::Save if !versionable_changed => current,
        _ if current == 0 => insert_submission_version_and_index(pool, sub, version_yaml, now).await?,
        _ => {
            update_current_submission_version(pool, sub, version_yaml, current).await?;
            current
        }
    };

    // Auditors::GradeChange.record runs after transaction commit. The
    // nested quiz callback sees the outer save's final version number.
    if opts.completes_quiz {
        insert_grade_change_audit(
            pool,
            course,
            asg,
            sub,
            version_number,
            sub.grade.as_deref(),
            sub.score,
            sub.excused_bool(),
            asg.points_possible,
            opts.request_id,
            now,
        )
        .await?;
    }

    // 15. after_save :grade_change_audit
    let audit_grade_changed =
        grade_changed || score_changed || excused_changed || (wf_changed && sub.workflow_state == "graded");
    if audit_grade_changed && !opts.skip_grade_change_audit {
        let (prev_grade, prev_score, prev_excused) = if version_number > 0 {
            previous_version_grade_snapshot(pool, sub.id, version_number).await?
        } else {
            (None, None, false)
        };
        insert_grade_change_audit(
            pool,
            course,
            asg,
            sub,
            version_number,
            prev_grade.as_deref(),
            prev_score,
            prev_excused,
            // `previous_assignment`: with `assignment_changed_not_sub`, the
            // assignment's previous version
            opts.assignment_changed.map_or(asg.points_possible, |c| c.points_possible_before),
            opts.request_id,
            now,
        )
        .await?;
        // `maybe_queue_conditional_release_grade_change_handler` (after commit)
        let graded = sub.excused == Some(true) || (sub.score.is_some() && sub.workflow_state == "graded");
        if is_trigger && graded && sub.posted_at.is_some() {
            crate::module_events::push(crate::module_events::ModuleEvent::ConditionalRelease {
                assignment_id: asg.id,
                submission_id: sub.id,
                user_id: sub.user_id,
                score: sub.score,
            });
        }
    }

    Ok(())
}

// ---------------------------------------------------------------------------
// Public API: `grade_student`, `update_submission_status`, `post_submissions`
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, Default)]
pub struct GradeStudentOpts<'a> {
    pub grader_id: i64,
    pub grade: Option<&'a str>,
    pub score: Option<f64>,
    pub excuse: Option<bool>,
    pub prefer_points_over_scheme: bool,
    pub sub_assignment_tag: Option<&'a str>,
    pub submission_type: Option<&'a str>,
    pub url: Option<&'a str>,
    pub body: Option<&'a str>,
    pub post_manually: bool,
    pub discussion_checkpoints_enabled: bool,
    pub grader_is_account_admin: bool,
    pub request_id: &'a str,
}

/// `save_grade_to_submission` with `opts[:provisional]` by a grader who
/// doesn't `permits_moderation?`: nothing is assigned to the submission, but
/// `submission.save!` still runs its save callbacks (`set_lti_id`, ...).
pub async fn save_provisional_grade_submission(
    pool: &PgPool,
    course_id: i64,
    assignment_id: i64,
    user_id: i64,
    post_manually: bool,
    request_id: &str,
    now: NaiveDateTime,
) -> Result<(), GradeError> {
    save_provisional_grade_submission_as(pool, course_id, assignment_id, user_id, None, post_manually, request_id, now)
        .await
}

/// [`save_provisional_grade_submission`]; a `moderator` (`permits_moderation?`)
/// is also assigned as `grader`, with `excused = opts[:excused] && score.blank?`
/// (no excuse param: false).
#[allow(clippy::too_many_arguments)]
pub async fn save_provisional_grade_submission_as(
    pool: &PgPool,
    course_id: i64,
    assignment_id: i64,
    user_id: i64,
    moderator: Option<i64>,
    post_manually: bool,
    request_id: &str,
    now: NaiveDateTime,
) -> Result<(), GradeError> {
    let course = load_grading_course(pool, course_id).await?.ok_or(GradeError::NotFound)?;
    let asg = load_grading_assignment(pool, assignment_id).await?.ok_or(GradeError::NotFound)?;
    let before = load_submission_any_state(pool, assignment_id, user_id)
        .await?
        .ok_or(GradeError::NotFound)?;
    let gs = resolve_grading_standard_or_default(pool, &asg, &course, now).await?;
    let late_policy = load_late_policy(pool, course.id).await?;
    let previously_graded = before.grade.is_some()
        || before.excused_bool()
        || has_previous_graded_version(pool, before.id).await?;
    let mut sub = before.clone();
    if let Some(g) = moderator {
        sub.grader_id = Some(g);
        // `Submission#excused=` stores `false` for any falsy value
        sub.excused = Some(false);
    }
    let excused_changed = sub.excused != before.excused;
    if sub.grade_matches_current_submission == Some(true)
        && ((sub.score.is_some() && sub.grade.is_some()) || sub.excused_bool())
    {
        sub.workflow_state = "graded".to_string();
    }
    save_submission_with_callbacks(
        pool,
        &course,
        &asg,
        &gs,
        late_policy.as_ref(),
        &before,
        &mut sub,
        &SaveOpts {
            skip_grade_calc: false,
            skip_grade_change_audit: false,
            stream_leading: None,
            regraded: false,
            // `audit_grade_changes = did_grade || submission.excused_changed?`
            audit_grade_changes: excused_changed,
            versioning: if previously_graded { Versioning::Explicit } else { Versioning::Save },
            graded_anonymously_set: false,
            post_manually,
            discussion_checkpoints_enabled: false,
            ignore_unposted_anonymous: false,
            suspend_delete_submission_drafts: false,
            request_id,
            loaded_version_leading: None,
            already_sent_to_stream: false,
            completes_quiz: false,
            posted_at_is_graded_at: false,
            suspend_assignment_callbacks: false,

            mode: GradingMode::Individual,
            assignment_changed: None,
        },
        now,
    )
    .await
}

/// `submission.update(score:)` (`Mutations::UpdateSubmissionGrade`): a plain
/// `save` with only `score` assigned and no grader.
pub async fn update_submission_score(
    pool: &PgPool,
    submission_id: i64,
    score: f64,
    post_manually: bool,
    discussion_checkpoints_enabled: bool,
    request_id: &str,
    now: NaiveDateTime,
) -> Result<(), GradeError> {
    save_loaded_submission(pool, submission_id, LoadedChange::Score(score), false, post_manually, discussion_checkpoints_enabled, request_id, now).await
}

/// `submission.save!` with nothing assigned (`AbstractAssignment#update_submissions`
/// after a `points_possible` change): its callbacks run, but for
/// `update_assignment` and `touch_graders`, which it suspends.
pub async fn resave_submission(
    pool: &PgPool,
    submission_id: i64,
    post_manually: bool,
    discussion_checkpoints_enabled: bool,
    request_id: &str,
    now: NaiveDateTime,
) -> Result<(), GradeError> {
    save_loaded_submission(pool, submission_id, LoadedChange::Resave, false, post_manually, discussion_checkpoints_enabled, request_id, now).await
}

/// `Submission#attach_screenshot`: the web snapshot attached and the submission saved.
pub async fn attach_screenshot(
    pool: &PgPool,
    submission_id: i64,
    attachment_id: i64,
    post_manually: bool,
    discussion_checkpoints_enabled: bool,
    request_id: &str,
    now: NaiveDateTime,
) -> Result<(), GradeError> {
    save_loaded_submission(pool, submission_id, LoadedChange::Screenshot(attachment_id), false, post_manually, discussion_checkpoints_enabled, request_id, now).await
}

/// A fresh worker loads the rows independently of the assignment save.
/// No score or assignment is preassigned on this instance.
pub async fn resave_submission_in_job(
    pool: &PgPool,
    submission_id: i64,
    post_manually: bool,
    discussion_checkpoints_enabled: bool,
    request_id: &str,
    now: NaiveDateTime,
) -> Result<(), GradeError> {
    save_loaded_submission(pool, submission_id, LoadedChange::JobResave, false, post_manually, discussion_checkpoints_enabled, request_id, now).await
}

/// `resave_submission` for a submission `regrade_for_assignment_change` just
/// saved: its version YAML leads with `assignment_id`.
pub async fn resave_regraded_submission(
    pool: &PgPool,
    submission_id: i64,
    post_manually: bool,
    discussion_checkpoints_enabled: bool,
    request_id: &str,
    now: NaiveDateTime,
) -> Result<(), GradeError> {
    save_loaded_submission(pool, submission_id, LoadedChange::Resave, true, post_manually, discussion_checkpoints_enabled, request_id, now).await
}

/// Grade Summary assigns the what-if score and calls Submission#save!,
/// including user touch and current version refresh. The REST endpoint
/// uses update_column and intentionally skips these callbacks.
pub async fn save_student_entered_score(
    pool: &PgPool,
    submission_id: i64,
    score: f64,
    post_manually: bool,
    discussion_checkpoints_enabled: bool,
    now: NaiveDateTime,
) -> Result<(), GradeError> {
    save_loaded_submission(
        pool, submission_id, LoadedChange::StudentScore(score), false,
        post_manually, discussion_checkpoints_enabled, "MISSING", now,
    ).await
}

/// UpdateSubmissionSticker assigns the sticker alone and calls save,
/// including user touch and the ordinary version refresh on changes.
pub async fn save_sticker(
    pool: &PgPool,
    submission_id: i64,
    sticker: Option<String>,
    post_manually: bool,
    discussion_checkpoints_enabled: bool,
    request_id: &str,
    now: NaiveDateTime,
) -> Result<(), GradeError> {
    save_loaded_submission(
        pool, submission_id, LoadedChange::Sticker(sticker), false,
        post_manually, discussion_checkpoints_enabled, request_id, now,
    ).await
}

/// Attribute assignments in UpdateSubmissionGradeStatus. Excusing is a
/// grade_student operation and follows that path instead of a direct save.
pub enum SubmissionStatus {
    Custom(Option<i64>),
    Late(String),
    Clear { explicit_none: bool },
}

pub async fn save_grade_status(
    pool: &PgPool,
    submission_id: i64,
    status: SubmissionStatus,
    grader_id: i64,
    post_manually: bool,
    discussion_checkpoints_enabled: bool,
    request_id: &str,
    now: NaiveDateTime,
) -> Result<(), GradeError> {
    save_loaded_submission(
        pool, submission_id, LoadedChange::Status(status, grader_id), false,
        post_manually, discussion_checkpoints_enabled, request_id, now,
    ).await
}

enum LoadedChange {
    Screenshot(i64),
    Status(SubmissionStatus, i64),
    Sticker(Option<String>),
    Resave,
    JobResave,
    Score(f64),
    StudentScore(f64),
}

#[allow(clippy::too_many_arguments)]
async fn save_loaded_submission(
    pool: &PgPool,
    submission_id: i64,
    change: LoadedChange,
    regraded: bool,
    post_manually: bool,
    discussion_checkpoints_enabled: bool,
    request_id: &str,
    now: NaiveDateTime,
) -> Result<(), GradeError> {
    let before = load_submission_by_id(pool, submission_id).await?.ok_or(GradeError::NotFound)?;
    let asg = load_grading_assignment(pool, before.assignment_id).await?.ok_or(GradeError::NotFound)?;
    let course = load_grading_course(pool, asg.context_id).await?.ok_or(GradeError::NotFound)?;
    let gs = resolve_grading_standard_or_default(pool, &asg, &course, now).await?;
    let late_policy = load_late_policy(pool, course.id).await?;
    let mut sub = before.clone();
    // `update_submissions` saves with nothing assigned
    let resave = matches!(change, LoadedChange::Resave | LoadedChange::JobResave);
    let score_update = matches!(change, LoadedChange::Score(_));
    let leading = match change {
        LoadedChange::Score(score) => {
            sub.score = Some(score);
            &["score", "workflow_state", "grade"][..]
        }
        LoadedChange::Status(status, grader_id) => {
            sub.grader_id = Some(grader_id);
            match status {
                SubmissionStatus::Custom(id) => {
                    sub.custom_grade_status_id = id;
                    &["custom_grade_status_id", "grader_id", "workflow_state", "grade"][..]
                }
                SubmissionStatus::Late(status) => {
                    sub.late_policy_status = Some(status);
                    &["late_policy_status", "grader_id", "workflow_state", "grade"][..]
                }
                SubmissionStatus::Clear { explicit_none } => {
                    sub.custom_grade_status_id = None;
                    sub.late_policy_status = explicit_none.then(|| "none".to_string());
                    sub.excused = Some(false);
                    &["custom_grade_status_id", "late_policy_status", "excused", "grader_id", "workflow_state", "grade"][..]
                }
            }
        }
        LoadedChange::Screenshot(attachment_id) => {
            sub.attachment_id = Some(attachment_id);
            sub.processed = Some(true);
            // before_save `validate_single_submission` reads `self["url"]`
            &["attachment_id", "processed", "workflow_state", "url", "grade"][..]
        }
        LoadedChange::Sticker(sticker) => {
            sub.sticker = sticker;
            &["sticker", "workflow_state", "grade"][..]
        }
        LoadedChange::StudentScore(score) => {
            sub.student_entered_score = Some(score);
            &["student_entered_score", "workflow_state", "grade"][..]
        }
        LoadedChange::Resave if regraded || asg.submission_types.as_deref() == Some("online_quiz") => {
            &["assignment_id", "workflow_state", "grade"][..]
        }
        LoadedChange::Resave => &["score", "workflow_state", "grade"][..],
        LoadedChange::JobResave => &["workflow_state", "grade"][..],
    };
    save_submission_with_callbacks(
        pool,
        &course,
        &asg,
        &gs,
        late_policy.as_ref(),
        &before,
        &mut sub,
        &SaveOpts {
            post_manually,
            discussion_checkpoints_enabled,
            request_id,
            loaded_version_leading: Some(leading),
            suspend_assignment_callbacks: resave,
            ..SaveOpts::default()
        },
        now,
    )
    .await?;
    if score_update {
        broadcast_score_update(pool, &course, &asg, &gs, &before, &sub, post_manually, discussion_checkpoints_enabled, request_id, now)
            .await?;
    }
    Ok(())
}

/// `submission.update(score:)`'s Submission Graded / Grade Changed broadcasts
/// (`BroadcastPolicies::SubmissionPolicy`), planned and queued as
/// `grade_student` does. The grader is whoever graded it before.
#[allow(clippy::too_many_arguments)]
async fn broadcast_score_update(
    pool: &PgPool,
    course: &GradingCourseRow,
    asg: &GradingAssignmentRow,
    gs: &GradingStandardData,
    before: &SubmissionFullRow,
    sub: &SubmissionFullRow,
    post_manually: bool,
    discussion_checkpoints_enabled: bool,
    request_id: &str,
    now: NaiveDateTime,
) -> Result<(), GradeError> {
    let opts = GradeStudentOpts {
        grader_id: sub.grader_id.unwrap_or_default(),
        grade: None,
        score: sub.score,
        excuse: None,
        prefer_points_over_scheme: false,
        sub_assignment_tag: None,
        submission_type: None,
        url: None,
        body: None,
        post_manually,
        discussion_checkpoints_enabled,
        grader_is_account_admin: false,
        request_id,
    };
    let existing = [(before.user_id, Some(before.clone()))];
    let planned = plan_grade_notifications(
        pool, course, asg, &opts, sub.grader_id, before.user_id, sub.score, sub.grade.as_deref(), false, &existing, now,
    )
    .await?;
    let Some(items) = planned.get(&before.user_id) else { return Ok(()) };
    let letter_grade = sub
        .score
        .map(|sc| score_to_grade(sc, sub.grade.as_deref(), asg.points_possible, "letter_grade", gs));
    for item in items {
        crate::module_events::push(crate::module_events::ModuleEvent::GradeNotification(Box::new(
            crate::module_events::GradeNotificationEvent {
                kind: item.kind,
                notification: item.notification.clone(),
                plan: item.plan.clone(),
                submission_id: sub.id,
                assignment_id: asg.id,
                assignment_title: item.assignment_title.clone(),
                course_id: course.id,
                course_account_id: course.account_id,
                course_name: item.course_name.clone(),
                course_code: item.course_code.clone(),
                root_account_id: course.root_account_id,
                student_id: before.user_id,
                student_name: item.student_name.clone(),
                score: sub.score,
                letter_grade: letter_grade.clone(),
                points_possible: asg.points_possible,
                excused: sub.excused_bool(),
                pending_review: sub.workflow_state == "pending_review",
                graded_at: Some(sub.graded_at.unwrap_or_else(|| now.into())),
            },
        )));
    }
    Ok(())
}

/// One submission of `AbstractAssignment#update_student_submissions`, after the
/// assignment's points, grading type or standard changed: the grade recomputed
/// from the score, `graded_at` now, the updating user as grader, saved with an
/// explicit version and without its own grade calculation.
pub async fn regrade_for_assignment_change(
    pool: &PgPool,
    submission_id: i64,
    updating_user: Option<i64>,
    points_possible_before: Option<f64>,
    post_manually: bool,
    discussion_checkpoints_enabled: bool,
    request_id: &str,
    now: NaiveDateTime,
) -> Result<(), GradeError> {
    regrade_loaded_submission(pool, submission_id, updating_user, points_possible_before,
        post_manually, discussion_checkpoints_enabled, request_id, now, false).await
}

/// A separately enqueued update assigns the association after grade and graded_at.
pub async fn regrade_for_assignment_job(
    pool: &PgPool,
    submission_id: i64,
    updating_user: Option<i64>,
    points_possible_before: Option<f64>,
    post_manually: bool,
    discussion_checkpoints_enabled: bool,
    request_id: &str,
    now: NaiveDateTime,
) -> Result<(), GradeError> {
    regrade_loaded_submission(pool, submission_id, updating_user, points_possible_before,
        post_manually, discussion_checkpoints_enabled, request_id, now, true).await
}

#[allow(clippy::too_many_arguments)]
async fn regrade_loaded_submission(
    pool: &PgPool,
    submission_id: i64,
    updating_user: Option<i64>,
    points_possible_before: Option<f64>,
    post_manually: bool,
    discussion_checkpoints_enabled: bool,
    request_id: &str,
    now: NaiveDateTime,
    in_job: bool,
) -> Result<(), GradeError> {
    let before = load_submission_by_id(pool, submission_id).await?.ok_or(GradeError::NotFound)?;
    let asg = load_grading_assignment(pool, before.assignment_id).await?.ok_or(GradeError::NotFound)?;
    let course = load_grading_course(pool, asg.context_id).await?.ok_or(GradeError::NotFound)?;
    let gs = resolve_grading_standard_or_default(pool, &asg, &course, now).await?;
    let late_policy = load_late_policy(pool, course.id).await?;
    let mut sub = before.clone();
    let grading_type = asg.grading_type.as_deref().unwrap_or("points");
    let mut leading: Vec<&str> = if in_job { vec![] } else { vec!["assignment_id"] };
    if grading_type == "pass_fail" && matches!(sub.grade.as_deref(), Some("complete" | "pass")) {
        sub.score = asg.points_possible;
        leading.push("score");
    }
    sub.grade = Some(score_to_grade(sub.score.unwrap_or(0.0), sub.grade.as_deref(), asg.points_possible, grading_type, &gs));
    sub.graded_at = Some(now.into());
    leading.extend(["grade", "graded_at"]);
    if in_job {
        leading.push("assignment_id");
    }
    if let Some(u) = updating_user {
        sub.grader_id = Some(u);
        leading.push("grader_id");
    }
    leading.push("workflow_state");
    save_submission_with_callbacks(
        pool,
        &course,
        &asg,
        &gs,
        late_policy.as_ref(),
        &before,
        &mut sub,
        &SaveOpts {
            versioning: Versioning::Explicit,
            post_manually,
            discussion_checkpoints_enabled,
            request_id,
            loaded_version_leading: Some(&leading[..]),
            assignment_changed: Some(AssignmentChanged { points_possible_before }),
            ..SaveOpts::default()
        },
        now,
    )
    .await
}

/// Port of `AbstractAssignment#grade_student(original_student, opts)`.
/// Returns the graded `submission_id`s (or parent submission IDs for checkpoints).
pub async fn grade_student(
    pool: &PgPool,
    assignment_id: i64,
    original_student_id: i64,
    opts: &GradeStudentOpts<'_>,
    now: NaiveDateTime,
) -> Result<Vec<i64>, GradeError> {
    grade_student_as(pool, assignment_id, original_student_id, opts, Some(opts.grader_id), now).await
}

/// `grade_student` with `grader` stored as the submissions' `grader_id`:
/// `None` is `skip_grader_check` with no `:grader` (a default grade for a
/// missing submission).
pub async fn grade_student_as(
    pool: &PgPool,
    assignment_id: i64,
    original_student_id: i64,
    opts: &GradeStudentOpts<'_>,
    grader: Option<i64>,
    now: NaiveDateTime,
) -> Result<Vec<i64>, GradeError> {
    grade_student_full(pool, assignment_id, original_student_id, opts, grader, false, GradingMode::Individual, None, now).await
}

/// [`grade_student`] with explicit `ignore_unposted_anonymous` flag for `GradeCalculator`.
pub async fn grade_student_with_flags(
    pool: &PgPool,
    assignment_id: i64,
    original_student_id: i64,
    opts: &GradeStudentOpts<'_>,
    ignore_unposted_anonymous: bool,
    now: NaiveDateTime,
) -> Result<Vec<i64>, GradeError> {
    grade_student_full(
        pool,
        assignment_id,
        original_student_id,
        opts,
        Some(opts.grader_id),
        ignore_unposted_anonymous,
        GradingMode::Individual,
        None,
        now,
    )
    .await
}

/// ApplyScoreToUngradedSubmissions handles late policy and final scores after the save.
pub async fn apply_score_to_ungraded(
    pool: &PgPool,
    assignment_id: i64,
    student_id: i64,
    opts: &GradeStudentOpts<'_>,
    now: NaiveDateTime,
) -> Result<Vec<i64>, GradeError> {
    grade_student_full(pool, assignment_id, student_id, opts, Some(opts.grader_id), false, GradingMode::ApplyScore, None, now).await
}

/// Submission.process_bulk_update skips unchanged scores and defers calculation.
/// Its rubric assessments still calculate an individual final score on save.
pub async fn bulk_grade_student(
    pool: &PgPool,
    assignment_id: i64,
    student_id: i64,
    opts: &GradeStudentOpts<'_>,
    via_rubric: bool,
    now: NaiveDateTime,
) -> Result<Vec<i64>, GradeError> {
    let mode = if via_rubric { GradingMode::BulkRubric } else { GradingMode::Bulk };
    grade_student_full(pool, assignment_id, student_id, opts, Some(opts.grader_id), false, mode, None, now).await
}

/// CSV assessments run normal per-grade callbacks with graded_anonymously supplied.
pub async fn import_rubric_grade(
    pool: &PgPool,
    assignment_id: i64,
    student_id: i64,
    opts: &GradeStudentOpts<'_>,
    now: NaiveDateTime,
) -> Result<Vec<i64>, GradeError> {
    grade_student_full(pool, assignment_id, student_id, opts, Some(opts.grader_id), false,
        GradingMode::ImportedRubric, None, now).await
}

/// The queued part of a group grade only affects students who still belong
/// to this group. The original student may already have been graded inline.
pub async fn grade_group_batch(
    pool: &PgPool,
    assignment: i64,
    original_student: i64,
    group: i64,
    requested: &[i64],
    opts: &GradeStudentOpts<'_>,
    now: NaiveDateTime,
) -> Result<Vec<i64>, GradeError> {
    let mut members = sdb::group_member_user_ids(pool, group).await?;
    members.retain(|id| requested.contains(id));
    if members.is_empty() {
        return Ok(Vec::new());
    }
    grade_student_full(pool, assignment, original_student, opts, Some(opts.grader_id), false,
        GradingMode::Individual, Some((group, members)), now).await
}

#[allow(clippy::too_many_arguments)]
async fn grade_student_full(
    pool: &PgPool,
    assignment_id: i64,
    original_student_id: i64,
    opts: &GradeStudentOpts<'_>,
    grader: Option<i64>,
    ignore_unposted_anonymous: bool,
    mode: GradingMode,
    group_batch: Option<(i64, Vec<i64>)>,
    now: NaiveDateTime,
) -> Result<Vec<i64>, GradeError> {
    let asg = load_grading_assignment(pool, assignment_id)
        .await?
        .ok_or(GradeError::NotFound)?;
    let course = load_grading_course(pool, asg.context_id)
        .await?
        .ok_or(GradeError::NotFound)?;

    if group_batch.is_none() && !is_admin_visible_student(pool, course.id, original_student_id).await? {
        return Err(GradeError::BadRequest(
            "Student must be enrolled in the course as a student to be graded".to_string(),
        ));
    }

    let excused_flag = opts.excuse.unwrap_or(false);
    if excused_flag && (opts.grade.is_some() || opts.score.is_some()) {
        return Err(GradeError::BadRequest(
            "Cannot simultaneously grade and excuse an assignment".to_string(),
        ));
    }

    // Checkpointed discussion parent delegates to checkpoint SubAssignment
    if group_batch.is_none() && asg.has_sub_assignments && opts.discussion_checkpoints_enabled {
        let Some(tag) = opts.sub_assignment_tag.filter(|t| !t.trim().is_empty()) else {
            return Err(GradeError::BadRequest(
                "Must provide a valid sub assignment tag when grading checkpointed discussions"
                    .to_string(),
            ));
        };
        let Some(cp_asg_id) = find_checkpoint_assignment(pool, asg.id, tag).await? else {
            return Err(GradeError::BadRequest(
                "Must provide a valid sub assignment tag when grading checkpointed discussions"
                    .to_string(),
            ));
        };
        let cp_sub_ids = Box::pin(grade_student(pool, cp_asg_id, original_student_id, opts, now)).await?;
        let cp_user_ids: Vec<i64> = if cp_sub_ids.is_empty() {
            vec![]
        } else {
            sqlx::query_scalar("SELECT user_id FROM submissions WHERE id = ANY($1) ORDER BY id ASC")
                .bind(&cp_sub_ids)
                .fetch_all(pool)
                .await?
        };
        if cp_user_ids.is_empty() {
            return Ok(vec![]);
        }
        let parent_ids: Vec<i64> = sqlx::query_scalar(
            "SELECT id FROM submissions
             WHERE assignment_id = $1 AND user_id = ANY($2)
             ORDER BY id ASC",
        )
        .bind(asg.id)
        .bind(&cp_user_ids)
        .fetch_all(pool)
        .await?;
        return Ok(parent_ids);
    }

    let grade_group_students = !(asg.grade_group_students_individually || excused_flag);
    let (group_id, students) = if let Some((group, members)) = group_batch {
        (Some(group), members)
    } else if grade_group_students {
        group_students(pool, course.id, asg.group_category_id, original_student_id).await?
    } else {
        let gid = if let Some(cat_id) = asg.group_category_id {
            sdb::find_user_group_in_category(pool, cat_id, original_student_id).await?
        } else {
            None
        };
        (gid, vec![original_student_id])
    };

    // Pre-write guards before mutating any row
    require_module_actions()?;

    let gs = resolve_grading_standard_or_default(pool, &asg, &course, now).await?;
    let late_policy = load_late_policy(pool, course.id).await?;

    // Check grading period locks on existing submissions before writing
    let mut existing_subs = Vec::with_capacity(students.len());
    for &uid in &students {
        let sub = load_submission_any_state(pool, asg.id, uid).await?;
        if let Some(ref s) = sub {
            if s.workflow_state == "deleted" {
                return Err(GradeError::Forbidden(
                    "Cannot grade this submission at this time: This assignment is not applicable to this student"
                        .to_string(),
                ));
            }
            if !opts.grader_is_account_admin
                && grading_period_is_closed(pool, s.grading_period_id, now).await?
            {
                return Err(GradeError::Forbidden(
                    "Cannot grade this submission at this time: This assignment is in a closed grading period for this student"
                        .to_string(),
                ));
            }
        }
        existing_subs.push((uid, sub));
    }

    let (computed_grade, computed_score) = compute_grade_and_score(
        opts.grade,
        opts.score,
        asg.points_possible,
        asg.grading_type_str(),
        &gs,
        opts.prefer_points_over_scheme,
    );

    let mut completed = std::collections::HashSet::new();
    for (_, existing) in &existing_subs {
        if let Some(sub) = existing
            && check_quiz_score(pool, sub, computed_score).await?
        {
            completed.insert(sub.id);
        }
    }

    let planned_notifs = plan_grade_notifications(
        pool,
        &course,
        &asg,
        opts,
        grader,
        original_student_id,
        computed_score,
        computed_grade.as_deref(),
        excused_flag,
        &existing_subs,
        now,
    )
    .await?;

    let mut result_sub_ids = Vec::with_capacity(students.len());
    for (uid, maybe_sub) in existing_subs {
        let base = if maybe_sub.is_some() && !grade_group_students { EXCUSE_FOUND_LEADING } else { GRADE_LEADING };
        // `submission.attributes = opts.slice(:submission_type, :url, :body)`
        // runs between the grade and the grader
        let mut leading: Vec<&str> = Vec::with_capacity(base.len() + 3);
        for name in base {
            leading.push(name);
            if *name == "excused" && matches!(mode, GradingMode::BulkRubric | GradingMode::ImportedRubric) {
                leading.push("graded_anonymously");
            }
            if *name == "grade" {
                for (k, v) in [("submission_type", opts.submission_type), ("url", opts.url), ("body", opts.body)] {
                    if v.is_some() {
                        leading.push(k);
                    }
                }
            }
        }
        let before = match maybe_sub {
            Some(s) => s,
            None => {
                find_or_create_submission_full(
                    pool,
                    course.id,
                    asg.id,
                    uid,
                    asg.root_account_id,
                    now,
                )
                .await?
            }
        };

        // `submission&.lti_result&.mark_reviewed!`
        { let mut scope = crate::shards::WriteScope::for_parent(pool, assignment_id).await?; let __r = sqlx::query("UPDATE lti_results SET grading_progress = 'FullyGraded' WHERE submission_id = $1")
            .bind(before.id)
            .execute(&mut *scope.tx)
            .await?; scope.tx.commit().await?; __r };

        // `return if submission.user != original_student && submission.excused?`
        if uid != original_student_id && before.excused_bool() {
            continue;
        }

        let previously_graded = before.grade.is_some()
            || before.excused_bool()
            || has_previous_graded_version(pool, before.id).await?;

        let mut sub = before.clone();
        if let Some(st) = opts.submission_type {
            sub.submission_type = Some(st.to_string());
        }
        if let Some(u) = opts.url {
            sub.url = Some(u.to_string());
        }
        if let Some(b) = opts.body {
            sub.body = Some(b.to_string());
        }

        sub.grader_id = grader;
        sub.excused = Some(excused_flag && computed_score.is_none());
        sub.grade = computed_grade.clone();
        sub.score = computed_score;

        if mode == GradingMode::Bulk && before.score == sub.score && before.excused_bool() == sub.excused_bool() {
            continue;
        }
        let did_grade = sub.score.is_some() || sub.excused_bool();
        if did_grade {
            sub.grade_matches_current_submission = Some(true);
            sub.graded_at = Some(now.into());
            if sub.posted_at.is_none() && !opts.post_manually {
                sub.posted_at = Some(now.into());
            }
        }
        let excused_changed = sub.excused != before.excused;
        let audit_grade_changes = did_grade || excused_changed;

        if sub.score.is_none() && sub.attempt.unwrap_or(0) == 0 {
            sub.workflow_state = "unsubmitted".to_string();
        }
        if (sub.score != before.score || sub.grade_matches_current_submission == Some(true))
            && ((sub.score.is_some() && sub.grade.is_some()) || sub.excused_bool())
        {
            sub.workflow_state = "graded".to_string();
        }
        sub.group_id = group_id;

        save_submission_with_callbacks(
            pool,
            &course,
            &asg,
            &gs,
            late_policy.as_ref(),
            &before,
            &mut sub,
            &SaveOpts {
                skip_grade_calc: false,
                skip_grade_change_audit: false,
                stream_leading: None,
                regraded: did_grade,
                audit_grade_changes,
                versioning: if previously_graded { Versioning::Explicit } else { Versioning::Save },
                // RubricAssessment#update_artifact supplies graded_anonymously,
                // including when its value is nil.
                graded_anonymously_set: matches!(mode, GradingMode::BulkRubric | GradingMode::ImportedRubric),
                post_manually: opts.post_manually,
                discussion_checkpoints_enabled: opts.discussion_checkpoints_enabled,
                ignore_unposted_anonymous,
                suspend_delete_submission_drafts: false,
                request_id: opts.request_id,
                loaded_version_leading: Some(&leading),
                already_sent_to_stream: false,
                completes_quiz: completed.contains(&before.id),
                posted_at_is_graded_at: false,
                suspend_assignment_callbacks: false,

                mode,
                assignment_changed: None,
            },
            now,
        )
        .await?;
        // after_save :update_quiz_submission
        sync_quiz_submission_score(&sub);

        if let Some(items) = planned_notifs.get(&uid) {
            let letter_grade = sub
                .score
                .map(|sc| score_to_grade(sc, sub.grade.as_deref(), asg.points_possible, "letter_grade", &gs));
            for item in items {
                crate::module_events::push(crate::module_events::ModuleEvent::GradeNotification(Box::new(
                    crate::module_events::GradeNotificationEvent {
                        kind: item.kind,
                        notification: item.notification.clone(),
                        plan: item.plan.clone(),
                        submission_id: sub.id,
                        assignment_id: asg.id,
                        assignment_title: item.assignment_title.clone(),
                        course_id: course.id,
                        course_account_id: course.account_id,
                        course_name: item.course_name.clone(),
                        course_code: item.course_code.clone(),
                        root_account_id: course.root_account_id,
                        student_id: uid,
                        student_name: item.student_name.clone(),
                        score: sub.score,
                        letter_grade: letter_grade.clone(),
                        points_possible: asg.points_possible,
                        excused: sub.excused_bool(),
                        pending_review: sub.workflow_state == "pending_review",
                        graded_at: Some(sub.graded_at.unwrap_or_else(|| now.into())),
                    },
                )));
            }
        }

        result_sub_ids.push(sub.id);
    }

    Ok(result_sub_ids)
}

struct PlannedGradeNotif {
    kind: crate::module_events::GradeNotificationKind,
    notification: crate::notify_store::Notification,
    plan: crate::notify_store::Plan,
    assignment_title: String,
    course_name: String,
    course_code: String,
    student_name: String,
}

fn category_suppressed(settings_yaml: Option<&str>, category: &str) -> bool {
    use canvas_core::yaml::RubyValue as R;
    let Some(raw) = settings_yaml.filter(|s| !s.trim().is_empty()) else {
        return false;
    };
    let Ok(doc) = yaml::decode(raw).map(R::from) else {
        return false;
    };
    let entries = match doc {
        R::Hash(e) | R::HashWithIndifferentAccess(e) => e,
        _ => return false,
    };
    let Some((_, val)) = entries
        .into_iter()
        .find(|(k, _)| matches!(k, R::Symbol(s) | R::Str(s) if s == "suppress_notifications"))
    else {
        return false;
    };
    match val {
        R::Bool(b) => b,
        R::Array(items) => {
            let slug: String = category
                .replace(' ', "_")
                .chars()
                .filter(|c| c.is_ascii_alphanumeric() || *c == '_')
                .map(|c| c.to_ascii_lowercase())
                .collect();
            items.into_iter().any(|x| matches!(x, R::Str(s) | R::Symbol(s) if s == slug))
        }
        _ => false,
    }
}

/// Pre-plans `Submission Graded` and `Submission Grade Changed` broadcasts for
/// `grade_student_full` before any write, including course-specific policies.
#[allow(clippy::too_many_arguments)]
async fn plan_grade_notifications(
    pool: &PgPool,
    course: &GradingCourseRow,
    asg: &GradingAssignmentRow,
    opts: &GradeStudentOpts<'_>,
    grader: Option<i64>,
    original_student_id: i64,
    computed_score: Option<f64>,
    computed_grade: Option<&str>,
    excused_flag: bool,
    existing: &[(i64, Option<SubmissionFullRow>)],
    now: NaiveDateTime,
) -> Result<std::collections::HashMap<i64, Vec<PlannedGradeNotif>>, GradeError> {
    use crate::module_events::GradeNotificationKind;
    use crate::notify_store as ns;

    let mut out: std::collections::HashMap<i64, Vec<PlannedGradeNotif>> = std::collections::HashMap::new();
    let did_grade = computed_score.is_some() || excused_flag;
    if !may_broadcast(course, asg, opts, did_grade, existing) {
        return Ok(out);
    }
    if !crate::speedgrader_rows::any_submission_notifications_exist(pool).await? {
        return Ok(out);
    }

    // `context_sendable?`: course.available? && !course.concluded?
    if course.workflow_state != "available" || ns::course_concluded(pool, course.id, now).await? {
        return Ok(out);
    }
    if asg.workflow_state != "published" {
        return Ok(out);
    }

    let notif_graded = ns::notification_by_name(pool, "Submission Graded").await?;
    let notif_changed = ns::notification_by_name(pool, "Submission Grade Changed").await?;
    if notif_graded.is_none() && notif_changed.is_none() {
        return Ok(out);
    }

    let root_settings = ns::account_settings(pool, course.root_account_id).await?;
    let notif_graded = notif_graded.filter(|n| {
        !category_suppressed(root_settings.as_deref(), n.category.as_deref().unwrap_or(""))
    });
    let notif_changed = notif_changed.filter(|n| {
        !category_suppressed(root_settings.as_deref(), n.category.as_deref().unwrap_or(""))
    });
    if notif_graded.is_none() && notif_changed.is_none() {
        return Ok(out);
    }

    let (asg_title, only_visible_to_overrides): (Option<String>, bool) = sqlx::query_as(
        "SELECT title, COALESCE(only_visible_to_overrides, FALSE) FROM assignments WHERE id = $1",
    )
    .bind(asg.id)
    .fetch_one(pool)
    .await?;
    let assignment_title = asg_title.unwrap_or_default();
    let (course_name, course_code) = ns::course_names(pool, course.id).await?;
    let has_unassign: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM assignment_overrides WHERE assignment_id = $1 AND workflow_state = 'active' AND unassign_item = TRUE)",
    )
    .bind(asg.id)
    .fetch_one(pool)
    .await?;

    let autograded = grader.is_some_and(|g| g < 0);
    let new_excused = excused_flag && computed_score.is_none();
    let one_hour_ago = now - chrono::TimeDelta::hours(1);

    for (uid, maybe_sub) in existing {
        if *uid != original_student_id && maybe_sub.as_ref().is_some_and(|s| s.excused_bool()) {
            continue;
        }
        // `submission.posted?` after save
        let will_be_posted = maybe_sub.as_ref().is_some_and(|s| s.posted_at.is_some()) || !opts.post_manually;
        if !will_be_posted {
            continue;
        }
        if maybe_sub.as_ref().is_some_and(|s| s.quiz_submission_id.is_some()) {
            continue;
        }
        // `user_active_or_invited?`
        let active_or_invited: bool = sqlx::query_scalar(
            "SELECT EXISTS(
                SELECT 1 FROM enrollments e
                LEFT JOIN enrollment_states es ON es.enrollment_id = e.id
                WHERE e.course_id = $1 AND e.user_id = $2
                  AND e.type IN ('StudentEnrollment', 'StudentViewEnrollment')
                  AND e.workflow_state IN ('active', 'invited')
                  AND COALESCE(es.state, e.workflow_state) IN ('active', 'invited')
             )",
        )
        .bind(course.id)
        .bind(*uid)
        .fetch_one(pool)
        .await?;
        if !active_or_invited {
            continue;
        }
        // `user_has_visibility?`
        if only_visible_to_overrides || has_unassign {
            let visible: bool = sqlx::query_scalar(
                "SELECT EXISTS(
                    SELECT 1 FROM assignment_overrides ao
                    WHERE ao.assignment_id = $1 AND ao.workflow_state = 'active'
                      AND COALESCE(ao.unassign_item, FALSE) = FALSE
                      AND (
                        ao.set_type = 'Course'
                        OR (ao.set_type = 'ADHOC' AND EXISTS (
                              SELECT 1 FROM assignment_override_students aos
                              WHERE aos.assignment_override_id = ao.id AND aos.user_id = $2
                                AND aos.workflow_state <> 'deleted'))
                        OR (ao.set_type = 'CourseSection' AND EXISTS (
                              SELECT 1 FROM enrollments e
                              WHERE e.course_id = $3 AND e.user_id = $2 AND e.course_section_id = ao.set_id
                                AND e.workflow_state <> 'deleted'))
                        OR (ao.set_type = 'Group' AND EXISTS (
                              SELECT 1 FROM group_memberships gm
                              WHERE gm.group_id = ao.set_id AND gm.user_id = $2
                                AND gm.workflow_state = 'accepted'))
                      ))",
            )
            .bind(asg.id)
            .bind(*uid)
            .bind(course.id)
            .fetch_one(pool)
            .await?;
            if !visible {
                continue;
            }
        }

        let before_state = maybe_sub.as_ref().map(|s| s.workflow_state.as_str()).unwrap_or("unsubmitted");
        let before_score = maybe_sub.as_ref().and_then(|s| s.score);
        let before_grade = maybe_sub.as_ref().and_then(|s| s.grade.as_deref());
        let before_graded_at = maybe_sub.as_ref().and_then(|s| s.graded_at);
        let new_state = if (computed_score.is_some() && computed_grade.is_some()) || new_excused {
            "graded"
        } else {
            before_state
        };

        let changed_state_to_graded = before_state != "graded" && new_state == "graded";
        let grade_updated = before_state == "graded"
            && new_state == "graded"
            && (before_score != computed_score || before_grade != computed_grade);
        let graded_recently = before_graded_at.is_some_and(|t| t > one_hour_ago.into());

        let want_graded = !autograded && (changed_state_to_graded || (grade_updated && graded_recently));
        let want_changed = !graded_recently && grade_updated;
        if !want_graded && !want_changed {
            continue;
        }

        let mut recipients = vec![*uid];
        for obs in ns::observing_students_in_course(pool, &[*uid], &[course.id]).await? {
            if !recipients.contains(&obs) {
                recipients.push(obs);
            }
        }
        let student_name: String = sqlx::query_scalar::<_, Option<String>>(
            "SELECT name FROM users WHERE id = $1",
        )
        .bind(*uid)
        .fetch_optional(pool)
        .await?
        .flatten()
        .unwrap_or_default();

        let mut planned_for_user = Vec::new();
        for (kind, maybe_notif) in [
            (GradeNotificationKind::Graded, want_graded.then(|| notif_graded.as_ref()).flatten()),
            (GradeNotificationKind::GradeChanged, want_changed.then(|| notif_changed.as_ref()).flatten()),
        ] {
            let Some(notif) = maybe_notif else { continue };
            let plan = ns::plan_for(pool, notif, &recipients, &[course.id], Some(course.root_account_id), None, Some(now)).await?;
            let any = !(plan.deliveries.is_empty() && plan.summaries.is_empty());
            if !plan.channel_roots.is_empty() || !plan.policies.is_empty() || any {
                planned_for_user.push(PlannedGradeNotif {
                    kind,
                    notification: notif.clone(),
                    plan,
                    assignment_title: assignment_title.clone(),
                    course_name: course_name.clone(),
                    course_code: course_code.clone(),
                    student_name: student_name.clone(),
                });
            }
        }
        if !planned_for_user.is_empty() {
            out.insert(*uid, planned_for_user);
        }
    }

    Ok(out)
}

/// Whether `grade_student`'s saves could send a `Submission` broadcast
/// (`BroadcastPolicies::SubmissionPolicy`). Every one needs `course.available?`.
/// A grade or excusal leaves the submission `graded`, so only Submission Graded
/// and Grade Changed remain, and both need a posted grade on a published
/// assignment (`broadcasting_grades?`). Nothing posts a manually posted grade
/// here. Checkpoints and submission attributes keep the blanket check.
fn may_broadcast(
    course: &GradingCourseRow,
    asg: &GradingAssignmentRow,
    opts: &GradeStudentOpts<'_>,
    did_grade: bool,
    existing: &[(i64, Option<SubmissionFullRow>)],
) -> bool {
    if course.workflow_state != "available" {
        return false;
    }
    let plain_grade = did_grade
        && opts.submission_type.is_none()
        && opts.url.is_none()
        && opts.body.is_none()
        && asg.parent_assignment_id.is_none()
        && !asg.has_sub_assignments;
    if !plain_grade {
        return true;
    }
    let stays_unposted =
        opts.post_manually && existing.iter().all(|(_, s)| s.as_ref().is_none_or(|s| s.posted_at.is_none()));
    asg.workflow_state == "published" && !stays_unposted
}

/// What `Quizzes::QuizSubmission#update_assignment_submission` copies onto the
/// assignment submission before `grade_submission!` saves it.
pub struct QuizGradeFields<'a> {
    pub quiz_id: i64,
    pub quiz_submission_id: i64,
    pub qs_score: Option<f64>,
    pub kept_score: Option<f64>,
    pub finished_at: Option<NaiveDateTime>,
    pub pending_review: bool,
    pub attempt: i32,
    pub post_manually: bool,
    pub request_id: &'a str,
    /// `QuizSubmission#grader_id` (a teacher's score update); `None` is the
    /// autograder, `-quiz_id`.
    pub grader_id: Option<i64>,
    /// `just_completed?`: the quiz submission's `workflow_state` changed, so
    /// `grade_submission!` sets the assignment submission to `graded`.
    pub just_completed: bool,
    /// Which in-memory submission `update_assignment_submission` assigns to.
    pub instance: QuizSubmissionInstance,
}

/// The assignment submission instance a quiz save writes. Its attribute order
/// (the version and stream item YAML) follows what was read or assigned first.
#[derive(Clone, Copy)]
pub enum QuizSubmissionInstance {
    /// `find_or_create_submission`'s, on completion.
    Found,
    /// A completed ungraded attempt acquiring an assignment. The web
    /// controller suspends due-date caching, so this can create the row.
    Relink { created: bool },
    /// `update_scores`' `submission`: `mark_unread` loaded it and
    /// `with_versioning(explicit: true, &:save)` saved it first.
    /// `sent_to_stream` is that save's `@already_sent_to_stream`.
    AfterExplicitSave { sent_to_stream: bool },
}

/// `update_assignment_submission`'s assignments, then the save's callbacks'
/// reads, on a found submission (captured from Rails' version YAML).
const QUIZ_COMPLETE_LEADING: &[&str] = &[
    "assignment_id",
    "score",
    "submitted_at",
    "grade_matches_current_submission",
    "quiz_submission_id",
    "graded_at",
    "grader_id",
    "body",
    "user_id",
    "submission_type",
    "posted_at",
    "updated_at",
    "workflow_state",
    "excused",
    "custom_grade_status_id",
    "late_policy_status",
    "seconds_late_override",
];
/// What `mark_unread` and the explicit save read first (Rails' version YAML).
const QUIZ_EXPLICIT_LEADING: &[&str] = &["workflow_state", "grade"];

/// Validate the assignment before writing the quiz submission. The quiz
/// callback saves directly and never sets Submission#audit_grade_changes.
pub async fn quiz_grade_guards(
    pool: &PgPool,
    assignment_id: i64,
    _user_id: i64,
    _now: NaiveDateTime,
) -> Result<(), GradeError> {
    let asg = load_grading_assignment(pool, assignment_id)
        .await?
        .ok_or(GradeError::NotFound)?;
    load_grading_course(pool, asg.context_id)
        .await?
        .ok_or(GradeError::NotFound)?;
    Ok(())
}

/// A new empty submission shares one TimeWithZone between created_at and updated_at.
pub async fn version_empty_submission(
    pool: &PgPool, before: &SubmissionFullRow, now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    use canvas_core::yaml::RubyValue as R;
    let mut attrs = before.loaded_ruby_entries(&[]);
    for (key, value) in &mut attrs {
        match key {
            R::Str(k) if k == "created_at" => {
                if let R::Object { ivars, .. } = value {
                    for (_, field) in ivars {
                        if let R::Anchor(_, inner) = field { *field = (**inner).clone(); }
                    }
                }
                *value = R::Anchor(1, Box::new(value.clone()));
            }
            R::Str(k) if k == "updated_at" => *value = R::Alias(1),
            _ => {}
        }
    }
    insert_submission_version_and_index(pool, before, yaml::encode_ruby(&R::Hash(attrs)), now).await?;
    Ok(())
}

/// The assignment submission save a classic quiz completion triggers
/// (`update_assignment_submission`, `grade_submission!`, `update_if_pending`),
/// through the same `Submission` callbacks as `grade_student`.
pub async fn save_quiz_submission_grade(
    pool: &PgPool,
    assignment_id: i64,
    user_id: i64,
    f: &QuizGradeFields<'_>,
    now: NaiveDateTime,
) -> Result<SubmissionFullRow, GradeError> {
    let asg = load_grading_assignment(pool, assignment_id)
        .await?
        .ok_or(GradeError::NotFound)?;
    let course = load_grading_course(pool, asg.context_id)
        .await?
        .ok_or(GradeError::NotFound)?;
    require_module_actions()?;
    let gs = resolve_grading_standard_or_default(pool, &asg, &course, now).await?;
    let late_policy = load_late_policy(pool, course.id).await?;
    // A quiz taker with no submission row (a login-shard user's raw id on a
    // remote course) gets a new record: its version lists every column in order
    let existed = load_submission_any_state(pool, asg.id, user_id).await?.is_some();
    let before =
        find_or_create_submission_full(pool, course.id, asg.id, user_id, asg.root_account_id, now)
            .await?;

    let created = matches!(f.instance, QuizSubmissionInstance::Relink { created: true });
    if created {
        version_empty_submission(pool, &before, now).await?;
    }
    let mut sub = before.clone();
    if f.kept_score.is_some() {
        sub.score = f.kept_score;
    }
    sub.submitted_at = f.finished_at.map(Into::into);
    sub.grade_matches_current_submission = Some(!f.pending_review || f.attempt == 1);
    let regraded = f.pending_review && f.attempt != 1;
    sub.quiz_submission_id = Some(f.quiz_submission_id);
    sub.graded_at = Some(now.into());
    // Switchman's `id`s in the body are shard-local
    let local = |id: i64| canvas_core::id::GlobalId(id).local();
    sub.grader_id = Some(f.grader_id.unwrap_or(-f.quiz_id));
    let score_str = f.qs_score.map(ruby_float_to_s).unwrap_or_default();
    sub.body = Some(format!(
        "user: {}, quiz: {}, score: {score_str}, time: {} UTC",
        local(user_id),
        local(f.quiz_id),
        now.format("%Y-%m-%d %H:%M:%S")
    ));
    sub.user_id = user_id;
    sub.submission_type = Some("online_quiz".to_string());
    let posted_from_graded = before.posted_at.is_none() && !f.post_manually;
    if posted_from_graded {
        sub.posted_at = sub.graded_at;
    }
    // `grade_submission!` (when just completed), then `update_if_pending`
    if f.just_completed {
        sub.workflow_state = "graded".to_string();
    }
    if sub.score == f.qs_score {
        sub.workflow_state =
            if f.pending_review { "pending_review" } else { "graded" }.to_string();
    }

    save_submission_with_callbacks(
        pool,
        &course,
        &asg,
        &gs,
        late_policy.as_ref(),
        &before,
        &mut sub,
        &SaveOpts {
            skip_grade_calc: false,
            skip_grade_change_audit: false,
            stream_leading: None,
            regraded,
            audit_grade_changes: false,
            versioning: if created { Versioning::Explicit } else { Versioning::Save },
            graded_anonymously_set: false,
            post_manually: f.post_manually,
            discussion_checkpoints_enabled: false,
            ignore_unposted_anonymous: false,
            suspend_delete_submission_drafts: false,
            request_id: f.request_id,
            loaded_version_leading: Some(match f.instance {
                QuizSubmissionInstance::Found if !existed => &[],
                QuizSubmissionInstance::Found => QUIZ_COMPLETE_LEADING,
                QuizSubmissionInstance::Relink { created: true } => &[],
                QuizSubmissionInstance::Relink { created: false } => &[
                    "assignment_id", "score", "submitted_at", "grade_matches_current_submission",
                    "quiz_submission_id", "graded_at", "grader_id", "body", "user_id", "submission_type",
                    "posted_at", "updated_at", "workflow_state", "grade",
                ],
                QuizSubmissionInstance::AfterExplicitSave { .. } => QUIZ_EXPLICIT_LEADING,
            }),
            already_sent_to_stream: matches!(
                f.instance,
                QuizSubmissionInstance::AfterExplicitSave { sent_to_stream: true }
            ),
            completes_quiz: false,
            posted_at_is_graded_at: posted_from_graded,
            suspend_assignment_callbacks: false,

            mode: GradingMode::Individual,
            assignment_changed: None,
        },
        now,
    )
    .await?;
    // Quiz submissions do not broadcast grades. A changed submitted_at
    // may still qualify the assignment for a late submission notice.
    dispatch_instructor_notice(&course, &asg, &before, &sub, None, now);
    Ok(sub)
}

/// `submission.with_versioning(explicit: true, &:save)` on an unchanged
/// assignment submission: a new version of its current state. Returns whether
/// the save sent the submission to the stream.
pub async fn save_quiz_submission_explicit_version(
    pool: &PgPool,
    assignment_id: i64,
    user_id: i64,
    request_id: &str,
    now: NaiveDateTime,
) -> Result<bool, GradeError> {
    let asg = load_grading_assignment(pool, assignment_id)
        .await?
        .ok_or(GradeError::NotFound)?;
    let course = load_grading_course(pool, asg.context_id)
        .await?
        .ok_or(GradeError::NotFound)?;
    let Some(before) = load_submission_any_state(pool, asg.id, user_id).await? else {
        return Ok(false);
    };
    let gs = resolve_grading_standard_or_default(pool, &asg, &course, now).await?;
    let late_policy = load_late_policy(pool, course.id).await?;
    let mut sub = before.clone();
    save_submission_with_callbacks(
        pool,
        &course,
        &asg,
        &gs,
        late_policy.as_ref(),
        &before,
        &mut sub,
        &SaveOpts {
            versioning: Versioning::Explicit,
            request_id,
            loaded_version_leading: Some(QUIZ_EXPLICIT_LEADING),
            ..SaveOpts::default()
        },
        now,
    )
    .await?;
    Ok(crate::submission_callbacks::sends_to_stream(&sub, now))
}

/// A selected provisional grade's values, as `ProvisionalGrade#publish!` assigns them.
pub struct PublishedGrade<'a> {
    pub grade: Option<&'a str>,
    pub score: Option<f64>,
    pub graded_anonymously: Option<bool>,
    pub scorer_id: i64,
    pub post_manually: bool,
}

/// `ProvisionalGrade#publish!(skip_grade_calc: true)`: assign the grade and
/// `save!`, or `with_versioning(explicit: true) { save! }` when the
/// submission was already graded.
pub async fn publish_provisional_grade(
    pool: &PgPool,
    submission_id: i64,
    pg: &PublishedGrade<'_>,
    request_id: &str,
    now: NaiveDateTime,
) -> Result<(), GradeError> {
    let before = load_submission_by_id(pool, submission_id).await?.ok_or(GradeError::NotFound)?;
    let asg = load_grading_assignment(pool, before.assignment_id).await?.ok_or(GradeError::NotFound)?;
    let course = load_grading_course(pool, asg.context_id).await?.ok_or(GradeError::NotFound)?;
    let gs = resolve_grading_standard_or_default(pool, &asg, &course, now).await?;
    let late_policy = load_late_policy(pool, course.id).await?;
    let previously_graded = before.grade.is_some() || before.excused_bool();
    let mut sub = before.clone();
    sub.grade = pg.grade.map(str::to_string);
    sub.score = pg.score;
    sub.graded_anonymously = pg.graded_anonymously;
    sub.grader_id = Some(pg.scorer_id);
    sub.graded_at = Some(now.into());
    sub.grade_matches_current_submission = Some(true);
    save_submission_with_callbacks(
        pool,
        &course,
        &asg,
        &gs,
        late_policy.as_ref(),
        &before,
        &mut sub,
        &SaveOpts {
            versioning: if previously_graded { Versioning::Explicit } else { Versioning::Save },
            graded_anonymously_set: true,
            post_manually: pg.post_manually,
            request_id,
            loaded_version_leading: Some(&[]),
            stream_leading: Some(&[
                "assignment_id",
                "grade",
                "score",
                "graded_anonymously",
                "grader_id",
                "graded_at",
                "grade_matches_current_submission",
                "workflow_state",
            ]),
            skip_grade_calc: true,
            skip_grade_change_audit: true,
            ..SaveOpts::default()
        },
        now,
    )
    .await
}

/// `quiz_submission.latest_submitted_attempt.pending_review?`: the submission
/// itself when completed, otherwise its newest version.
async fn lti_result_needs_review(pool: &PgPool, submission_id: i64) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT EXISTS(
             SELECT 1 FROM lti_results
             WHERE submission_id = $1
               AND grading_progress = 'PendingManual'
               AND activity_progress IN ('Submitted', 'Completed')
         )",
    )
    .bind(submission_id)
    .fetch_one(pool)
    .await
}

async fn quiz_latest_attempt_pending_review(pool: &PgPool, qs_id: i64) -> Result<bool, sqlx::Error> {
    let state: Option<String> =
        sqlx::query_scalar("SELECT workflow_state FROM quiz_submissions WHERE id = $1")
            .bind(qs_id)
            .fetch_optional(pool)
            .await?;
    match state.as_deref() {
        None => Ok(false),
        Some("complete") => Ok(false),
        Some("pending_review") => Ok(true),
        Some(_) => {
            let yaml: Option<String> = sqlx::query_scalar(
                "SELECT yaml FROM versions \
                 WHERE versionable_type = 'Quizzes::QuizSubmission' AND versionable_id = $1 \
                 ORDER BY number DESC LIMIT 1",
            )
            .bind(qs_id)
            .fetch_optional(pool)
            .await?;
            Ok(yaml.is_some_and(|y| {
                y.lines().any(|l| l.trim_end() == "workflow_state: pending_review")
            }))
        }
    }
}

/// Ruby `Float#to_s` for the scores a quiz produces (`6.5`, `2.0`, `1.0e-05`).
fn ruby_float_to_s(v: f64) -> String {
    if v.fract() == 0.0 && v.abs() < 1e16 {
        format!("{v:.1}")
    } else {
        format!("{v}")
    }
}

#[derive(Clone, Debug, Default)]
pub struct StatusStickerOpts<'a> {
    pub grader_id: i64,
    pub status_changed: bool,
    pub custom_grade_status_id: Option<i64>,
    pub has_late_policy_status: bool,
    pub late_policy_status: Option<&'a str>,
    pub has_seconds_late_override: bool,
    pub seconds_late_override: Option<i64>,
    pub has_sticker: bool,
    pub sticker: Option<&'a str>,
    pub sub_assignment_tag: Option<&'a str>,
    pub graded_just_now: bool,
    pub post_manually: bool,
    pub discussion_checkpoints_enabled: bool,
    pub request_id: &'a str,
}

/// The API uses save! and reports validation errors. GradebooksController
/// uses update and ignores an invalid status.
pub enum StatusSave {
    Saved,
    Invalid(Vec<(&'static str, &'static str, &'static str)>),
}

/// Port of the status / sticker update block in `SubmissionsApiController#update` (lines 959-996).
pub async fn apply_status_and_sticker(
    pool: &PgPool,
    assignment_id: i64,
    submission_ids: &[i64],
    opts: &StatusStickerOpts<'_>,
    now: NaiveDateTime,
) -> Result<StatusSave, GradeError> {
    if submission_ids.is_empty() {
        return Ok(StatusSave::Saved);
    }
    let parent_asg = load_grading_assignment(pool, assignment_id)
        .await?
        .ok_or(GradeError::NotFound)?;
    let course = load_grading_course(pool, parent_asg.context_id)
        .await?
        .ok_or(GradeError::NotFound)?;

    let late_policy = load_late_policy(pool, course.id).await?;

    // Resolve checkpoint sub-assignment if `sub_assignment_tag` is provided
    let checkpoint_asg = if parent_asg.has_sub_assignments && opts.discussion_checkpoints_enabled {
        if let Some(tag) = opts.sub_assignment_tag.filter(|t| !t.is_empty()) {
            if let Some(cp_id) = find_checkpoint_assignment(pool, parent_asg.id, tag).await? {
                load_grading_assignment(pool, cp_id).await?
            } else {
                None
            }
        } else {
            None
        }
    } else {
        None
    };

    let target_asg = checkpoint_asg.as_ref().unwrap_or(&parent_asg);
    let gs = resolve_grading_standard_or_default(pool, target_asg, &course, now).await?;

    let mut target_subs = Vec::with_capacity(submission_ids.len());
    for &orig_sub_id in submission_ids {
        let Some(orig_sub) = load_submission_by_id(pool, orig_sub_id).await? else {
            continue;
        };
        let eff_sub = if let Some(ref cp_asg) = checkpoint_asg {
            load_submission_any_state(pool, cp_asg.id, orig_sub.user_id)
                .await?
                .unwrap_or(orig_sub)
        } else {
            orig_sub
        };
        target_subs.push(eff_sub);
    }

    require_module_actions()?;

    for before in target_subs {
        let mut sub = before.clone();
        if let Some(cs_id) = opts.custom_grade_status_id {
            sub.custom_grade_status_id = Some(cs_id);
        } else if opts.has_late_policy_status {
            sub.late_policy_status = opts.late_policy_status.map(str::to_string);
        }
        if sub.late_policy_status.as_deref() == Some("late") && opts.has_seconds_late_override {
            if let Some(slo) = opts.seconds_late_override {
                sub.seconds_late_override = Some(slo);
            }
        }
        if opts.has_sticker {
            sub.sticker = opts.sticker.map(str::to_string);
        }
        // Validate the applied attributes in Submission's declaration order.
        // In particular seconds_late_override is ignored unless status is late.
        let mut errors = Vec::new();
        if sub.seconds_late_override.is_some_and(|n| n < 0) {
            errors.push((
                "seconds_late_override",
                "must be greater than or equal to 0",
                "greater_than_or_equal_to",
            ));
        }
        if sub
            .late_policy_status
            .as_deref()
            .is_some_and(|s| !is_valid_late_policy_status(s))
        {
            errors.push(("late_policy_status", "is not included in the list", "inclusion"));
        }
        if sub.sticker.as_deref().is_some_and(|s| !is_valid_sticker(s)) {
            errors.push(("sticker", "is not included in the list", "inclusion"));
        }
        if !errors.is_empty() {
            return Ok(StatusSave::Invalid(errors));
        }
        if opts.status_changed {
            sub.grader_id = Some(opts.grader_id);
        }
        // `previously_graded = graded_just_now && (sub.grade.present? || sub.excused?)`
        // `previously_graded ? sub.save! : sub.with_versioning(explicit: true) { sub.save! }`
        let previously_graded =
            opts.graded_just_now && (sub.grade.is_some() || sub.excused_bool());

        let completes_quiz = check_quiz_score(pool, &sub, sub.entered_score()).await?;
        let mut leading = vec!["assignment_id", "user_id"];
        if opts.custom_grade_status_id.is_some() {
            leading.push("custom_grade_status_id");
        } else if opts.has_late_policy_status {
            leading.push("late_policy_status");
        }
        if sub.late_policy_status.as_deref() == Some("late") && opts.has_seconds_late_override {
            leading.push("seconds_late_override");
        }
        if opts.has_sticker {
            leading.push("sticker");
        }
        if opts.status_changed {
            leading.push("grader_id");
        }
        leading.push("workflow_state");
        leading.push("grade");
        save_submission_with_callbacks(
            pool,
            &course,
            target_asg,
            &gs,
            late_policy.as_ref(),
            &before,
            &mut sub,
            &SaveOpts {
                skip_grade_calc: false,
                skip_grade_change_audit: false,
                stream_leading: None,
                posted_at_is_graded_at: false,
                regraded: false,
                audit_grade_changes: false,
                versioning: if previously_graded { Versioning::Save } else { Versioning::Explicit },
                graded_anonymously_set: false,
                post_manually: opts.post_manually,
                discussion_checkpoints_enabled: opts.discussion_checkpoints_enabled,
                ignore_unposted_anonymous: false,
                suspend_delete_submission_drafts: false,
                request_id: opts.request_id,
                loaded_version_leading: Some(&leading),
                already_sent_to_stream: false,
                completes_quiz,
                suspend_assignment_callbacks: false,

                mode: GradingMode::Individual,
                assignment_changed: None,
            },
            now,
        )
        .await?;
        sync_quiz_submission_score(&sub);
    }

    Ok(StatusSave::Saved)
}

/// Assignment#post_submissions sends Submission Posted only for submissions
/// whose timestamp is about to change from nil. Plan all deliveries before
/// unmute! changes the assignment, including those for observing users.
pub async fn plan_posted_notifications(
    pool: &PgPool,
    assignment_id: i64,
    course_id: i64,
    now: NaiveDateTime,
) -> Result<Vec<crate::module_events::GradeNotificationEvent>, GradeError> {
    use crate::module_events::{GradeNotificationEvent, GradeNotificationKind};
    use crate::notify_store as ns;

    let mut out = Vec::new();
    let Some(notif) = ns::notification_by_name(pool, "Submission Posted").await? else {
        return Ok(out);
    };
    let course = load_grading_course(pool, course_id)
        .await?
        .ok_or(GradeError::NotFound)?;
    if course.workflow_state != "available" || ns::course_concluded(pool, course_id, now).await? {
        return Ok(out);
    }
    let settings = ns::account_settings(pool, course.root_account_id).await?;
    if category_suppressed(settings.as_deref(), notif.category.as_deref().unwrap_or("")) {
        return Ok(out);
    }
    let asg = load_grading_assignment(pool, assignment_id)
        .await?
        .ok_or(GradeError::NotFound)?;
    let parent = asg.parent_assignment_id.unwrap_or(assignment_id);
    let asg = if parent != assignment_id {
        load_grading_assignment(pool, parent)
            .await?
            .ok_or(GradeError::NotFound)?
    } else {
        asg
    };
    let title: Option<String> = sqlx::query_scalar("SELECT title FROM assignments WHERE id = $1")
        .bind(parent)
        .fetch_one(pool)
        .await?;
    let (course_name, course_code) = ns::course_names(pool, course_id).await?;
    let gs = resolve_grading_standard_or_default(pool, &asg, &course, now).await?;
    let ids: Vec<i64> = sqlx::query_scalar(
        "SELECT id FROM submissions WHERE assignment_id = $1 AND workflow_state <> 'deleted' AND posted_at IS NULL",
    )
    .bind(assignment_id)
    .fetch_all(pool)
    .await?;
    for id in ids {
        let Some(sub) = load_submission_by_id(pool, id).await? else { continue };
        let mut recipients = vec![sub.user_id];
        for obs in ns::observing_students_in_course(pool, &[sub.user_id], &[course_id]).await? {
            if !recipients.contains(&obs) {
                recipients.push(obs);
            }
        }
        let plan = ns::plan_for(pool, &notif, &recipients, &[course_id], Some(course.root_account_id), None, Some(now)).await?;
        if plan.channel_roots.is_empty() && plan.deliveries.is_empty() && plan.summaries.is_empty() && plan.policies.is_empty() {
            continue;
        }
        out.push(GradeNotificationEvent {
            kind: GradeNotificationKind::Posted,
            notification: notif.clone(),
            plan,
            submission_id: id,
            assignment_id: parent,
            assignment_title: title.clone().unwrap_or_default(),
            course_id,
            course_account_id: course.account_id,
            course_name: course_name.clone(),
            course_code: course_code.clone(),
            root_account_id: course.root_account_id,
            student_id: sub.user_id,
            student_name: String::new(),
            score: sub.score,
            letter_grade: sub
                .score
                .map(|sc| score_to_grade(sc, sub.grade.as_deref(), asg.points_possible, "letter_grade", &gs)),
            points_possible: asg.points_possible,
            excused: sub.excused_bool(),
            pending_review: sub.workflow_state == "pending_review",
            graded_at: sub.graded_at,
        });
    }
    Ok(out)
}

/// `submission.create_alert_on_post if submission.graded?` for each previously
/// unposted submission, in the order `post_submissions` loaded them.
async fn alerts_on_post(
    pool: &PgPool,
    assignment_id: i64,
    course_id: i64,
    prev_unposted_ids: &[i64],
) -> Result<(), GradeError> {
    if prev_unposted_ids.is_empty() {
        return Ok(());
    }
    let Some(asg) = load_grading_assignment(pool, assignment_id).await? else {
        return Ok(());
    };
    let Some(pp) = asg.points_possible.filter(|p| *p > 0.0) else {
        return Ok(());
    };
    let ctx_type = if asg.parent_assignment_id.is_some() { "SubAssignment" } else { "Assignment" };
    for &id in prev_unposted_ids {
        let Some(sub) = load_submission_by_id(pool, id).await? else { continue };
        // `graded?`, then `grader_id && !autograded?`
        if !sub.graded() || sub.grader_id.is_none_or(|g| g < 0) {
            continue;
        }
        crate::module_events::push(crate::module_events::ModuleEvent::GradeAlert(Box::new(
            crate::observer_grade_alerts::GradeAlert {
                student_id: sub.user_id,
                assignment_id,
                context_type: ctx_type,
                course_id,
                grade: sub.grade.clone(),
                graded_at: sub.graded_at,
                prev_percentage: None,
                percentage: sub.score.map(|s| s / pp * 100.0),
            },
        )));
    }
    Ok(())
}

/// Port of `AbstractAssignment#post_submissions` (`app/models/abstract_assignment.rb:4367`).
#[allow(clippy::too_many_arguments)]
pub async fn post_submissions(
    pool: &PgPool,
    assignment_id: i64,
    course_id: i64,
    submission_ids: Option<&[i64]>,
    skip_updating_timestamp: bool,
    skip_muted_changed: bool,
    skip_content_participation_refresh: bool,
    notifications: Vec<crate::module_events::GradeNotificationEvent>,
    now: NaiveDateTime,
) -> Result<(), GradeError> {
    let recompute = RecomputeOptions::default();
    post_submissions_with(
        pool,
        assignment_id,
        course_id,
        submission_ids,
        skip_updating_timestamp,
        skip_muted_changed,
        skip_content_participation_refresh,
        recompute,
        notifications,
        now,
    )
    .await
}

/// [`post_submissions`] with `recompute_student_scores`' options.
#[allow(clippy::too_many_arguments)]
async fn post_submissions_with(
    pool: &PgPool,
    assignment_id: i64,
    course_id: i64,
    submission_ids: Option<&[i64]>,
    skip_updating_timestamp: bool,
    _skip_muted_changed: bool,
    skip_content_participation_refresh: bool,
    recompute: RecomputeOptions,
    notifications: Vec<crate::module_events::GradeNotificationEvent>,
    now: NaiveDateTime,
) -> Result<(), GradeError> {
    let rows: Vec<(i64, i64, Option<NaiveDateTime>)> = if let Some(ids) = submission_ids {
        if ids.is_empty() {
            return Ok(());
        }
        sqlx::query_as(
            "SELECT id, user_id, posted_at FROM submissions
             WHERE assignment_id = $1 AND workflow_state <> 'deleted' AND id = ANY($2)",
        )
        .bind(assignment_id)
        .bind(ids)
        .fetch_all(pool)
        .await?
    } else {
        sqlx::query_as(
            "SELECT id, user_id, posted_at FROM submissions
             WHERE assignment_id = $1 AND workflow_state <> 'deleted'",
        )
        .bind(assignment_id)
        .fetch_all(pool)
        .await?
    };

    if rows.is_empty() {
        return Ok(());
    }

    let sub_ids: Vec<i64> = rows.iter().map(|r| r.0).collect();
    let mut user_ids: Vec<i64> = rows.iter().map(|r| r.1).collect();
    user_ids.sort_unstable();
    user_ids.dedup();
    let prev_unposted_ids: Vec<i64> = rows
        .iter()
        .filter(|r| r.2.is_none())
        .map(|r| r.0)
        .collect();

    if !skip_updating_timestamp {
        { let mut scope = crate::shards::WriteScope::for_parent(pool, course_id).await?; let __r = sqlx::query(
            "UPDATE submissions SET posted_at = $2, updated_at = $2 WHERE id = ANY($1)",
        )
        .bind(scope.stored_slice(&sub_ids)?)
        .bind(now)
        .execute(&mut *scope.tx)
        .await?; scope.tx.commit().await?; __r };
        for event in notifications {
            if prev_unposted_ids.contains(&event.submission_id) {
                crate::module_events::push(crate::module_events::ModuleEvent::GradeNotification(Box::new(event)));
            }
        }
        if crate::module_events::active() {
            alerts_on_post(pool, assignment_id, course_id, &prev_unposted_ids).await?;
        }
    }

    // `show_stream_items(submissions:)`
    let stream_item_ids: Vec<i64> = sqlx::query_scalar(
        "SELECT id FROM stream_items
         WHERE asset_type = 'Submission' AND asset_id = ANY($1)",
    )
    .bind(&sub_ids)
    .fetch_all(pool)
    .await?;
    if !stream_item_ids.is_empty() {
        for (user_shard, _) in crate::shards::group_by_shard(&user_ids) {
            let mut scope = crate::shards::WriteScope::for_shard(pool, user_shard).await?;
            sqlx::query(
                "UPDATE stream_item_instances SET hidden = FALSE
                 WHERE hidden = TRUE AND stream_item_id = ANY($1)",
            )
            .bind(scope.stored_slice(&stream_item_ids)?)
            .execute(&mut *scope.tx)
            .await?;
            scope.tx.commit().await?;
        }
    }

    // Unhide hidden submission_comments and refresh submission_comments_count
    let hidden_comment_sub_ids: Vec<i64> = sqlx::query_scalar(
        "SELECT DISTINCT submission_id FROM submission_comments
         WHERE hidden = TRUE AND submission_id = ANY($1)",
    )
    .bind(&sub_ids)
    .fetch_all(pool)
    .await?;
    if !hidden_comment_sub_ids.is_empty() {
        let mut scope = crate::shards::WriteScope::for_parent(pool, course_id).await?;
        let stored_hidden = scope.stored_slice(&hidden_comment_sub_ids)?;
        sqlx::query(
            "UPDATE submission_comments SET hidden = FALSE, updated_at = $2
             WHERE hidden = TRUE AND submission_id = ANY($1)",
        )
        .bind(&stored_hidden)
        .bind(now)
        .execute(&mut *scope.tx)
        .await?;

        sqlx::query(
            "UPDATE submissions SET submission_comments_count = (
                SELECT COUNT(*) FROM submission_comments sc
                WHERE sc.submission_id = submissions.id
                  AND sc.hidden = FALSE
                  AND sc.draft IS NOT TRUE
                  AND sc.provisional_grade_id IS NULL
             ) WHERE id = ANY($1)",
        )
        .bind(&stored_hidden)
        .execute(&mut *scope.tx)
        .await?;
        scope.tx.commit().await?;
    }

    recompute_posted_scores(pool, assignment_id, course_id, &user_ids, recompute, now).await?;
    // `delay_if_production.recalculate_module_progressions(submission_ids)`
    // (nil ids find no submissions)
    if let Some(ids) = submission_ids {
        crate::module_events::push(crate::module_events::ModuleEvent::Recalculate {
            assignment_id,
            submission_ids: ids.to_vec(),
        });
    }

    if !skip_content_participation_refresh && !prev_unposted_ids.is_empty() {
        { let mut scope = crate::shards::WriteScope::for_parent(pool, course_id).await?; let __r = sqlx::query(
            "UPDATE content_participations SET workflow_state = 'unread', updated_at = $2
             WHERE content_type = 'Submission' AND content_id = ANY($1)
               AND content_item = 'grade' AND workflow_state = 'read'",
        )
        .bind(scope.stored_slice(&prev_unposted_ids)?)
        .bind(now)
        .execute(&mut *scope.tx)
        .await?; scope.tx.commit().await?; __r };

        refresh_submission_counts(pool, course_id, &user_ids, now).await?;
    }

    Ok(())
}

/// Hide the visible subset selected by a Progress::Work job.
#[allow(clippy::too_many_arguments)]
pub async fn hide_submissions(
    pool: &PgPool,
    assignment_id: i64,
    course_id: i64,
    ids: &[i64],
    users: &[i64],
    skip_timestamp: bool,
    skip_refresh: bool,
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    if !skip_timestamp {
        { let mut scope = crate::shards::WriteScope::for_parent(pool, course_id).await?; let __r = sqlx::query(
            "UPDATE submissions SET posted_at = NULL, posted_comments_at = NULL, updated_at = $2
             WHERE id = ANY($1) AND assignment_id = $3 AND workflow_state <> 'deleted'",
        )
        .bind(scope.stored_slice(ids)?)
        .bind(now)
        .bind(scope.stored(assignment_id)?)
        .execute(&mut *scope.tx)
        .await?; scope.tx.commit().await?; __r };
    }
    if !skip_refresh {
        refresh_submission_counts(pool, course_id, users, now).await?;
    }
    crate::assignments_store::hide_submission_stream_items(pool, course_id, ids, users, now).await?;
    recompute_posted_scores(pool, assignment_id, course_id, users, RecomputeOptions::default(), now).await
}

pub async fn refresh_submission_counts(
    pool: &PgPool, course_id: i64, user_ids: &[i64], now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    for uid in user_ids {
        let unread = sdb::compute_unread_submission_count(pool, course_id, *uid).await?;
        { let mut scope = crate::shards::WriteScope::for_parent(pool, course_id).await?; let __r = sqlx::query(
            "UPDATE content_participation_counts
             SET unread_count = $3, updated_at = $4
             WHERE context_type = 'Course' AND context_id = $1
               AND user_id = $2 AND content_type = 'Submission'",
        )
        .bind(scope.stored(course_id)?)
        .bind(uid)
        .bind(unread.max(0))
        .bind(now)
        .execute(&mut *scope.tx)
        .await?; scope.tx.commit().await?; __r };
    }
    Ok(())
}

async fn recompute_posted_scores(
    pool: &PgPool, assignment_id: i64, course_id: i64, user_ids: &[i64],
    recompute: RecomputeOptions, now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    // `course.recompute_student_scores(user_ids)`
    let visible_uids: Vec<i64> = sqlx::query_scalar(
        "SELECT DISTINCT user_id FROM enrollments
         WHERE course_id = $1 AND user_id = ANY($2)
           AND workflow_state NOT IN ('rejected', 'completed', 'deleted')
           AND type IN ('StudentEnrollment', 'StudentViewEnrollment')",
    )
    .bind(course_id)
    .bind(user_ids)
    .fetch_all(pool)
    .await?;
    if !visible_uids.is_empty() {
        grade_calculator::recompute_final_score(
            pool,
            &visible_uids,
            course_id,
            now,
            recompute,
        )
        .await?;
    }

    update_muted_status(pool, assignment_id, course_id, now).await?;
    Ok(())
}

async fn update_muted_status(
    pool: &PgPool, assignment_id: i64, course_id: i64, now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, course_id).await?;
    let local_assignment = scope.stored(assignment_id)?;
    // `update_muted_status!`
    let has_unposted: bool = sqlx::query_scalar(
        "SELECT EXISTS(
            SELECT 1 FROM submissions
            WHERE assignment_id = $1 AND workflow_state <> 'deleted' AND posted_at IS NULL
         )",
    )
    .bind(local_assignment)
    .fetch_one(&mut *scope.tx)
    .await?;
    // update!(muted:) validates the assignment. In particular a stale
    // moderated assignment with zero graders cannot save a new version.
    let muted_changed = sqlx::query(
        "UPDATE assignments SET muted = $2, updated_at = $3
         WHERE id = $1 AND COALESCE(muted, FALSE) IS DISTINCT FROM $2
           AND (moderated_grading IS NOT TRUE OR grader_count > 0)",
    )
    .bind(local_assignment)
    .bind(has_unposted)
    .bind(now)
    .execute(&mut *scope.tx)
    .await?
    .rows_affected()
        > 0;
    if muted_changed {
        crate::assignment_versions::version_setting(&mut scope.tx, local_assignment, "muted", now).await?;
    }
    scope.tx.commit().await?;
    if muted_changed {
        // `touch_context` (after the save's transaction commits)
        crate::assignments_store::touch_course(pool, course_id, now).await?;
    }
    Ok(())
}

/// Check if an instructor/admin comment would post an unposted auto-policy submission
/// (`Submission#comment_causes_posting?`) and run `update!(posted_at: now)` -> `post_submissions`.
pub async fn post_submission_for_comment(
    pool: &PgPool,
    assignment_id: i64,
    course_id: i64,
    submission_id: i64,
    now: NaiveDateTime,
) -> Result<(), GradeError> {
    // A comment only changes posted_at. grade_change_audit does not
    // queue a handler without grade_changed or force_audit, and
    // handle_posted_at_changed skips grade_posting_in_progress broadcasts.
    // `update!(posted_at:)` runs `post_submissions` inside its transaction, and
    // `update_score_statistics` reads on the secondary connection, which
    // sees only committed rows: the statistics of the scores before this request
    crate::score_statistics::update(pool, course_id, now).await?;
    // `update!(posted_at:)`: its `before_save :set_lti_id` fills a missing lti_id
    { let mut scope = crate::shards::WriteScope::for_parent(pool, course_id).await?; let __r = sqlx::query(
        "UPDATE submissions SET posted_at = $2, updated_at = $2, lti_id = COALESCE(lti_id, gen_random_uuid()::text) WHERE id = $1",
    )
    .bind(scope.stored(submission_id)?)
    .bind(now)
    .execute(&mut *scope.tx)
    .await?; scope.tx.commit().await?; __r };
    // the save's `on_update_send_to_streams` and `touch_user`, before
    // `handle_posted_at_changed` posts it
    if let Some(sub) = load_submission_by_id(pool, submission_id).await? {
        // `save_comment_to_submission` assigns `group` to the submission
        // `find_or_create_submission` scoped to the assignment
        crate::submission_callbacks::send_to_stream(pool, &sub, &["assignment_id", "group_id"], now).await?;
        crate::submission_callbacks::touch_user(pool, sub.user_id, now).await?;
    }

    // handle_posted_at_changed already set posted_at.
    post_submissions_with(
        pool,
        assignment_id,
        course_id,
        Some(&[submission_id]),
        true,
        true,
        true,
        RecomputeOptions { score_statistics: false, ..RecomputeOptions::default() },
        Vec::new(),
        now,
    )
    .await
}

/// Set `submission_comments.group_comment_id` for a group comment.
pub async fn set_submission_comment_group_id(
    pool: &PgPool,
    comment_id: i64,
    group_comment_id: &str,
) -> Result<(), sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, comment_id).await?;
    sqlx::query("UPDATE submission_comments SET group_comment_id = $2 WHERE id = $1")
        .bind(scope.stored(comment_id)?)
        .bind(group_comment_id)
        .execute(&mut *scope.tx)
        .await?;
    scope.tx.commit().await?;
    Ok(())
}

/// Check whether `user_id` is a course instructor (`Course#instructor_ids`).
pub async fn is_course_instructor(
    pool: &PgPool,
    course_id: i64,
    user_id: i64,
) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT EXISTS(
            SELECT 1 FROM enrollments
            WHERE course_id = $1 AND user_id = $2
              AND type IN ('TeacherEnrollment', 'TaEnrollment', 'DesignerEnrollment')
              AND workflow_state NOT IN ('rejected', 'deleted')
         )",
    )
    .bind(course_id)
    .bind(user_id)
    .fetch_one(pool)
    .await
}

// ---------------------------------------------------------------------------
// Target 2: `AbstractAssignment#submit_homework` & helpers
// ---------------------------------------------------------------------------

/// Port of `CanvasHttp.validate_url(value, allowed_schemes: %w[http https])`
/// as used by `Submission`'s `validates_as_url :url`.
pub fn validate_and_normalize_url(raw: &str) -> Result<String, ()> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(());
    }
    if !trimmed.is_ascii() {
        return Err(());
    }
    if trimmed.bytes().any(|b| {
        b <= 0x20 || b >= 0x7f || matches!(b, b'"' | b'<' | b'>' | b'\\' | b'^' | b'`' | b'{' | b'|' | b'}')
    }) {
        return Err(());
    }

    let normalized = if let Some(idx) = trimmed.find("://") {
        let scheme = &trimmed[..idx];
        if !scheme.eq_ignore_ascii_case("http") && !scheme.eq_ignore_ascii_case("https") {
            return Err(());
        }
        trimmed.to_string()
    } else {
        // Check for a `scheme:...` without `//` before any `/`, `?`, `#`.
        let head_end = trimmed.find(['/', '?', '#']).unwrap_or(trimmed.len());
        let head = &trimmed[..head_end];
        if let Some(colon) = head.find(':') {
            let before = &head[..colon];
            let after = &head[colon + 1..];
            // `host:port` is allowed (all-digit port); any other `scheme:...` is rejected
            // (e.g., `javascript:...`, `mailto:...`, `ftp:...`).
            let is_port = !before.is_empty()
                && !after.is_empty()
                && after.bytes().all(|b| b.is_ascii_digit());
            if !is_port {
                return Err(());
            }
        }
        format!("http://{trimmed}")
    };

    let after_scheme = normalized
        .split_once("://")
        .map(|(_, r)| r)
        .ok_or(())?;
    let authority = after_scheme
        .split(['/', '?', '#'])
        .next()
        .unwrap_or("");
    // Strip optional userinfo@ and :port
    let host_port = authority.rsplit('@').next().unwrap_or("");
    let host = if host_port.starts_with('[') {
        host_port.split(']').next().unwrap_or("").trim_start_matches('[')
    } else {
        host_port.split(':').next().unwrap_or("")
    };
    if host.trim().is_empty() {
        return Err(());
    }
    Ok(normalized)
}

#[derive(Clone, Debug, FromRow)]
pub struct AssignmentSubmitMeta {
    pub annotatable_attachment_id: Option<i64>,
    pub allowed_extensions: Option<String>,
    pub turnitin_enabled: bool,
    pub has_tool_lookup: bool,
    pub has_asset_processors: bool,
}

impl AssignmentSubmitMeta {
    pub fn annotation_matches(&self, opts: &SubmitHomeworkOpts<'_>) -> bool {
        opts.submission_type != Some("student_annotation")
            || (opts.annotatable_attachment_id.is_some()
                && opts.annotatable_attachment_id == self.annotatable_attachment_id)
    }
}

pub async fn load_assignment_submit_meta(
    pool: &PgPool,
    assignment_id: i64,
) -> Result<Option<AssignmentSubmitMeta>, sqlx::Error> {
    sqlx::query_as(
        "SELECT a.annotatable_attachment_id,
                a.allowed_extensions,
                COALESCE(a.turnitin_enabled, FALSE) AS turnitin_enabled,
                EXISTS(
                    SELECT 1 FROM assignment_configuration_tool_lookups l
                    WHERE l.assignment_id = a.id
                ) AS has_tool_lookup,
                EXISTS(
                    SELECT 1 FROM lti_asset_processors ap
                    WHERE ap.assignment_id = a.id AND ap.workflow_state <> 'deleted'
                ) AS has_asset_processors
         FROM assignments a
         WHERE a.id = $1",
    )
    .bind(assignment_id)
    .fetch_optional(pool)
    .await
}

pub async fn lti_resource_link_exists(
    pool: &PgPool,
    course_id: i64,
    lookup_uuid: &str,
) -> Result<bool, sqlx::Error> {
    // Reject non-UUID strings cleanly before binding to uuid column.
    let valid_uuid = lookup_uuid.len() == 36
        && lookup_uuid
            .bytes()
            .enumerate()
            .all(|(i, b)| match i {
                8 | 13 | 18 | 23 => b == b'-',
                _ => b.is_ascii_hexdigit(),
            });
    if !valid_uuid {
        return Ok(false);
    }
    sqlx::query_scalar(
        "SELECT EXISTS(
            SELECT 1 FROM lti_resource_links
            WHERE context_type = 'Course' AND context_id = $1 AND lookup_uuid = $2::uuid
         )",
    )
    .bind(course_id)
    .bind(lookup_uuid)
    .fetch_one(pool)
    .await
}

#[derive(Clone, Debug, FromRow)]
pub struct SubmitAttachmentRow {
    pub id: i64,
    pub context_type: Option<String>,
    pub context_id: Option<i64>,
    pub content_type: Option<String>,
    pub display_name: Option<String>,
    pub filename: Option<String>,
    pub size: Option<i64>,
    pub md5: Option<String>,
    pub namespace: Option<String>,
    pub encoding: Option<String>,
    pub media_entry_id: Option<String>,
    pub root_account_id: Option<i64>,
    pub user_id: Option<i64>,
    pub folder_id: Option<i64>,
    pub root_attachment_id: Option<i64>,
    pub folder_submission_context_code: Option<String>,
}

/// Mirror `SubmissionsController#lookup_existing_attachments`:
/// preserves requested order, matching active (`file_state = 'available'`) attachments
/// belonging to `@submission_user` or `@group`.
pub async fn lookup_submission_attachments(
    pool: &PgPool,
    user_id: i64,
    group_id: Option<i64>,
    ids: &[i64],
) -> Result<Vec<SubmitAttachmentRow>, sqlx::Error> {
    if ids.is_empty() {
        return Ok(vec![]);
    }
    let rows: Vec<SubmitAttachmentRow> = sqlx::query_as(
        "SELECT a.id, a.context_type, a.context_id, a.content_type, a.display_name,
                a.filename, a.size, a.md5, a.namespace, a.encoding, a.media_entry_id,
                a.root_account_id, a.user_id, a.folder_id, a.root_attachment_id,
                f.submission_context_code AS folder_submission_context_code
         FROM attachments a
         LEFT JOIN folders f ON f.id = a.folder_id
         WHERE a.id = ANY($1)
           AND a.file_state = 'available'
           AND ((a.context_type = 'User' AND a.context_id = $2)
                OR ($3::bigint IS NOT NULL AND a.context_type = 'Group' AND a.context_id = $3))",
    )
    .bind(ids)
    .bind(user_id)
    .bind(group_id)
    .fetch_all(pool)
    .await?;

    let by_id: HashMap<i64, SubmitAttachmentRow> = rows.into_iter().map(|r| (r.id, r)).collect();
    let mut out = Vec::with_capacity(ids.len());
    let mut seen = HashSet::new();
    for &id in ids {
        if seen.insert(id) {
            if let Some(row) = by_id.get(&id) {
                out.push(row.clone());
            }
        }
    }
    Ok(out)
}

pub async fn attachment_used_in_submission_history(
    pool: &PgPool,
    course_id: i64,
    att: &SubmitAttachmentRow,
) -> Result<bool, sqlx::Error> {
    let att_id_str = att.id.to_string();
    let in_current: bool = sqlx::query_scalar(
        "SELECT EXISTS(
            SELECT 1 FROM submissions
            WHERE attachment_id = $1
               OR $2 = ANY(string_to_array(COALESCE(attachment_ids, ''), ','))
         )",
    )
    .bind(att.id)
    .bind(&att_id_str)
    .fetch_one(pool)
    .await?;
    if in_current {
        return Ok(true);
    }
    let att_user_id = if att.context_type.as_deref() == Some("User") {
        att.context_id
    } else {
        att.user_id
    };
    let Some(uid) = att_user_id else {
        return Ok(false);
    };
    let versions: Vec<Option<String>> = sqlx::query_scalar(
        "SELECT v.yaml
         FROM versions v
         INNER JOIN submissions s ON s.id = v.versionable_id
         WHERE v.versionable_type = 'Submission'
           AND s.course_id = $1 AND s.user_id = $2",
    )
    .bind(course_id)
    .bind(uid)
    .fetch_all(pool)
    .await?;
    for yaml_raw in versions.into_iter().flatten() {
        if let Ok(Yaml::Hash(entries)) = yaml::decode(&yaml_raw) {
            for (k, v) in entries {
                let key = match k {
                    Yaml::Str(s) | Yaml::Symbol(s) => s,
                    _ => continue,
                };
                if key == "attachment_id" {
                    if matches!(v, Yaml::Int(n) if n == att.id) {
                        return Ok(true);
                    }
                } else if key == "attachment_ids" {
                    if let Yaml::Str(s) = v {
                        if s.split(',').any(|part| part.trim() == att_id_str) {
                            return Ok(true);
                        }
                    }
                }
            }
        }
    }
    Ok(false)
}

pub async fn get_or_create_submissions_folder(
    pool: &PgPool,
    context_type: &str,
    context_id: i64,
    root_account_id: i64,
    course_id: i64,
    course_name: &str,
    now: NaiveDateTime,
) -> Result<i64, sqlx::Error> {
    let root_account_id = crate::files_store::folder_root_account_id(context_type, root_account_id);
    let root = crate::files_store::get_or_create_root_folder(
        pool,
        context_type,
        context_id,
        root_account_id,
        now,
    )
    .await?;
    let root_full = root
        .full_name
        .as_deref()
        .unwrap_or(if context_type == "User" { "my files" } else { "group files" });

    // 1. `<root>/Submissions` (`submission_context_code = 'root'`)
    let subs_root_id: i64 = if let Some(id) = sqlx::query_scalar::<_, i64>(
        "SELECT id FROM folders
         WHERE context_type = $1 AND context_id = $2
           AND parent_folder_id = $3 AND submission_context_code = 'root'
           AND workflow_state <> 'deleted'
         ORDER BY id ASC LIMIT 1",
    )
    .bind(context_type)
    .bind(context_id)
    .bind(root.id)
    .fetch_optional(pool)
    .await?
    {
        id
    } else {
        let pos = crate::files_store::next_folder_position(pool, root.id).await?;
        let full_name = format!("{root_full}/Submissions");
        { let mut scope = crate::shards::WriteScope::for_parent(pool, context_id).await?; let __raw = sqlx::query_scalar(
            "INSERT INTO folders
                (name, full_name, context_type, context_id, parent_folder_id,
                 submission_context_code, root_account_id, workflow_state, position, created_at, updated_at)
             VALUES ('Submissions', $1, $2, $3, $4, 'root', $5, 'visible', $6, $7, $7)
             RETURNING id",
        )
        .bind(&full_name)
        .bind(context_type)
        .bind(scope.stored(context_id)?)
        .bind(scope.stored(root.id)?)
        .bind(scope.stored(root_account_id)?)
        .bind(pos)
        .bind(now)
        .fetch_one(&mut *scope.tx)
        .await?; let __r = scope.returned(__raw)?; scope.tx.commit().await?; __r }
    };

    if context_type != "User" {
        return Ok(subs_root_id);
    }

    // 2. For User: `<root>/Submissions/<course.name>` (`submission_context_code = 'course_<id>'`)
    let code = format!("course_{course_id}");
    if let Some(id) = sqlx::query_scalar::<_, i64>(
        "SELECT id FROM folders
         WHERE context_type = 'User' AND context_id = $1
           AND parent_folder_id = $2 AND submission_context_code = $3
           AND workflow_state <> 'deleted'
         ORDER BY id ASC LIMIT 1",
    )
    .bind(context_id)
    .bind(subs_root_id)
    .bind(&code)
    .fetch_optional(pool)
    .await?
    {
        return Ok(id);
    }
    let pos = crate::files_store::next_folder_position(pool, subs_root_id).await?;
    let name = if course_name.is_empty() {
        format!("Course {course_id}")
    } else {
        course_name.to_string()
    };
    let full_name = format!("{root_full}/Submissions/{name}");
    { let mut scope = crate::shards::WriteScope::for_parent(pool, context_id).await?; let __raw = sqlx::query_scalar(
        "INSERT INTO folders
            (name, full_name, context_type, context_id, parent_folder_id,
             submission_context_code, root_account_id, workflow_state, position, created_at, updated_at)
         VALUES ($1, $2, 'User', $3, $4, $5, $6, 'visible', $7, $8, $8)
         RETURNING id",
    )
    .bind(&name)
    .bind(&full_name)
    .bind(scope.stored(context_id)?)
    .bind(scope.stored(subs_root_id)?)
    .bind(&code)
    .bind(scope.stored(root_account_id)?)
    .bind(pos)
    .bind(now)
    .fetch_one(&mut *scope.tx)
    .await?; let __r = scope.returned(__raw)?; scope.tx.commit().await?; Ok(__r) }
}

/// Port of `Lti::V1p1::Asset.opaque_identifier_for(student)` for a `User`.
pub async fn opaque_user_lti_id(
    pool: &PgPool,
    user_id: i64,
    encryption_key: &str,
    now: NaiveDateTime,
) -> Result<String, sqlx::Error> {
    let existing: Option<Option<String>> =
        sqlx::query_scalar("SELECT lti_context_id FROM users WHERE id = $1")
            .bind(user_id)
            .fetch_optional(pool)
            .await?;
    if let Some(Some(id)) = existing {
        if !id.is_empty() {
            return Ok(id);
        }
    }
    let shard = crate::default_shard_id(pool).await?;
    let global_id = crate::shards::global_id(shard, user_id);
    let candidate = canvas_core::token::hashed(&format!("user_{global_id}"), encryption_key);
    let updated: Result<_, sqlx::Error> = async {
        let mut scope = crate::shards::WriteScope::for_parent(pool, user_id).await?;
        let __r = sqlx::query(
            "UPDATE users SET lti_context_id = $2, updated_at = $3
             WHERE id = $1 AND lti_context_id IS NULL",
        )
        .bind(scope.stored(user_id)?)
        .bind(&candidate)
        .bind(now)
        .execute(&mut *scope.tx)
        .await?;
        scope.tx.commit().await?;
        Ok(__r)
    }
    .await;
    match updated {
        Ok(_) => {
            let saved: Option<String> =
                sqlx::query_scalar("SELECT lti_context_id FROM users WHERE id = $1")
                    .bind(user_id)
                    .fetch_optional(pool)
                    .await?
                    .flatten();
            Ok(saved.unwrap_or(candidate))
        }
        Err(_) => {
            let fallback = generate_uuid_v4();
            let _ = { let mut scope = crate::shards::WriteScope::for_parent(pool, user_id).await?; let __r = sqlx::query(
                "UPDATE users SET lti_context_id = $2, updated_at = $3
                 WHERE id = $1 AND lti_context_id IS NULL",
            )
            .bind(scope.stored(user_id)?)
            .bind(&fallback)
            .bind(now)
            .execute(&mut *scope.tx)
            .await?; scope.tx.commit().await?; __r };
            Ok(fallback)
        }
    }
}

pub struct SubmitHomeworkOpts<'a> {
    pub submission_type: Option<&'a str>,
    pub body: Option<&'a str>,
    pub url: Option<&'a str>,
    /// `opts[:attachments]`; `None` when the caller passes no such key, so
    /// `attachment_ids` stays NULL rather than `""`
    pub attachment_ids: Option<Vec<i64>>,
    pub media_comment_id: Option<&'a str>,
    pub media_comment_type: Option<&'a str>,
    pub submitted_at: Option<NaiveDateTime>,
    pub comment: Option<&'a str>,
    pub group_comment: bool,
    pub eula_agreement_timestamp: Option<&'a str>,
    pub resource_link_lookup_uuid: Option<&'a str>,
    pub annotatable_attachment_id: Option<i64>,
    pub effective_due_date: Option<crate::civil_date::WideTime>,
    pub post_manually: bool,
    pub discussion_checkpoints_enabled: bool,
    pub encryption_key: &'a str,
    pub request_id: &'a str,
}

pub struct SubmitHomeworkResult {
    pub primary_sub_id: i64,
    pub all_sub_ids: Vec<i64>,
    pub primary_late: bool,
    pub primary_cached_due_date: Option<crate::civil_date::WideTime>,
}

/// BroadcastPolicies::SubmissionPolicy. The group save broadcasts only
/// for its original submitter. The remaining saves skip broadcasts.
fn dispatch_instructor_notice(
    course: &GradingCourseRow,
    assignment: &GradingAssignmentRow,
    before: &SubmissionFullRow,
    sub: &SubmissionFullRow,
    group: Option<i64>,
    now: NaiveDateTime,
) {
    use crate::module_events::{InstructorNotice, ModuleEvent};
    if course.workflow_state != "available" || !sub.has_submission() {
        return;
    }
    let submitted = sub.workflow_state == "submitted";
    let just_submitted = submitted && before.workflow_state != "submitted";
    let time_changed = before.submitted_at != sub.submitted_at;
    let new_quiz = assignment.external_tool_tag_has_quiz_lti;
    let again = if new_quiz {
        before.url.as_deref().is_some_and(|s| !s.is_empty()) && before.url != sub.url
    } else {
        before.submitted_at.is_some() && time_changed
    };
    let kind = if sub.late(now, None) {
        if !submitted || !(just_submitted || time_changed) || assignment.workflow_state == "deleted" {
            return;
        }
        group.map(InstructorNotice::GroupLate).unwrap_or(InstructorNotice::Late)
    } else if again && (submitted || new_quiz) {
        InstructorNotice::Resubmitted
    } else if just_submitted && (!new_quiz || before.workflow_state == "unsubmitted") {
        InstructorNotice::Submitted
    } else {
        return;
    };
    crate::module_events::push(ModuleEvent::InstructorNotice {
        kind,
        course_id: course.id,
        submission_id: sub.id,
        student_id: sub.user_id,
    });
}

/// Port of `AbstractAssignment#submit_homework(original_student, opts)`.
/// The checks [`submit_homework`] makes before it writes, for a caller that
/// writes something else first (a discussion entry) and must not fall back
/// after that write.
pub async fn submit_homework_precheck(
    pool: &PgPool,
    assignment_id: i64,
    _original_student_id: i64,
    _now: NaiveDateTime,
) -> Result<(), GradeError> {
    let Some(asg) = load_grading_assignment(pool, assignment_id).await? else {
        return Err(GradeError::NotFound);
    };
    if load_grading_course(pool, asg.context_id).await?.is_none() {
        return Err(GradeError::NotFound);
    }
    if load_assignment_submit_meta(pool, assignment_id).await?.is_none() {
        return Err(GradeError::NotFound);
    }
    Ok(())
}

/// AbstractAssignment#submit_homework sets EULA and webhook metadata
/// before Submission#prep_for_submitting_to_plagiarism. A group sends
/// only its primary copy, once per attempt.
fn prepare_plagiarism(
    sub: &mut SubmissionFullRow,
    before: &SubmissionFullRow,
    eula: Option<&str>,
    webhook: Option<&Yaml>,
    eligible: bool,
) -> bool {
    let mut entries = match sub.turnitin_data.as_deref().and_then(|s| yaml::decode(s).ok()) {
        Some(Yaml::Hash(entries) | Yaml::HashWithIndifferentAccess(entries)) => entries,
        _ => Vec::new(),
    };
    let original = entries.clone();
    let key = |s: &str| Yaml::Symbol(s.into());
    if let Some(eula) = eula.filter(|s| !s.trim().is_empty()) {
        entries.retain(|(k, _)| *k != key("eula_agreement_timestamp"));
        entries.push((key("eula_agreement_timestamp"), Yaml::Str(eula.into())));
    }
    entries.retain(|(k, _)| *k != key("webhook_info"));
    if let Some(info) = webhook {
        entries.push((key("webhook_info"), info.clone()));
    }
    let attempt = (before.attempt.unwrap_or(0) + i32::from(before.submitted_at != sub.submitted_at)).max(1);
    let previous = key("last_processed_attempt");
    let send = eligible && !entries.iter().any(|(k, v)| {
        *k == previous && matches!(v, Yaml::Int(n) if *n >= i64::from(attempt))
    });
    if send {
        entries.retain(|(k, _)| *k != previous);
        entries.push((previous, Yaml::Int(i64::from(attempt))));
    }
    if entries != original {
        sub.turnitin_data = (!entries.is_empty()).then(|| yaml::encode_ruby(&turnitin_yaml(Yaml::Hash(entries), 1)));
    }
    send
}

pub async fn submit_homework(
    pool: &PgPool,
    assignment_id: i64,
    original_student_id: i64,
    opts: &SubmitHomeworkOpts<'_>,
    now: NaiveDateTime,
) -> Result<SubmitHomeworkResult, GradeError> {
    submit_homework_with(pool, assignment_id, original_student_id, SubmitExtras::default(), opts, now).await
}

/// What `Mutations::CreateSubmission` adds to [`submit_homework`]'s opts.
#[derive(Clone, Copy, Default)]
pub struct SubmitExtras {
    /// `opts[:proxied_student]`: the user submitting for the student
    pub proxy_submitter: Option<i64>,
    /// opts carry a `resource_link_lookup_uuid` key (nil included), which
    /// `homework.attributes = opts` assigns before `attachment`
    pub resource_link_key: bool,
}

/// `submit_homework` with lti's opts key assigned with the other opts.
const SUBMIT_LEADING_LINK_KEY: &[&str] = &[
    "assignment_id", "user_id", "body", "url", "submission_type", "media_comment_id", "media_comment_type",
    "submitted_at", "attachment_ids", "late_policy_status", "seconds_late_override", "proxy_submitter_id",
    "grade_matches_current_submission", "resource_link_lookup_uuid", "attachment_id", "processed",
    "workflow_state", "group_id", "lti_user_id", "grade",
];

/// [`submit_homework`] with [`SubmitExtras`].
pub async fn submit_homework_with(
    pool: &PgPool,
    assignment_id: i64,
    original_student_id: i64,
    extras: SubmitExtras,
    opts: &SubmitHomeworkOpts<'_>,
    now: NaiveDateTime,
) -> Result<SubmitHomeworkResult, GradeError> {
    let proxy_submitter = extras.proxy_submitter;
    let Some(asg) = load_grading_assignment(pool, assignment_id).await? else {
        return Err(GradeError::NotFound);
    };
    let Some(course) = load_grading_course(pool, asg.context_id).await? else {
        return Err(GradeError::NotFound);
    };
    let Some(meta) = load_assignment_submit_meta(pool, assignment_id).await? else {
        return Err(GradeError::NotFound);
    };
    let webhook = if meta.has_tool_lookup {
        crate::turnitin_rows::webhook_info(pool, assignment_id, course.id, course.account_id).await?
    } else {
        None
    };
    let service = if matches!(opts.submission_type, Some("online_upload" | "online_text_entry")) {
        use crate::turnitin_rows::{self as tii, Service};
        match tii::service(pool, course.account_id).await? {
            Some(Service::Turnitin) if meta.turnitin_enabled => Some(Service::Turnitin),
            Some(Service::VeriCite) if tii::assignment_vericite_enabled(pool, assignment_id).await? => Some(Service::VeriCite),
            _ => None,
        }
    } else {
        None
    };

    // The HTTP action raises on a stale tab. Check again here before
    // writing in case the assignment changed since that lookup.
    if !meta.annotation_matches(opts) {
        return Err(GradeError::BadRequest("Invalid Attachment".into()));
    }

    // Validate & normalize URL if provided (mirrors `validates_as_url :url`).
    let normalized_url = match opts.url {
        Some(raw) => match validate_and_normalize_url(raw) {
            Ok(u) => Some(u),
            Err(()) => {
                return Err(GradeError::BadRequest("is not a valid URL".to_string()));
            }
        },
        None => None,
    };

    let (group_id, students) =
        group_students(pool, asg.context_id, asg.group_category_id, original_student_id).await?;
    require_module_actions()?;

    let gs = resolve_grading_standard_or_default(pool, &asg, &course, now).await?;
    let late_policy = load_late_policy(pool, course.id).await?;

    let submitted = match opts.submission_type {
        Some("online_text_entry") => opts.body.is_some_and(|b| !b.trim().is_empty()),
        Some("online_url") | Some("basic_lti_launch") => {
            normalized_url.as_deref().is_some_and(|u| !u.trim().is_empty())
        }
        Some("online_upload") => opts.attachment_ids.as_ref().is_some_and(|a| !a.is_empty()),
        _ => true,
    };
    let target_wf = if submitted { "submitted" } else { "unsubmitted" };
    let homework_submitted_at = opts.submitted_at.unwrap_or(now);
    let att_ids_csv = opts
        .attachment_ids
        .as_ref()
        .map(|a| a.iter().map(|id| id.to_string()).collect::<Vec<_>>().join(","));
    let clean_media_id = opts
        .media_comment_id
        .map(str::trim)
        .filter(|s| !s.is_empty());

    let mut lti_ids: HashMap<i64, String> = HashMap::with_capacity(students.len());
    for &uid in &students {
        let lid = opaque_user_lti_id(pool, uid, opts.encryption_key, now).await?;
        lti_ids.insert(uid, lid);
    }

    let mut submissions = Vec::with_capacity(students.len());
    for &uid in &students {
        let s = find_or_create_submission_full(
            pool,
            asg.context_id,
            asg.id,
            uid,
            asg.root_account_id,
            now,
        )
        .await?;
        submissions.push(s);
    }
    submissions.sort_by_key(|s| s.id);

    let mut primary_sub: Option<SubmissionFullRow> = None;
    let mut all_subs: Vec<SubmissionFullRow> = Vec::with_capacity(submissions.len());

    for mut sub in submissions {
        let before = sub.clone();
        let is_primary = sub.user_id == original_student_id;

        if sub.cached_due_date.is_none() && opts.effective_due_date.is_some() && is_primary {
            // Seed cached_due_date if newly created without SubmissionLifecycleManager
            { let mut scope = crate::shards::WriteScope::for_parent(pool, assignment_id).await?; let __r = sqlx::query("UPDATE submissions SET cached_due_date = $2 WHERE id = $1 AND cached_due_date IS NULL")
                .bind(sub.id)
                .bind(opts.effective_due_date)
                .execute(&mut *scope.tx)
                .await?; scope.tx.commit().await?; __r };
            sub.cached_due_date = opts.effective_due_date;
        }

        if opts.submission_type.is_some() {
            sub.body = None;
            sub.url = None;
            sub.submission_type = None;
            sub.media_comment_id = None;
            sub.media_comment_type = None;
            sub.submitted_at = None;
            sub.attachment_ids = None;
            sub.attachment_id = None;
            sub.late_policy_status = None;
            sub.seconds_late_override = None;
            sub.proxy_submitter_id = None;
        }
        if proxy_submitter.is_some() {
            sub.proxy_submitter_id = proxy_submitter;
        }

        sub.grade_matches_current_submission = Some(sub.score.is_none());
        // Without a submission type AGS assigns only submitted_at.
        // The previous submission's content remains on the record.
        if let Some(kind) = opts.submission_type {
            sub.submission_type = Some(kind.to_owned());
        }
        if opts.body.is_some() { sub.body = opts.body.map(str::to_string); }
        if opts.url.is_some() { sub.url = normalized_url.clone(); }
        sub.attachment_id = None;
        if opts.attachment_ids.is_some() { sub.attachment_ids = att_ids_csv.clone(); }
        if opts.media_comment_id.is_some() { sub.media_comment_id = clean_media_id.map(str::to_string); }
        if opts.media_comment_type.is_some() { sub.media_comment_type = opts.media_comment_type.map(str::to_string); }
        sub.processed = Some(false);
        sub.workflow_state = target_wf.to_string();
        sub.group_id = group_id;
        sub.submitted_at = Some(homework_submitted_at.into());
        sub.lti_user_id = lti_ids.get(&sub.user_id).cloned();
        sub.resource_link_lookup_uuid = opts.resource_link_lookup_uuid.map(str::to_string);
        if group_id.is_some() {
            sub.real_submitter_id = Some(original_student_id);
        }

        let eligible = service.filter(|_| group_id.is_none() || is_primary);
        let submit_to_service = prepare_plagiarism(
            &mut sub,
            &before,
            opts.eula_agreement_timestamp,
            webhook.as_ref(),
            eligible.is_some(),
        );

        let mut found_media = false;
        if let Some(mid) = clean_media_id {
            if let Some(mo) = crate::inbox_store::find_media_object_by_media_id(pool, mid).await? {
                found_media = true;
                sub.media_object_id = Some(mo.id);
                if opts.submission_type == Some("media_recording") && mo.attachment_id.is_some() {
                    sub.attachment_id = mo.attachment_id;
                }
            } else {
                sub.media_object_id = None;
            }
        }

        let save_opts = SaveOpts {
            skip_grade_calc: false,
            skip_grade_change_audit: false,
            stream_leading: None,
            regraded: false,
            audit_grade_changes: false,
            versioning: if opts.submission_type == Some("discussion_topic") {
                Versioning::Forced
            } else {
                Versioning::Explicit
            },
            graded_anonymously_set: false,
            post_manually: opts.post_manually,
            discussion_checkpoints_enabled: opts.discussion_checkpoints_enabled,
            ignore_unposted_anonymous: false,
            suspend_delete_submission_drafts: group_id.is_some(),
            request_id: opts.request_id,
            loaded_version_leading: Some(if opts.submission_type.is_none() && opts.body.is_none() && opts.url.is_none()
                && opts.attachment_ids.is_none() && opts.media_comment_id.is_none() && opts.media_comment_type.is_none()
            {
                &["assignment_id", "user_id", "grade_matches_current_submission", "submitted_at", "attachment_id",
                  "processed", "workflow_state", "group_id", "lti_user_id", "resource_link_lookup_uuid", "grade"]
            } else if extras.resource_link_key {
                SUBMIT_LEADING_LINK_KEY
            } else {
                SUBMIT_LEADING
            }),
            already_sent_to_stream: false,
            completes_quiz: false,
            posted_at_is_graded_at: false,
            suspend_assignment_callbacks: false,

            mode: GradingMode::Individual,
            assignment_changed: None,
        };
        save_submission_with_callbacks(
            pool,
            &course,
            &asg,
            &gs,
            late_policy.as_ref(),
            &before,
            &mut sub,
            &save_opts,
            now,
        )
        .await?;

        if let Some(service) = eligible.filter(|_| submit_to_service) {
            crate::module_events::push(crate::module_events::ModuleEvent::Plagiarism {
                submission_id: sub.id,
                service,
            });
        }
        if is_primary {
            dispatch_instructor_notice(&course, &asg, &before, &sub, group_id, now);
        }

        // `after_save :check_for_media_object`
        if let Some(mid) = clean_media_id {
            if !found_media && before.media_comment_id.as_deref() != Some(mid) {
                let mtype = opts.media_comment_type.unwrap_or("video");
                let _ = crate::inbox_store::create_media_object_for_user(
                    pool,
                    mid,
                    mtype,
                    sub.user_id,
                    asg.root_account_id,
                    now,
                )
                .await?;
            }
        }

        // Ensure `attachment_associations` rows exist for `opts.attachment_ids` and `sub.attachment_id`
        // (mirrors `Submission#after_save` attachment association tracking).
        let mut assoc_att_ids: Vec<i64> = opts.attachment_ids.clone().unwrap_or_default();
        if let Some(aid) = sub.attachment_id {
            if !assoc_att_ids.contains(&aid) {
                assoc_att_ids.push(aid);
            }
        }
        for aid in assoc_att_ids {
            let exists: bool = sqlx::query_scalar(
                "SELECT EXISTS (
                     SELECT 1 FROM attachment_associations
                     WHERE context_type = 'Submission' AND context_id = $1
                       AND attachment_id = $2 AND context_concern IS NULL
                 )",
            )
            .bind(sub.id)
            .bind(aid)
            .fetch_one(pool)
            .await?;
            if !exists {
                { let mut scope = crate::shards::WriteScope::for_parent(pool, assignment_id).await?; let __r = sqlx::query(
                    "INSERT INTO attachment_associations
                        (context_type, context_id, attachment_id, user_id, context_concern,
                         root_account_id, created_at, updated_at)
                     VALUES ('Submission', $1, $2, NULL, NULL, $3, $4, $4)",
                )
                .bind(sub.id)
                .bind(aid)
                .bind(sub.root_account_id)
                .bind(now)
                .execute(&mut *scope.tx)
                .await?; scope.tx.commit().await?; __r };
            }
        }

        // `student_annotation` draft annotation_context -> stamp submission_attempt
        if opts.submission_type == Some("student_annotation") && group_id.is_none() {
            if let Some(ann_att_id) = meta.annotatable_attachment_id {
                let draft_ctx_id: Option<i64> = sqlx::query_scalar(
                    "SELECT id FROM canvadocs_annotation_contexts
                     WHERE submission_id = $1 AND attachment_id = $2 AND submission_attempt IS NULL
                     ORDER BY id ASC LIMIT 1",
                )
                .bind(sub.id)
                .bind(ann_att_id)
                .fetch_optional(pool)
                .await?;
                let ctx_id = match draft_ctx_id {
                    Some(id) => id,
                    None => {
                        { let mut scope = crate::shards::WriteScope::for_parent(pool, assignment_id).await?; let __raw = sqlx::query_scalar(
                            "INSERT INTO canvadocs_annotation_contexts
                                (attachment_id, submission_id, root_account_id, launch_id,
                                 submission_attempt, created_at, updated_at)
                             VALUES ($1, $2, $3, $4, NULL, $5, $5)
                             RETURNING id",
                        )
                        .bind(ann_att_id)
                        .bind(sub.id)
                        .bind(asg.root_account_id)
                        .bind(generate_uuid_v4())
                        .bind(now)
                        .fetch_one(&mut *scope.tx)
                        .await?; let __r = scope.returned(__raw)?; scope.tx.commit().await?; __r }
                    }
                };
                { let mut scope = crate::shards::WriteScope::for_parent(pool, assignment_id).await?; let __r = sqlx::query(
                    "UPDATE canvadocs_annotation_contexts
                     SET submission_attempt = $2, updated_at = $3
                     WHERE id = $1",
                )
                .bind(ctx_id)
                .bind(sub.attempt)
                .bind(now)
                .execute(&mut *scope.tx)
                .await?; scope.tx.commit().await?; __r };
            }
        }

        if is_primary {
            primary_sub = Some(sub.clone());
        }
        all_subs.push(sub);
    }

    let primary = primary_sub.or_else(|| all_subs.first().cloned()).ok_or(GradeError::NotFound)?;

    // `AttachmentAssociation.copy_associations(primary_homework, homeworks.excluding(primary_homework))`
    if all_subs.len() > 1 {
        let other_ids: Vec<i64> = all_subs
            .iter()
            .filter(|s| s.id != primary.id)
            .map(|s| s.id)
            .collect();
        { let mut scope = crate::shards::WriteScope::for_parent(pool, assignment_id).await?; let __r = sqlx::query(
            "DELETE FROM attachment_associations
             WHERE context_type = 'Submission' AND context_id = ANY($1) AND context_concern IS NULL",
        )
        .bind(&other_ids)
        .execute(&mut *scope.tx)
        .await?; scope.tx.commit().await?; __r };

        let source_assocs: Vec<(Option<i64>, Option<i64>)> = sqlx::query_as(
            "SELECT attachment_id, user_id FROM attachment_associations
             WHERE context_type = 'Submission' AND context_id = $1 AND context_concern IS NULL",
        )
        .bind(primary.id)
        .fetch_all(pool)
        .await?;
        for (att_id, uid) in source_assocs {
            for s in all_subs.iter().filter(|s| s.id != primary.id) {
                { let mut scope = crate::shards::WriteScope::for_parent(pool, assignment_id).await?; let __r = sqlx::query(
                    "INSERT INTO attachment_associations
                        (context_type, context_id, attachment_id, user_id, context_concern,
                         root_account_id, created_at, updated_at)
                     VALUES ('Submission', $1, $2, $3, NULL, $4, $5, $5)",
                )
                .bind(s.id)
                .bind(att_id)
                .bind(uid)
                .bind(s.root_account_id)
                .bind(now)
                .execute(&mut *scope.tx)
                .await?; scope.tx.commit().await?; __r };
            }
        }
    }

    // `context_module_action(homework.student, homework.workflow_state.to_sym)`
    for s in &all_subs {
        crate::module_events::push(crate::module_events::ModuleEvent::Action {
            assignment_id: asg.id,
            user_id: s.user_id,
            action: s.workflow_state.clone(),
            points: None,
            students_only: false,
        });
    }

    // Optional initial comment (`homework.add_comment`)
    if let Some(raw_comment) = opts.comment {
        let trimmed_comment = raw_comment.trim();
        if !trimmed_comment.is_empty() {
            let author_name = sdb::find_active_user_short_name(pool, original_student_id).await?;
            let group_comment_id = if opts.group_comment && group_id.is_some() {
                Some(generate_uuid_v4())
            } else {
                None
            };
            for s in &all_subs {
                if !opts.group_comment && s.id != primary.id {
                    continue;
                }
                let cid = sdb::insert_submission_comment(
                    pool,
                    s.id,
                    asg.context_id,
                    asg.root_account_id,
                    original_student_id,
                    author_name.as_deref(),
                    trimmed_comment,
                    false,
                    asg.anonymous_peer_reviews,
                    now,
                )
                .await?;
                if let Some(ref gcid) = group_comment_id {
                    set_submission_comment_group_id(pool, cid, gcid).await?;
                }
                if s.attempt.is_some() {
                    sdb::set_submission_comment_attempt(pool, cid, s.attempt).await?;
                }
                sdb::refresh_submission_comments_count(pool, s.id).await?;
                if original_student_id != s.user_id {
                    let content_posted = if opts.post_manually {
                        s.posted_at.is_some()
                    } else {
                        true
                    };
                    sdb::participate_submission(
                        pool,
                        s.id,
                        asg.context_id,
                        s.user_id,
                        asg.root_account_id,
                        "comment",
                        "unread",
                        content_posted,
                        now,
                    )
                    .await?;
                }
            }
        }
    }

    // `touch_context`
    { let mut scope = crate::shards::WriteScope::for_parent(pool, assignment_id).await?; let __r = sqlx::query("UPDATE courses SET updated_at = $2 WHERE id = $1")
        .bind(course.id)
        .bind(now)
        .execute(&mut *scope.tx)
        .await?; scope.tx.commit().await?; __r };

    let primary_late = primary.late(now, None);
    let primary_cached_due_date = primary.cached_due_date;
    let all_sub_ids = all_subs.into_iter().map(|s| s.id).collect();
    Ok(SubmitHomeworkResult {
        primary_sub_id: primary.id,
        all_sub_ids,
        primary_late,
        primary_cached_due_date,
    })
}

// ---------------------------------------------------------------------------
// Unit tests
// ---------------------------------------------------------------------------

/// Update optional `attachment_ids`, `media_comment_id`, `media_comment_type`,
/// and `provisional_grade_id` on an inserted `submission_comments` row.
pub async fn update_submission_comment_extras(
    pool: &PgPool,
    comment_id: i64,
    attachment_ids: Option<&str>,
    media_comment_id: Option<&str>,
    media_comment_type: Option<&str>,
    provisional_grade_id: Option<i64>,
) -> Result<(), sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, comment_id).await?;
    sqlx::query(
        "UPDATE submission_comments
         SET attachment_ids = COALESCE($2, attachment_ids),
             media_comment_id = COALESCE($3, media_comment_id),
             media_comment_type = COALESCE($4, media_comment_type),
             provisional_grade_id = COALESCE($5, provisional_grade_id)
         WHERE id = $1",
    )
    .bind(scope.stored(comment_id)?)
    .bind(attachment_ids)
    .bind(media_comment_id)
    .bind(media_comment_type)
    .bind(scope.stored_opt(provisional_grade_id)?)
    .execute(&mut *scope.tx)
    .await?;
    scope.tx.commit().await?;
    Ok(())
}

/// Checks `Attachment#set_policy :attach_to_submission_comment` (`context_type == 'Assignment' && user_id == viewer`)
/// for all existing attachments matching `ids`, returning `(all_attachable, found_ids)`.
pub async fn check_comment_file_ids_attachable(
    pool: &PgPool,
    ids: &[i64],
    viewer_id: i64,
) -> Result<(bool, Vec<i64>), sqlx::Error> {
    if ids.is_empty() {
        return Ok((true, vec![]));
    }
    let rows: Vec<(i64, Option<String>, Option<i64>)> = sqlx::query_as(
        "SELECT id, context_type, user_id
         FROM attachments
         WHERE id = ANY($1)
         ORDER BY id ASC",
    )
    .bind(ids)
    .fetch_all(pool)
    .await?;
    let all_ok = rows
        .iter()
        .all(|(_, ct, uid)| ct.as_deref() == Some("Assignment") && *uid == Some(viewer_id));
    let found_ids = rows.into_iter().map(|(id, _, _)| id).collect();
    Ok((all_ok, found_ids))
}

/// `Progress#reset!` sets `completion = 0.0` (whereas `canvas_jobs::progress::create` leaves it NULL).
pub async fn set_progress_completion(
    conn: &mut sqlx::PgConnection,
    progress_id: i64,
    completion: f64,
) -> Result<(), sqlx::Error> {
    sqlx::query("UPDATE progresses SET completion = $2 WHERE id = $1")
        .bind(progress_id)
        .bind(completion)
        .execute(conn)
        .await?;
    Ok(())
}

/// Checks whether an `Assignment` row exists by id (`Assignment.find_by(id: ...)`).
pub async fn assignment_exists(pool: &PgPool, assignment_id: i64) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM assignments WHERE id = $1)")
        .bind(assignment_id)
        .fetch_one(pool)
        .await
}

/// `Account#limited_access_for_user?(user)` (given `allow_limited_access_for_students` is enabled on root account):
/// checks `account.workflow_state != 'deleted'`, `account.settings[:enable_limited_access_for_students]`,
/// and `user.active_student_enrollments_in_account?(account)`.
pub async fn account_limited_access_for_user(
    pool: &PgPool,
    account_id: i64,
    user_id: i64,
) -> Result<bool, sqlx::Error> {
    let row: Option<(String, Option<String>)> = sqlx::query_as(
        "SELECT workflow_state, settings FROM accounts WHERE id = $1",
    )
    .bind(account_id)
    .fetch_optional(pool)
    .await?;
    let Some((workflow_state, settings_raw)) = row else {
        return Ok(false);
    };
    if workflow_state == "deleted" {
        return Ok(false);
    }
    let enabled = settings_raw
        .as_deref()
        .and_then(|s| canvas_core::yaml::decode(s).ok())
        .and_then(|v| match v {
            canvas_core::yaml::Value::Hash(entries) => entries.into_iter().find_map(|(k, val)| {
                let key_matches = matches!(
                    k,
                    canvas_core::yaml::Value::Symbol(ref s) | canvas_core::yaml::Value::Str(ref s)
                        if s == "enable_limited_access_for_students"
                );
                if key_matches {
                    Some(match val {
                        canvas_core::yaml::Value::Bool(b) => b,
                        canvas_core::yaml::Value::Nil => false,
                        _ => true,
                    })
                } else {
                    None
                }
            }),
            _ => None,
        })
        .unwrap_or(false);
    if !enabled {
        return Ok(false);
    }
    sqlx::query_scalar(
        "SELECT EXISTS (
             SELECT 1
             FROM enrollments e
             JOIN courses c ON c.id = e.course_id
             WHERE e.user_id = $1
               AND e.type = 'StudentEnrollment'
               AND e.workflow_state = 'active'
               AND c.account_id = $2
         )",
    )
    .bind(user_id)
    .bind(account_id)
    .fetch_one(pool)
    .await
}

// ---------------------------------------------------------------------------
// `Submission#update_quiz_submission` -> `Quizzes::QuizSubmission#set_final_score`
// ---------------------------------------------------------------------------

/// Submission#update_quiz_submission runs in the submission transaction.
/// If the linked row is missing, or set_final_score cannot subtract the old
/// fudge points, Rails rolls the submission and audit rows back together.
async fn check_quiz_score(
    pool: &PgPool,
    sub: &SubmissionFullRow,
    entered_score: Option<f64>,
) -> Result<bool, GradeError> {
    let Some(id) = sub.quiz_submission_id else { return Ok(false) };
    let quiz_sub = crate::quizzes_store::find_quiz_submission(pool, None, id, false)
        .await?
        .ok_or(GradeError::NilMethod("kept_score"))?;
    if entered_score.is_none() || entered_score == quiz_sub.kept_score {
        return Ok(false);
    }
    let versions = crate::quizzes_store::quiz_submission_versions_raw(pool, id).await?;
    if let Some((_, raw)) = versions.last()
        && let Ok(doc) = yaml::decode(raw)
        && doc.get("score").and_then(|v| v.as_f64()).is_none()
    {
        return Err(GradeError::NilMethod("-"));
    }
    Ok(!versions.is_empty() && quiz_sub.workflow_state == "pending_review" && quiz_sub.submission_id == Some(sub.id))
}

/// The module-action collector performs quiz saves so it can use the
/// shared HTML sanitizer and evaluate the quiz's module tags.
fn sync_quiz_submission_score(sub: &SubmissionFullRow) {
    if let Some(qsid) = sub.quiz_submission_id {
        crate::module_events::push(crate::module_events::ModuleEvent::QuizScore {
            qsid,
            submission_id: sub.id,
            assignment_id: sub.assignment_id,
            score: sub.score,
            entered_score: sub.score.map(|s| s + sub.points_deducted.unwrap_or(0.0)),
            graded: sub.workflow_state == "graded",
        });
    }
}

/// Quizzes::QuizSubmission#set_final_score reloads an unfinished attempt
/// before saving, retaining its current score, fudge and manually_scored.
#[allow(clippy::too_many_arguments)]
pub async fn save_quiz_final_score(
    pool: &PgPool,
    qs: &crate::quizzes_store::QuizSubmissionRow,
    sub_id: i64,
    already_graded: bool,
    final_score: f64,
    new_fudge: f64,
    manually_scored: bool,
    cleaned: Option<&str>,
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, sub_id).await?;
    let completing = qs.workflow_state == "pending_review";
    let completed = qs.is_completed();
    let qs_id = qs.id;
    sqlx::query(
        "UPDATE quiz_submissions
         SET score = CASE WHEN $7 THEN $2 ELSE score END,
             fudge_points = CASE WHEN $7 THEN $3 ELSE fudge_points END,
             manually_scored = CASE WHEN $7 THEN $4 ELSE manually_scored END, kept_score = $2,
             submission_data = COALESCE($8, submission_data),
             workflow_state = CASE WHEN $5 THEN 'complete' ELSE workflow_state END,
             has_seen_results = CASE WHEN $5 THEN FALSE ELSE has_seen_results END,
             updated_at = $6
         WHERE id = $1",
    )
    .bind(qs_id)
    .bind(final_score)
    .bind(new_fudge)
    .bind(manually_scored)
    .bind(completing)
    .bind(now)
    .bind(completed)
    .bind(cleaned)
    .execute(&mut *scope.tx)
    .await?;
    // `delete_ignores` (completed)
    if let Some(uid) = qs.user_id.filter(|_| completed) {
        sqlx::query(
            "DELETE FROM ignores
             WHERE asset_type = 'Quizzes::Quiz' AND asset_id = $1 AND user_id = $2 AND purpose = 'submitting'",
        )
        .bind(scope.stored(qs.quiz_id)?)
        .bind(uid)
        .execute(&mut *scope.tx)
        .await?;
    }
    // `grade_submission!` when just completed
    if completing && !already_graded {
        sqlx::query("UPDATE submissions SET workflow_state = 'graded', updated_at = $2 WHERE id = $1")
            .bind(scope.stored(sub_id)?)
            .bind(now)
            .execute(&mut *scope.tx)
            .await?;
    }
    scope.tx.commit().await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_default_letter_grade_b_out_of_15() {
        let gs = GradingStandardData::default_scheme();
        let (grade, score) =
            compute_grade_and_score(Some("B"), None, Some(15.0), "letter_grade", &gs, false);
        assert_eq!(grade.as_deref(), Some("B"));
        assert!((score.unwrap() - 12.9).abs() < 1e-9);
    }

    #[test]
    fn test_numeric_scheme_prefer_points_over_scheme() {
        let gs = GradingStandardData {
            ordered_scheme: vec![
                ("5".into(), 900_000),
                ("4".into(), 700_000),
                ("3".into(), 500_000),
                ("Revision required/Komplettering".into(), 250_000),
                ("U".into(), 0),
            ],
            points_based: false,
            scaling_factor: 1.0,
        };
        // prefer_points_over_scheme = true -> 5 points out of 15 = 33.33% -> Revision required
        let (g1, s1) =
            compute_grade_and_score(Some("5"), None, Some(15.0), "letter_grade", &gs, true);
        assert_eq!(g1.as_deref(), Some("Revision required/Komplettering"));
        assert!((s1.unwrap() - 5.0).abs() < 1e-9);

        // prefer_points_over_scheme = false -> "5" matches top scheme key -> 100% -> 15.0
        let (g2, s2) =
            compute_grade_and_score(Some("5"), None, Some(15.0), "letter_grade", &gs, false);
        assert_eq!(g2.as_deref(), Some("5"));
        assert!((s2.unwrap() - 15.0).abs() < 1e-9);

        // "9" does not match any scheme key -> 9 points out of 15 = 60% -> "3"
        let (g3, s3) =
            compute_grade_and_score(Some("9"), None, Some(15.0), "letter_grade", &gs, false);
        assert_eq!(g3.as_deref(), Some("3"));
        assert!((s3.unwrap() - 9.0).abs() < 1e-9);
    }

    #[test]
    fn test_percent_and_pass_fail() {
        let gs = GradingStandardData::default_scheme();
        let (g, s) = compute_grade_and_score(Some("85%"), None, Some(20.0), "percent", &gs, false);
        assert_eq!(g.as_deref(), Some("85%"));
        assert!((s.unwrap() - 17.0).abs() < 1e-9);

        let (g2, s2) =
            compute_grade_and_score(Some("complete"), None, Some(10.0), "pass_fail", &gs, false);
        assert_eq!(g2.as_deref(), Some("complete"));
        assert!((s2.unwrap() - 10.0).abs() < 1e-9);

        let (g3, s3) =
            compute_grade_and_score(Some("5"), None, Some(10.0), "pass_fail", &gs, false);
        assert_eq!(g3.as_deref(), Some("5")); // infer_values clears grade when score is None
        assert!(s3.is_none());

        let (g4, s4) =
            compute_grade_and_score(Some("0"), None, Some(10.0), "pass_fail", &gs, false);
        assert_eq!(g4.as_deref(), Some("incomplete"));
        assert_eq!(s4, Some(0.0));
    }

    #[test]
    fn test_points_rounding() {
        let gs = GradingStandardData::default_scheme();
        let (g, s) = compute_grade_and_score(Some("8"), None, Some(10.0), "points", &gs, false);
        assert_eq!(g.as_deref(), Some("8"));
        assert_eq!(s, Some(8.0));

        let (g2, s2) =
            compute_grade_and_score(Some("7.5"), None, Some(10.0), "points", &gs, false);
        assert_eq!(g2.as_deref(), Some("7.5"));
        assert_eq!(s2, Some(7.5));
    }

    #[test]
    fn test_clear_grade() {
        let gs = GradingStandardData::default_scheme();
        let (g, s) = compute_grade_and_score(Some(""), None, Some(10.0), "points", &gs, false);
        assert!(g.is_none());
        assert!(s.is_none());
    }

    #[test]
    fn test_validate_and_normalize_url() {
        assert_eq!(
            validate_and_normalize_url("www.example.com/a/b?q=1").unwrap(),
            "http://www.example.com/a/b?q=1"
        );
        assert_eq!(
            validate_and_normalize_url("https://example.com/path").unwrap(),
            "https://example.com/path"
        );
        assert_eq!(
            validate_and_normalize_url("  example.com:8080/x ").unwrap(),
            "http://example.com:8080/x"
        );
        assert!(validate_and_normalize_url("ftp://example.com/file").is_err());
        assert!(validate_and_normalize_url("javascript:alert(1)").is_err());
        assert!(validate_and_normalize_url("").is_err());
        assert!(validate_and_normalize_url("http://").is_err());
    }
}

/// An assignment named by `attachment[asset_string]` in `files#create_pending`.
#[derive(Debug, Clone, sqlx::FromRow)]
pub struct PendingAssetAssignment {
    pub id: i64,
    pub context_id: i64,
    pub context_type: String,
    pub submission_types: Option<String>,
    pub group_category_id: Option<i64>,
    pub root_account_id: i64,
    /// `discussion_topic.id` when this is a graded discussion
    pub topic_id: Option<i64>,
}

/// `Assignment.find_by(id:)` for `Context.find_asset_by_asset_string` (no state filter, like Rails).
pub async fn pending_asset_assignment(
    pool: &PgPool,
    id: i64,
) -> Result<Option<PendingAssetAssignment>, sqlx::Error> {
    sqlx::query_as(
        "SELECT a.id, a.context_id, a.context_type, a.submission_types, a.group_category_id,
                a.root_account_id,
                (SELECT t.id FROM discussion_topics t
                  WHERE t.assignment_id = a.id ORDER BY t.id LIMIT 1) AS topic_id
         FROM assignments a WHERE a.id = $1",
    )
    .bind(id)
    .fetch_optional(pool)
    .await
}

/// `ContentParticipationCount.potential_submissions_by_type(course, user)`:
/// (with grades, with comments, with assessments), each as Rails plucks them.
async fn potential_submissions_by_type(
    pool: &PgPool,
    course_id: i64,
    user_id: i64,
) -> Result<[Vec<i64>; 3], sqlx::Error> {
    let base = "FROM submissions s
         JOIN assignments a ON a.id = s.assignment_id
         JOIN post_policies pp ON pp.assignment_id = a.id
         WHERE s.workflow_state <> 'deleted' AND s.user_id = $1
           AND a.context_type = 'Course' AND a.context_id = $2
           AND a.workflow_state NOT IN ('deleted', 'unpublished')
           AND a.submission_types <> 'not_graded'
           AND (s.posted_at IS NOT NULL OR pp.post_manually IS FALSE)";
    let grades = format!("SELECT s.id {base} AND s.workflow_state = 'graded' AND s.score IS NOT NULL");
    let comments = format!(
        "SELECT s.id FROM submissions s
         JOIN submission_comments sc ON sc.submission_id = s.id
         JOIN assignments a ON a.id = s.assignment_id
         JOIN post_policies pp ON pp.assignment_id = a.id
         {} AND (sc.hidden IS NULL OR NOT sc.hidden) AND NOT sc.draft
           AND sc.provisional_grade_id IS NULL AND sc.author_id <> $1",
        base.split_once("WHERE").map(|(_, w)| format!("WHERE{w}")).unwrap_or_default()
    );
    let assessments = format!(
        "SELECT s.id FROM submissions s
         JOIN rubric_assessments ra ON ra.artifact_type = 'Submission' AND ra.artifact_id = s.id
         JOIN assignments a ON a.id = s.assignment_id
         JOIN post_policies pp ON pp.assignment_id = a.id
         {} AND ra.data IS NOT NULL",
        base.split_once("WHERE").map(|(_, w)| format!("WHERE{w}")).unwrap_or_default()
    );
    let mut out: [Vec<i64>; 3] = Default::default();
    for (i, sql) in [grades, comments, assessments].iter().enumerate() {
        out[i] = sqlx::query_scalar(sql).bind(user_id).bind(course_id).fetch_all(pool).await?;
    }
    Ok(out)
}

/// `SubmissionsApiController#submissions_clear_unread` after authorization:
/// `ContentParticipation.add_missing_content_participation_items` then
/// `mark_all_as_read_for_user`. `Ok(false)` when the user has no
/// `ContentParticipationCount` row for the course (Rails raises on `nil`).
// write-safety: marks participations read; Rails' rerun finds them read
pub async fn clear_unread_submissions(
    pool: &PgPool,
    course_id: i64,
    user_id: i64,
    now: NaiveDateTime,
) -> Result<bool, sqlx::Error> {
    let [grades, comments, assessments] = potential_submissions_by_type(pool, course_id, user_id).await?;
    let mut all: Vec<i64> = grades.iter().chain(&comments).chain(&assessments).copied().collect();
    all.sort_unstable();
    all.dedup();
    let existing: Vec<(String, i64)> = sqlx::query_as(
        "SELECT content_item, content_id FROM content_participations
         WHERE user_id = $1 AND content_type = 'Submission' AND content_id = ANY($2)",
    )
    .bind(user_id)
    .bind(&all)
    .fetch_all(pool)
    .await?;
    let has = |item: &str, id: i64| existing.iter().any(|(i, c)| i == item && *c == id);
    let mut rows: Vec<(i64, &str)> = Vec::new();
    for (list, item) in [(&grades, "grade"), (&comments, "comment"), (&assessments, "rubric")] {
        // `subs - existing` keeps duplicates from the joins, as Ruby's Array#- does
        rows.extend(list.iter().filter(|&&id| !has(item, id)).map(|&id| (id, item)));
    }
    for (content_id, item) in rows {
        // `insert_all`: no callbacks, so no root_account_id; duplicates are skipped by the unique index
        sqlx::query(
            "INSERT INTO content_participations
                (content_type, content_id, user_id, workflow_state, content_item, created_at, updated_at)
             VALUES ('Submission', $1, $2, 'read', $3, $4, $4)
             ON CONFLICT DO NOTHING",
        )
        .bind(content_id)
        .bind(user_id)
        .bind(item)
        .bind(now)
        .execute(pool)
        .await?;
    }

    // `mark_all_as_read_for_user(user, course.submissions.where(user:), course)`: update_all
    sqlx::query(
        "UPDATE content_participations SET workflow_state = 'read'
         WHERE user_id = $1 AND content_type = 'Submission' AND workflow_state = 'unread'
           AND content_id IN (SELECT id FROM submissions WHERE user_id = $1 AND course_id = $2)",
    )
    .bind(user_id)
    .bind(course_id)
    .execute(pool)
    .await?;

    let count_row: Option<(i64, Option<i32>)> = sqlx::query_as(
        "SELECT id, unread_count FROM content_participation_counts
         WHERE user_id = $1 AND context_type = 'Course' AND context_id = $2
         ORDER BY id LIMIT 1",
    )
    .bind(user_id)
    .bind(course_id)
    .fetch_optional(pool)
    .await?;
    let Some((count_id, unread)) = count_row else {
        return Ok(false);
    };

    let fresh = crate::submissions_rows::compute_unread_submission_count(pool, course_id, user_id).await?;
    if Some(fresh) != unread {
        sqlx::query("UPDATE content_participation_counts SET unread_count = $2, updated_at = $3 WHERE id = $1")
            .bind(count_id)
            .bind(fresh)
            .bind(now)
            .execute(pool)
            .await?;
    }
    Ok(true)
}

/// `User.find(id)` (any workflow state).
pub async fn user_exists(pool: &PgPool, user_id: i64) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM users WHERE id = $1)")
        .bind(user_id)
        .fetch_one(pool)
        .await
}

/// `Lti::IMS::ScoresController#score_submission` when `preserve_score?`,
/// `reset_score?`, or `prioritize_non_tool_grade? && submission_has_score?`:
/// finds or creates the submission and, when `clear_score` is true, runs
/// `submission.update(score: nil)`.
#[allow(clippy::too_many_arguments)]
pub async fn ags_reset_or_save_submission(
    pool: &PgPool,
    assignment_id: i64,
    user_id: i64,
    clear_score: bool,
    post_manually: bool,
    discussion_checkpoints_enabled: bool,
    request_id: &str,
    now: NaiveDateTime,
) -> Result<i64, GradeError> {
    let Some(asg) = load_grading_assignment(pool, assignment_id).await? else {
        return Err(GradeError::NotFound);
    };
    let Some(course) = load_grading_course(pool, asg.context_id).await? else {
        return Err(GradeError::NotFound);
    };
    let mut sub = find_or_create_submission_full(
        pool,
        asg.context_id,
        asg.id,
        user_id,
        asg.root_account_id,
        now,
    )
    .await?;
    if clear_score {
        let before = sub.clone();
        let gs = resolve_grading_standard_or_default(pool, &asg, &course, now).await?;
        let late_policy = load_late_policy(pool, course.id).await?;
        sub.score = None;
        let save_opts = SaveOpts {
            skip_grade_calc: false,
            skip_grade_change_audit: false,
            stream_leading: None,
            regraded: false,
            audit_grade_changes: false,
            versioning: Versioning::Save,
            graded_anonymously_set: false,
            post_manually,
            discussion_checkpoints_enabled,
            ignore_unposted_anonymous: false,
            suspend_delete_submission_drafts: false,
            request_id,
            loaded_version_leading: Some(&["assignment_id", "score", "workflow_state", "grade"]),
            already_sent_to_stream: false,
            completes_quiz: false,
            posted_at_is_graded_at: false,
            suspend_assignment_callbacks: false,

            mode: GradingMode::Individual,
            assignment_changed: None,
        };
        save_submission_with_callbacks(
            pool,
            &course,
            &asg,
            &gs,
            late_policy.as_ref(),
            &before,
            &mut sub,
            &save_opts,
            now,
        )
        .await?;
    }
    Ok(sub.id)
}

/// `Lti::IMS::ScoresController#update_or_create_result`'s trailing
/// `submission&.save!` after `Lti::Result` is written (so `infer_review_needed?`
/// can set `workflow_state = 'pending_review'`).
#[allow(clippy::too_many_arguments)]
pub async fn ags_resave_submission(
    pool: &PgPool,
    assignment_id: i64,
    user_id: i64,
    post_manually: bool,
    discussion_checkpoints_enabled: bool,
    loaded_version_leading: Option<&[&str]>,
    already_sent_to_stream: bool,
    request_id: &str,
    now: NaiveDateTime,
) -> Result<(), GradeError> {
    let Some(asg) = load_grading_assignment(pool, assignment_id).await? else {
        return Ok(());
    };
    let Some(course) = load_grading_course(pool, asg.context_id).await? else {
        return Ok(());
    };
    let Some(mut sub) = load_submission_any_state(pool, assignment_id, user_id).await? else {
        return Ok(());
    };
    let before = sub.clone();
    let gs = resolve_grading_standard_or_default(pool, &asg, &course, now).await?;
    let late_policy = load_late_policy(pool, course.id).await?;
    let save_opts = SaveOpts {
        skip_grade_calc: false,
        skip_grade_change_audit: false,
        stream_leading: None,
        regraded: false,
        audit_grade_changes: false,
        versioning: Versioning::Save,
        graded_anonymously_set: false,
        post_manually,
        discussion_checkpoints_enabled,
        ignore_unposted_anonymous: false,
        suspend_delete_submission_drafts: false,
        request_id,
        loaded_version_leading,
        already_sent_to_stream,
        completes_quiz: false,
        posted_at_is_graded_at: false,
        suspend_assignment_callbacks: false,

        mode: GradingMode::Individual,
        assignment_changed: None,
    };
    save_submission_with_callbacks(
        pool,
        &course,
        &asg,
        &gs,
        late_policy.as_ref(),
        &before,
        &mut sub,
        &save_opts,
        now,
    )
    .await?;
    Ok(())
}

/// `LatePolicyApplicator.for_course(course, assignment_ids)` (inline execution).
pub async fn late_policy_applicator_for_course(
    pool: &PgPool,
    course_id: i64,
    assignment_ids: &[i64],
    now: NaiveDateTime,
) -> Result<(), GradeError> {
    late_policy_applicator(pool, course_id, assignment_ids, true, None, now).await
}

/// A delayed LatePolicyApplicator already carries the assignment list.
/// The course publication guard belongs to for_course, outside process.
pub async fn process_late_policy(
    pool: &PgPool, course_id: i64, ids: &[i64], now: NaiveDateTime,
) -> Result<(), GradeError> {
    if ids.is_empty() {
        return Ok(());
    }
    late_policy_applicator(pool, course_id, ids, false, None, now).await
}

/// `LatePolicyApplicator.for_assignment(assignment)` (inline execution): a
/// published assignment with points and no sub-assignments, in any course state.
pub async fn late_policy_applicator_for_assignment(
    pool: &PgPool,
    course_id: i64,
    assignment_id: i64,
    now: NaiveDateTime,
) -> Result<(), GradeError> {
    apply_assignment_policy(pool, course_id, assignment_id, None, now).await
}

/// The API's post-create recompute runs outside the assignment save. Its
/// submission saves send the stream item, run the assignment callbacks,
/// and attribute grade-change events to the current request.
pub async fn late_policy_after_assignment_create(
    pool: &PgPool,
    course_id: i64,
    assignment_id: i64,
    request_id: &str,
    now: NaiveDateTime,
) -> Result<(), GradeError> {
    apply_assignment_policy(pool, course_id, assignment_id, Some(request_id), now).await
}

async fn apply_assignment_policy(
    pool: &PgPool,
    course_id: i64,
    assignment_id: i64,
    create_request: Option<&str>,
    now: NaiveDateTime,
) -> Result<(), GradeError> {
    let eligible: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM assignments \
         WHERE id = $1 AND context_type = 'Course' AND context_id = $2 \
           AND workflow_state = 'published' AND COALESCE(has_sub_assignments, FALSE) = FALSE \
           AND points_possible > 0)",
    )
    .bind(assignment_id)
    .bind(course_id)
    .fetch_one(pool)
    .await?;
    if !eligible {
        return Ok(());
    }
    late_policy_applicator(pool, course_id, &[assignment_id], false, create_request, now).await
}

async fn late_policy_applicator(
    pool: &PgPool,
    course_id: i64,
    assignment_ids: &[i64],
    require_published_course: bool,
    create_request: Option<&str>,
    now: NaiveDateTime,
) -> Result<(), GradeError> {
    let Some(course) = load_grading_course(pool, course_id).await? else {
        return Ok(());
    };
    if require_published_course && !matches!(course.workflow_state.as_str(), "available" | "completed") {
        return Ok(());
    }
    let Some(lp) = load_late_policy(pool, course_id).await? else {
        return Ok(());
    };
    if !lp.missing_submission_deduction_enabled && !lp.late_submission_deduction_enabled {
        return Ok(());
    }
    let asg_ids: Vec<i64> = if assignment_ids.is_empty() {
        sqlx::query_scalar(
            "SELECT id FROM assignments \
             WHERE context_type = 'Course' AND context_id = $1 \
               AND workflow_state = 'published' AND COALESCE(has_sub_assignments, FALSE) = FALSE \
             ORDER BY id",
        )
        .bind(course_id)
        .fetch_all(pool)
        .await?
    } else {
        sqlx::query_scalar(
            "SELECT id FROM assignments \
             WHERE context_type = 'Course' AND context_id = $1 \
               AND id = ANY($2) \
               AND workflow_state = 'published' AND COALESCE(has_sub_assignments, FALSE) = FALSE \
             ORDER BY id",
        )
        .bind(course_id)
        .bind(assignment_ids)
        .fetch_all(pool)
        .await?
    };
    if asg_ids.is_empty() {
        return Ok(());
    }
    let student_ids: Vec<i64> = sqlx::query_scalar(
        "SELECT DISTINCT user_id FROM enrollments \
         WHERE course_id = $1 \
           AND type IN ('StudentEnrollment', 'StudentViewEnrollment') \
           AND workflow_state IN ('active', 'completed', 'inactive')",
    )
    .bind(course_id)
    .fetch_all(pool)
    .await?;
    if student_ids.is_empty() {
        return Ok(());
    }
    let mut changed_users: Vec<i64> = Vec::new();
    for aid in asg_ids {
        let Some(asg) = load_grading_assignment(pool, aid).await? else {
            continue;
        };
        let gs = resolve_grading_standard_or_default(pool, &asg, &course, now).await?;
        let post_manually = sqlx::query_scalar::<_, Option<bool>>(
            "SELECT post_manually FROM post_policies \
             WHERE assignment_id = $1 ORDER BY id LIMIT 1",
        )
        .bind(aid)
        .fetch_optional(pool)
        .await?
        .flatten()
        .unwrap_or(false);
        let sub_ids: Vec<i64> = sqlx::query_scalar(
            "SELECT s.id FROM submissions s \
             LEFT JOIN grading_periods gp ON gp.id = s.grading_period_id \
             WHERE s.assignment_id = $1 AND s.user_id = ANY($2) \
               AND (gp.close_date IS NULL OR gp.close_date >= $3) \
             ORDER BY s.id",
        )
        .bind(aid)
        .bind(&student_ids)
        .bind(now)
        .fetch_all(pool)
        .await?;
        for sid in sub_ids {
            let Some(before) = load_submission_by_id(pool, sid).await? else {
                continue;
            };
            let is_late = before.late(now, None);
            let is_missing = before.missing(&asg, now, None);
            let relevant = (lp.late_submission_deduction_enabled
                && ((is_late && before.score.is_some())
                    || (!is_late && before.points_deducted.unwrap_or(0.0) > 0.0)))
                || (lp.missing_submission_deduction_enabled
                    && is_missing
                    && before.score.is_none()
                    && before.grade.is_none());
            if !relevant {
                continue;
            }
            let mut sub = before.clone();
            if is_missing {
                if sub.points_deducted.is_some() {
                    sub.score = sub.entered_score();
                    sub.points_deducted = None;
                }
                if lp.missing_submission_deduction_enabled {
                    if sub.score.is_none() {
                        sub.grade_matches_current_submission = Some(true);
                        sub.score = Some(late_policy_points_for_missing(
                            lp.missing_submission_deduction,
                            asg.points_possible.unwrap_or(0.0),
                            asg.grading_type_str(),
                        ));
                        sub.workflow_state = "graded".to_string();
                    }
                    if !post_manually && sub.posted_at.is_none() {
                        sub.posted_at = Some(now.into());
                    }
                }
            } else {
                let raw_score = sub.entered_score();
                let deducted = if lp.late_submission_deduction_enabled && is_late {
                    ruby_round(
                        late_policy_points_deducted(
                            lp.late_submission_deduction_enabled,
                            lp.late_submission_deduction,
                            &lp.late_submission_interval,
                            lp.late_submission_minimum_percent_enabled,
                            lp.late_submission_minimum_percent,
                            raw_score,
                            asg.points_possible.unwrap_or(0.0),
                            sub.seconds_late(now, None) as f64,
                            asg.grading_type_str(),
                        ),
                        2,
                    )
                } else {
                    0.0
                };
                sub.score = raw_score.map(|rs| if deducted > rs { rs.min(0.0) } else { rs - deducted });
                sub.points_deducted = if is_late { Some(deducted) } else { None };
            }
            let changed = sub.score != before.score
                || sub.points_deducted != before.points_deducted
                || sub.workflow_state != before.workflow_state
                || sub.posted_at != before.posted_at;
            if !changed {
                continue;
            }
            // A quiz date change runs the applicator on loaded submissions.
            // The save retains the fields already read and broadcasts the grade.
            let quiz = asg.submission_types.as_deref() == Some("online_quiz");
            let opts = SaveOpts {
                skip_grade_calc: false,
                skip_grade_change_audit: false,
                stream_leading: None,
                regraded: false,
                audit_grade_changes: false,
                versioning: Versioning::Save,
                graded_anonymously_set: false,
                post_manually,
                discussion_checkpoints_enabled: false,
                ignore_unposted_anonymous: false,
                suspend_delete_submission_drafts: false,
                request_id: create_request.unwrap_or_default(),
                loaded_version_leading: if create_request.is_some() {
                    Some(&[
                        "assignment_id",
                        "points_deducted",
                        "late_policy_status",
                        "grade_matches_current_submission",
                        "score",
                        "workflow_state",
                        "posted_at",
                    ][..])
                } else {
                    quiz.then_some(if is_missing {
                        &["assignment_id", "points_deducted", "late_policy_status", "grade_matches_current_submission", "score", "workflow_state", "posted_at"][..]
                    } else {
                        &["assignment_id", "points_deducted", "late_policy_status", "score"][..]
                    })
                },
                completes_quiz: false,
                posted_at_is_graded_at: false,
                already_sent_to_stream: create_request.is_none() && !quiz,
                suspend_assignment_callbacks: create_request.is_none() && !quiz,

                mode: GradingMode::Individual,
                assignment_changed: None,
            };
            save_submission_with_callbacks(
                pool,
                &course,
                &asg,
                &gs,
                Some(&lp),
                &before,
                &mut sub,
                &opts,
                now,
            )
            .await?;
            changed_users.push(sub.user_id);
        }
    }
    if !changed_users.is_empty() {
        changed_users.sort_unstable();
        changed_users.dedup();
        crate::grade_calculator::recompute_final_score(
            pool,
            &changed_users,
            course_id,
            now,
            crate::grade_calculator::RecomputeOptions::default(),
        )
        .await?;
    }
    Ok(())
}

pub use refresh_current_submission_version as refresh_plagiarism_version;

/// Metadata saves replace the current attempt's version.
pub async fn refresh_current_submission_version(pool: &PgPool, id: i64, lead: &[&str]) -> Result<(), sqlx::Error> {
    let Some(sub) = load_submission_by_id(pool, id).await? else { return Ok(()) };
    let number = max_submission_version_number(pool, id).await?;
    if number > 0 {
        update_current_submission_version(pool, &sub, sub.to_loaded_version_yaml(lead), number).await?;
    }
    Ok(())
}
