//! Shared port of Rails' `GradeCalculator` (`lib/grade_calculator.rb`) and
//! `LatePolicy` point deduction math (`app/models/late_policy.rb`).
//!
//! Writes identical rows to `public.scores` and `public.score_metadata` for
//! course scores, grading period scores (weighted and unweighted), and
//! assignment group scores, including posted and unposted (`ignore_muted: false`)
//! branches, drop rules (`drop_lowest`, `drop_highest`, `never_drop`,
//! zero-point assignments), excused submissions, `omit_from_final_grade`,
//! differentiated assignment visibility (`EffectiveDueDates`), and late policy
//! deductions.

use std::collections::{HashMap, HashSet};

use canvas_core::yaml::{self, Value as Yaml};
use chrono::NaiveDateTime;
use sqlx::{FromRow, PgPool};

// ---------------------------------------------------------------------------
// Rounding & LatePolicy math
// ---------------------------------------------------------------------------

/// Ruby `Float#round(digits)` (`round_half_up`).
pub fn ruby_round(x: f64, digits: i32) -> f64 {
    if !x.is_finite() {
        return x;
    }
    let s = 10f64.powi(digits);
    let xs = x * s;
    let mut f = xs.round();
    if x > 0.0 {
        if (f + 0.5) / s <= x {
            f += 1.0;
        }
    } else if x < 0.0 && (f - 0.5) / s >= x {
        f -= 1.0;
    }
    let res = f / s;
    if res == 0.0 { 0.0 } else { res }
}

/// Ruby `Float#to_d` summation: `to_d` keeps a float's shortest decimal
/// representation exactly, and `BigDecimal` sums it without drift. Fixed
/// point at `10^20` (`i128`) holds every Canvas score exactly.
const DEC_DIGITS: usize = 20;

pub(crate) fn f64_to_dec(v: f64) -> i128 {
    if !v.is_finite() {
        return 0;
    }
    // `{}` prints the shortest round-trip digits without an exponent
    let s = format!("{}", v.abs());
    let (int, frac) = s.split_once('.').unwrap_or((&s, ""));
    let mut frac = frac.to_string();
    frac.truncate(DEC_DIGITS);
    while frac.len() < DEC_DIGITS {
        frac.push('0');
    }
    let d: i128 = format!("{int}{frac}").parse().unwrap_or(0);
    if v < 0.0 { -d } else { d }
}

/// `BigDecimal#to_f`: the nearest float to the exact decimal.
fn dec_to_f64(d: i128) -> f64 {
    let digits = format!("{:0>width$}", d.unsigned_abs(), width = DEC_DIGITS + 1);
    let (int, frac) = digits.split_at(digits.len() - DEC_DIGITS);
    let v: f64 = format!("{int}.{frac}").parse().unwrap_or(0.0);
    if d < 0 { -v } else { v }
}

/// `BigDecimal#to_s("F")` (which `ActiveSupport::JSON` uses for `BigDecimal`):
/// always includes at least one fractional digit (`"0.0"`, `"10.0"`, `"8.5"`).
pub fn dec_to_bigdecimal_string(d: i128) -> String {
    let digits = format!("{:0>width$}", d.unsigned_abs(), width = DEC_DIGITS + 1);
    let (int, frac) = digits.split_at(digits.len() - DEC_DIGITS);
    let frac = frac.trim_end_matches('0');
    let frac = if frac.is_empty() { "0" } else { frac };
    if d < 0 {
        format!("-{int}.{frac}")
    } else {
        format!("{int}.{frac}")
    }
}

/// `LatePolicy#points_deducted` (`app/models/late_policy.rb:41`).
pub fn late_policy_points_deducted(
    late_submission_deduction_enabled: bool,
    late_submission_deduction: f64,
    late_submission_interval: &str,
    late_submission_minimum_percent_enabled: bool,
    late_submission_minimum_percent: f64,
    score: Option<f64>,
    possible: f64,
    late_for_seconds: f64,
    grading_type: &str,
) -> f64 {
    let Some(score) = score else {
        return 0.0;
    };
    if !late_submission_deduction_enabled || possible <= 0.0 || late_for_seconds <= 0.0 {
        return 0.0;
    }
    if !matches!(grading_type, "points" | "percent" | "letter_grade" | "gpa_scale") {
        return 0.0;
    }
    let interval_seconds = match late_submission_interval {
        "hour" => 3600.0,
        _ => 86400.0,
    };
    let intervals_late = (late_for_seconds / interval_seconds).ceil();
    let minimum_percent = if late_submission_minimum_percent_enabled {
        late_submission_minimum_percent
    } else {
        0.0
    };
    let raw_score_percent = score * 100.0 / possible;
    let maximum_deduct = (raw_score_percent - minimum_percent).max(0.0);
    let late_percent_deduct = late_submission_deduction * intervals_late;
    possible * late_percent_deduct.min(maximum_deduct) / 100.0
}

/// `LatePolicy#missing_points_deducted` (`app/models/late_policy.rb:53`).
pub fn late_policy_missing_points_deducted(
    missing_submission_deduction: f64,
    points_possible: f64,
    grading_type: &str,
) -> f64 {
    if grading_type == "pass_fail" {
        return points_possible;
    }
    points_possible * missing_submission_deduction / 100.0
}

/// `LatePolicy#points_for_missing` (`app/models/late_policy.rb:59`).
pub fn late_policy_points_for_missing(
    missing_submission_deduction: f64,
    points_possible: f64,
    grading_type: &str,
) -> f64 {
    points_possible
        - late_policy_missing_points_deducted(
            missing_submission_deduction,
            points_possible,
            grading_type,
        )
}

// ---------------------------------------------------------------------------
// Data rows loaded from Postgres
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, FromRow)]
struct CourseCalcRow {
    id: i64,
    root_account_id: i64,
    enrollment_term_id: i64,
    group_weighting_scheme: Option<String>,
}

#[derive(Clone, Debug, FromRow)]
struct AssignmentGroupCalcRow {
    id: i64,
    group_weight: Option<f64>,
    rules: Option<String>,
}

#[derive(Clone, Debug, Default)]
pub struct GroupRules {
    pub drop_lowest: usize,
    pub drop_highest: usize,
    pub never_drop: Vec<i64>,
}

fn parse_group_rules(raw: Option<&str>) -> GroupRules {
    let mut out = GroupRules::default();
    let Some(s) = raw.filter(|s| !s.trim().is_empty()) else {
        return out;
    };
    let Ok(doc) = yaml::decode(s) else {
        return out;
    };
    if let Some(v) = doc.get("drop_lowest") {
        if let Some(n) = yaml_to_usize(v) {
            out.drop_lowest = n;
        }
    }
    if let Some(v) = doc.get("drop_highest") {
        if let Some(n) = yaml_to_usize(v) {
            out.drop_highest = n;
        }
    }
    if let Some(Yaml::Array(arr)) = doc.get("never_drop") {
        for item in arr {
            match item {
                Yaml::Int(n) => out.never_drop.push(*n),
                Yaml::Str(s) => {
                    if let Ok(n) = s.parse::<i64>() {
                        out.never_drop.push(n);
                    }
                }
                _ => {}
            }
        }
    }
    out
}

fn yaml_to_usize(v: &Yaml) -> Option<usize> {
    match v {
        Yaml::Int(n) if *n >= 0 => Some(*n as usize),
        Yaml::Str(s) => s.parse::<usize>().ok(),
        _ => None,
    }
}

#[derive(Clone, Debug, FromRow)]
struct AssignmentCalcRow {
    id: i64,
    assignment_group_id: Option<i64>,
    points_possible: Option<f64>,
    omit_from_final_grade: bool,
    anonymous_grading: bool,
}

#[derive(Clone, Debug, FromRow)]
struct SubmissionCalcRow {
    id: i64,
    user_id: i64,
    assignment_id: i64,
    score: Option<f64>,
    student_entered_score: Option<f64>,
    excused: Option<bool>,
    workflow_state: String,
    posted_at: Option<NaiveDateTime>,
}

#[derive(Clone, Debug, FromRow)]
struct EnrollmentCalcRow {
    id: i64,
    user_id: i64,
    workflow_state: String,
}

#[derive(Clone, Debug, FromRow)]
struct GradingPeriodCalcRow {
    id: i64,
    weight: Option<f64>,
    weighted_group: bool,
}

#[derive(Clone, Debug, FromRow)]
struct EffectiveDueDateRow {
    assignment_id: i64,
    student_id: i64,
    grading_period_id: Option<i64>,
}

#[derive(Clone, Debug, FromRow)]
struct PeriodScoreRow {
    enrollment_id: i64,
    grading_period_id: i64,
    current_score: Option<f64>,
    final_score: Option<f64>,
}

// ---------------------------------------------------------------------------
// Pure grade calculation structures
// ---------------------------------------------------------------------------

#[derive(Clone, Debug)]
struct GroupSubmission {
    assignment_id: i64,
    submission_id: Option<i64>,
    score: Option<f64>,
    total: f64,
    excused: bool,
    omit_from_final_grade: bool,
    has_submission: bool,
}

#[derive(Clone, Debug)]
struct KeptItem {
    assignment_id: i64,
    submission_id: Option<i64>,
    score: f64,
    total: f64,
}

#[derive(Clone, Debug)]
struct GroupSum {
    id: i64,
    score: f64,
    possible: f64,
    score_dec: i128,
    possible_dec: i128,
    kept_empty: bool,
    weight: f64,
    raw_weight: Option<f64>,
    grade: Option<f64>,
    dropped: Vec<i64>,
}

#[derive(Clone, Debug)]
struct TotalScore {
    grade: Option<f64>,
    total: Option<f64>,
    /// `Some(p)` only for unweighted courses when `possible > 0`.
    possible: Option<f64>,
    /// `None` for a total from weighted grading periods, which Rails builds
    /// without a `:dropped` key (stored as `null`)
    dropped: Option<Vec<i64>>,
}

// ---------------------------------------------------------------------------
// Drop rules algorithm (`lib/grade_calculator.rb:863-1015`)
// ---------------------------------------------------------------------------

fn drop_assignments(submissions: &[KeptItem], rules: &GroupRules) -> Vec<KeptItem> {
    let mut drop_lowest = rules.drop_lowest;
    let mut drop_highest = rules.drop_highest;
    if drop_lowest == 0 && drop_highest == 0 {
        return submissions.to_vec();
    }

    let (cant_drop, mut droppable): (Vec<KeptItem>, Vec<KeptItem>) = if !rules.never_drop.is_empty()
    {
        submissions
            .iter()
            .cloned()
            .partition(|s| rules.never_drop.contains(&s.assignment_id))
    } else {
        (Vec::new(), submissions.to_vec())
    };

    if droppable.is_empty() {
        return cant_drop;
    }

    if drop_lowest >= droppable.len() {
        drop_lowest = droppable.len() - 1;
    }
    if drop_lowest + drop_highest >= droppable.len() {
        drop_highest = 0;
    }

    let keep_highest = droppable.len() - drop_lowest;
    let keep_lowest = keep_highest - drop_highest;

    droppable.sort_by_key(|s| s.assignment_id);

    let any_pointed = cant_drop.iter().chain(droppable.iter()).any(|s| s.total > 0.0);
    let mut kept = if any_pointed {
        drop_pointed(&droppable, &cant_drop, keep_highest, keep_lowest)
    } else {
        drop_unpointed(&droppable, keep_highest, keep_lowest)
    };
    kept.extend(cant_drop);
    kept
}

fn drop_unpointed(submissions: &[KeptItem], keep_highest: usize, keep_lowest: usize) -> Vec<KeptItem> {
    let mut sorted = submissions.to_vec();
    sorted.sort_by(|a, b| a.score.total_cmp(&b.score));
    let start = sorted.len().saturating_sub(keep_highest);
    let last_kh = &sorted[start..];
    last_kh.iter().take(keep_lowest).cloned().collect()
}

fn drop_pointed(
    submissions: &[KeptItem],
    cant_drop: &[KeptItem],
    n_highest: usize,
    n_lowest: usize,
) -> Vec<KeptItem> {
    let max_total = submissions
        .iter()
        .chain(cant_drop.iter())
        .map(|s| s.total)
        .fold(0.0_f64, f64::max);

    let kept = keep_helper(submissions, cant_drop, n_highest, max_total, true);
    keep_helper(&kept, cant_drop, n_lowest, max_total, false)
}

fn keep_helper(
    submissions: &[KeptItem],
    cant_drop: &[KeptItem],
    keep: usize,
    max_total: f64,
    keep_highest_mode: bool,
) -> Vec<KeptItem> {
    if submissions.len() <= keep {
        return submissions.to_vec();
    }

    let mut unpointed = Vec::new();
    let mut pointed = Vec::new();
    for s in submissions.iter().chain(cant_drop.iter()) {
        if s.total == 0.0 {
            unpointed.push(s.clone());
        } else {
            pointed.push(s.clone());
        }
    }

    if pointed.is_empty() && !keep_highest_mode {
        unpointed.sort_by(|a, b| a.score.total_cmp(&b.score));
        let start = unpointed.len().saturating_sub(keep);
        return unpointed[start..].to_vec();
    }

    let mut grades: Vec<f64> = pointed.iter().map(|s| s.score / s.total).collect();
    grades.sort_by(|a, b| a.total_cmp(b));

    let mut q_high = estimate_q_high(&pointed, &unpointed, &grades);
    let mut q_low = *grades.first().unwrap_or(&0.0);
    let mut q_mid = (q_low + q_high) / 2.0;

    let (mut x, mut kept) = big_f(q_mid, submissions, cant_drop, keep, keep_highest_mode);
    let threshold = if keep == 0 || max_total == 0.0 {
        f64::EPSILON
    } else {
        1.0 / (2.0 * (keep as f64) * max_total * max_total)
    };

    while q_high - q_low >= threshold {
        if x < 0.0 {
            q_high = q_mid;
        } else {
            q_low = q_mid;
        }
        q_mid = (q_low + q_high) / 2.0;
        if q_mid == q_high || q_mid == q_low {
            break;
        }
        let next = big_f(q_mid, submissions, cant_drop, keep, keep_highest_mode);
        x = next.0;
        kept = next.1;
    }

    kept
}

fn estimate_q_high(pointed: &[KeptItem], unpointed: &[KeptItem], grades: &[f64]) -> f64 {
    if !unpointed.is_empty() {
        let points_possible: f64 = pointed.iter().map(|s| s.total).sum();
        let pointed_score: f64 = pointed.iter().map(|s| s.score).sum();
        let best_pointed_score = points_possible.max(pointed_score);
        let unpointed_score: f64 = unpointed.iter().map(|s| s.score).sum();
        (best_pointed_score + unpointed_score) / points_possible
    } else {
        *grades.last().unwrap_or(&0.0)
    }
}

fn big_f(
    q: f64,
    submissions: &[KeptItem],
    cant_drop: &[KeptItem],
    keep: usize,
    best: bool,
) -> (f64, Vec<KeptItem>) {
    let mut rated: Vec<(f64, KeptItem)> = submissions
        .iter()
        .map(|s| (s.score - (q * s.total), s.clone()))
        .collect();
    if best {
        // descending rated_score
        rated.sort_by(|(a, _), (b, _)| b.total_cmp(a));
    } else {
        // ascending rated_score
        rated.sort_by(|(a, _), (b, _)| a.total_cmp(b));
    }
    rated.truncate(keep);
    let q_kept: f64 = rated.iter().map(|(r, _)| *r).sum();
    let q_cant_drop: f64 = cant_drop.iter().map(|s| s.score - (q * s.total)).sum();
    let kept_items: Vec<KeptItem> = rated.into_iter().map(|(_, s)| s).collect();
    (q_kept + q_cant_drop, kept_items)
}

// ---------------------------------------------------------------------------
// Public GradeCalculator API
// ---------------------------------------------------------------------------

#[derive(Clone, Debug)]
pub struct RecomputeOptions {
    pub grading_period_id: Option<i64>,
    pub ignore_muted: bool,
    pub update_all_grading_period_scores: bool,
    pub update_course_score: bool,
    pub ignore_unposted_anonymous: bool,
    pub deprioritize_nonactive_section_overrides: bool,
    /// `update_score_statistics`; off where Rails' statistics read (on the
    /// secondary connection) can't see the open transaction's scores
    pub score_statistics: bool,
}

impl Default for RecomputeOptions {
    fn default() -> Self {
        Self {
            grading_period_id: None,
            ignore_muted: true,
            update_all_grading_period_scores: true,
            update_course_score: true,
            ignore_unposted_anonymous: false,
            deprioritize_nonactive_section_overrides: false,
            score_statistics: true,
        }
    }
}

/// Options for [`compute_scores`] (`GradeCalculator.new(user_ids, course, **opts).compute_scores`).
#[derive(Clone, Debug, Default)]
pub struct ComputeScoresOptions {
    pub use_what_if_scores: bool,
    pub ignore_unposted_anonymous: bool,
    pub deprioritize_nonactive_section_overrides: bool,
}

#[derive(Clone, Debug)]
pub struct ComputedTotal {
    pub grade: Option<f64>,
    pub total: Option<f64>,
    pub possible: Option<f64>,
    pub dropped: Option<Vec<i64>>,
}

#[derive(Clone, Debug)]
pub struct ComputedGroupSum {
    pub id: i64,
    pub score_decimal: String,
    pub possible_decimal: String,
    pub kept_empty: bool,
    pub weight: Option<f64>,
    pub grade: Option<f64>,
    pub dropped: Vec<i64>,
}

#[derive(Clone, Debug)]
pub struct UserComputedGrades {
    pub current: ComputedTotal,
    pub current_groups: Vec<ComputedGroupSum>,
    pub r#final: ComputedTotal,
    pub final_groups: Vec<ComputedGroupSum>,
}

impl From<TotalScore> for ComputedTotal {
    fn from(t: TotalScore) -> Self {
        Self {
            grade: t.grade,
            total: t.total,
            possible: t.possible,
            dropped: t.dropped,
        }
    }
}

impl From<GroupSum> for ComputedGroupSum {
    fn from(g: GroupSum) -> Self {
        Self {
            id: g.id,
            score_decimal: dec_to_bigdecimal_string(g.score_dec),
            possible_decimal: dec_to_bigdecimal_string(g.possible_dec),
            kept_empty: g.kept_empty,
            weight: g.raw_weight,
            grade: g.grade,
            dropped: g.dropped,
        }
    }
}

/// Entry point mirroring `GradeCalculator.new(user_ids, course, **opts).compute_scores`.
/// Does not write to `scores` or `score_metadata`.
pub async fn compute_scores(
    pool: &PgPool,
    user_ids: &[i64],
    course_id: i64,
    now: NaiveDateTime,
    opts: ComputeScoresOptions,
) -> Result<Vec<UserComputedGrades>, sqlx::Error> {
    let mut uids: Vec<i64> = Vec::with_capacity(user_ids.len());
    for &u in user_ids {
        if !uids.contains(&u) {
            uids.push(u);
        }
    }
    if uids.is_empty() {
        return Ok(vec![]);
    }

    let Some(shared) = load_shared_data(
        pool,
        course_id,
        now,
        opts.ignore_unposted_anonymous,
        opts.deprioritize_nonactive_section_overrides,
        false,
    )
    .await?
    else {
        return Ok(vec![]);
    };

    let mut out = Vec::new();
    for chunk in uids.chunks(100) {
        let Some(batch) = load_batch_data(pool, &shared, chunk).await? else {
            continue;
        };
        let mut enrollments_by_user: HashMap<i64, Vec<&EnrollmentCalcRow>> = HashMap::new();
        for e in &batch.enrollments {
            enrollments_by_user.entry(e.user_id).or_default().push(e);
        }
        let mut subs_by_user: HashMap<i64, HashMap<i64, &SubmissionCalcRow>> = HashMap::new();
        for s in &batch.submissions {
            subs_by_user
                .entry(s.user_id)
                .or_default()
                .insert(s.assignment_id, s);
        }

        let weighted_periods = !shared.periods.is_empty() && shared.periods[0].weighted_group;
        let gp_scores_by_enrollment = if weighted_periods {
            load_gp_scores_by_enrollment(pool, &batch.enrollments, &shared.periods).await?
        } else {
            HashMap::new()
        };
        let gp_weights: HashMap<i64, f64> = shared
            .periods
            .iter()
            .map(|p| (p.id, p.weight.unwrap_or(0.0)))
            .collect();
        let percent = shared.course.group_weighting_scheme.as_deref() == Some("percent");

        for &uid in batch.user_ids {
            let Some(user_enrollments) = enrollments_by_user.get(&uid) else {
                continue;
            };
            if user_enrollments.is_empty() {
                continue;
            }
            let all_completed = user_enrollments
                .iter()
                .all(|e| e.workflow_state == "completed");
            let user_subs = subs_by_user.get(&uid);

            let cg = create_group_sums(
                &shared,
                &batch,
                uid,
                user_subs,
                all_completed,
                None,
                true,
                true,
                opts.use_what_if_scores,
            );
            let fg = create_group_sums(
                &shared,
                &batch,
                uid,
                user_subs,
                all_completed,
                None,
                true,
                false,
                opts.use_what_if_scores,
            );
            let (curr_total, fin_total) = if weighted_periods {
                let first_eid = user_enrollments[0].id;
                let scores = gp_scores_by_enrollment
                    .get(&first_eid)
                    .map(Vec::as_slice)
                    .unwrap_or(&[]);
                calculate_total_from_weighted_grading_periods(scores, &gp_weights)
            } else {
                (
                    calculate_total_from_group_scores(&cg, percent),
                    calculate_total_from_group_scores(&fg, percent),
                )
            };
            out.push(UserComputedGrades {
                current: curr_total.into(),
                current_groups: cg.into_iter().map(Into::into).collect(),
                r#final: fin_total.into(),
                final_groups: fg.into_iter().map(Into::into).collect(),
            });
        }
    }
    Ok(out)
}

async fn load_shared_data(
    pool: &PgPool,
    course_id: i64,
    now: NaiveDateTime,
    ignore_unposted_anonymous: bool,
    deprioritize_nonactive_section_overrides: bool,
    score_statistics: bool,
) -> Result<Option<SharedData>, sqlx::Error> {
    let Some(course): Option<CourseCalcRow> = sqlx::query_as(
        "SELECT id, root_account_id, enrollment_term_id, group_weighting_scheme
         FROM courses WHERE id = $1 AND workflow_state <> 'deleted'",
    )
    .bind(course_id)
    .fetch_optional(pool)
    .await?
    else {
        return Ok(None);
    };

    let groups: Vec<AssignmentGroupCalcRow> = sqlx::query_as(
        "SELECT id, group_weight, rules
         FROM assignment_groups
         WHERE context_id = $1 AND context_type = 'Course' AND workflow_state <> 'deleted'
         ORDER BY position ASC NULLS LAST, name COLLATE public.\"und-u-kn-true\" ASC NULLS LAST, id ASC",
    )
    .bind(course_id)
    .fetch_all(pool)
    .await?;

    let group_rules: HashMap<i64, GroupRules> = groups
        .iter()
        .map(|g| (g.id, parse_group_rules(g.rules.as_deref())))
        .collect();

    let mut assignments: Vec<AssignmentCalcRow> = sqlx::query_as(
        "SELECT id, assignment_group_id, points_possible,
                COALESCE(omit_from_final_grade, false) AS omit_from_final_grade,
                COALESCE(anonymous_grading, false) AS anonymous_grading
         FROM assignments
         WHERE context_id = $1 AND context_type = 'Course'
           AND type = 'Assignment'
           AND workflow_state = 'published'
           AND COALESCE(submission_types, '') NOT IN ('not_graded', 'wiki_page')
         ORDER BY id ASC",
    )
    .bind(course_id)
    .fetch_all(pool)
    .await?;

    if ignore_unposted_anonymous && !assignments.is_empty() {
        let anon_ids: Vec<i64> = assignments
            .iter()
            .filter(|a| a.anonymous_grading)
            .map(|a| a.id)
            .collect();
        if !anon_ids.is_empty() {
            // Matches `AbstractAssignment.preload_unposted_anonymous_submissions`:
            // any active unposted submission for an active non-test StudentEnrollment.
            let unposted_anon: HashSet<i64> = sqlx::query_scalar::<_, i64>(
                "SELECT DISTINCT s.assignment_id
                 FROM submissions s
                 INNER JOIN enrollments e
                   ON e.user_id = s.user_id AND e.course_id = $2
                 WHERE s.assignment_id = ANY($1)
                   AND s.workflow_state <> 'deleted'
                   AND s.posted_at IS NULL
                   AND e.type = 'StudentEnrollment'
                   AND e.workflow_state = 'active'",
            )
            .bind(&anon_ids)
            .bind(course_id)
            .fetch_all(pool)
            .await?
            .into_iter()
            .collect();
            assignments.retain(|a| !unposted_anon.contains(&a.id));
        }
    }

    let periods = load_grading_periods(pool, &course).await?;

    Ok(Some(SharedData {
        course,
        groups,
        group_rules,
        assignments,
        periods,
        now,
        deprioritize_nonactive_section_overrides,
        score_statistics,
    }))
}

async fn load_batch_data<'a>(
    pool: &PgPool,
    shared: &SharedData,
    chunk: &'a [i64],
) -> Result<Option<BatchData<'a>>, sqlx::Error> {
    let enrollments: Vec<EnrollmentCalcRow> = sqlx::query_as(
        "SELECT id, user_id, workflow_state
         FROM enrollments
         WHERE course_id = $1 AND user_id = ANY($2) AND workflow_state <> 'deleted'
         ORDER BY id ASC",
    )
    .bind(shared.course.id)
    .bind(chunk)
    .fetch_all(pool)
    .await?;

    if enrollments.is_empty() {
        return Ok(None);
    }

    let assignment_ids: Vec<i64> = shared.assignments.iter().map(|a| a.id).collect();
    let submissions: Vec<SubmissionCalcRow> = if assignment_ids.is_empty() {
        vec![]
    } else {
        sqlx::query_as(
            "SELECT id, user_id, assignment_id, score, student_entered_score, excused, workflow_state, posted_at
             FROM submissions
             WHERE user_id = ANY($1) AND assignment_id = ANY($2)
               AND workflow_state <> 'deleted'",
        )
        .bind(chunk)
        .bind(&assignment_ids)
        .fetch_all(pool)
        .await?
    };

    let edd = load_effective_due_dates(
        pool,
        shared.course.id,
        &assignment_ids,
        chunk,
        shared.now,
        shared.deprioritize_nonactive_section_overrides,
    )
    .await?;

    Ok(Some(BatchData {
        user_ids: chunk,
        enrollments,
        submissions,
        edd,
    }))
}

async fn load_gp_scores_by_enrollment(
    pool: &PgPool,
    enrollments: &[EnrollmentCalcRow],
    periods: &[GradingPeriodCalcRow],
) -> Result<HashMap<i64, Vec<PeriodScoreRow>>, sqlx::Error> {
    let eids: Vec<i64> = enrollments.iter().map(|e| e.id).collect();
    let gp_ids: Vec<i64> = periods.iter().map(|p| p.id).collect();
    let rows: Vec<PeriodScoreRow> = sqlx::query_as(
        "SELECT enrollment_id, grading_period_id, current_score, final_score
         FROM scores
         WHERE workflow_state = 'active'
           AND enrollment_id = ANY($1)
           AND grading_period_id = ANY($2)",
    )
    .bind(&eids)
    .bind(&gp_ids)
    .fetch_all(pool)
    .await?;
    let mut m: HashMap<i64, Vec<PeriodScoreRow>> = HashMap::new();
    for r in rows {
        m.entry(r.enrollment_id).or_default().push(r);
    }
    Ok(m)
}

/// Entry point mirroring `GradeCalculator.recompute_final_score(user_ids, course_id, **opts)`.
pub async fn recompute_final_score(
    pool: &PgPool,
    user_ids: &[i64],
    course_id: i64,
    now: NaiveDateTime,
    opts: RecomputeOptions,
) -> Result<(), sqlx::Error> {
    let mut uids: Vec<i64> = user_ids.to_vec();
    uids.sort_unstable();
    uids.dedup();
    if uids.is_empty() {
        return Ok(());
    }

    let Some(shared) = load_shared_data(
        pool,
        course_id,
        now,
        opts.ignore_unposted_anonymous,
        opts.deprioritize_nonactive_section_overrides,
        opts.score_statistics,
    )
    .await?
    else {
        return Ok(());
    };

    for chunk in uids.chunks(100) {
        let gp = opts
            .grading_period_id
            .and_then(|gid| shared.periods.iter().find(|p| p.id == gid).cloned());
        let Some(batch) = load_batch_data(pool, &shared, chunk).await? else {
            // `compute_and_save_scores` saves nothing, then `update_score_statistics`
            if gp.is_none() && opts.ignore_muted && shared.score_statistics {
                crate::score_statistics::update(pool, shared.course.id, shared.now).await?;
            }
            continue;
        };

        let update_all_gp = gp.is_none() && opts.update_all_grading_period_scores;
        let update_course = gp.is_some() && opts.update_course_score;

        compute_and_save_branch(
            pool,
            &shared,
            &batch,
            gp.as_ref(),
            opts.ignore_muted,
            update_all_gp,
            update_course,
            None,
        )
        .await?;
    }

    Ok(())
}

/// Enrollment#destroy inside User#delete_enrollments. The first deletion
/// can create scores for the other enrollments that are about to be deleted.
/// Read the course inputs before submission cleanup and keep the score writes
/// in the caller's transaction. The separate reader still sees all enrollments,
/// so restrict the batch to the ones left in that transaction.
pub async fn recompute_remaining(
    pool: &PgPool,
    conn: &mut sqlx::PgConnection,
    user_id: i64,
    course_id: i64,
    remaining: &[i64],
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    let Some(shared) = load_shared_data(pool, course_id, now, false, false, false).await? else {
        return Ok(());
    };
    let ids = [user_id];
    let Some(mut batch) = load_batch_data(pool, &shared, &ids).await? else {
        return Ok(());
    };
    batch.enrollments.retain(|e| remaining.contains(&e.id));
    for period in &shared.periods {
        compute_and_save_branch(pool, &shared, &batch, Some(period), true, false, false, Some(conn)).await?;
    }
    compute_and_save_branch(pool, &shared, &batch, None, true, false, false, Some(conn)).await
}

struct SharedData {
    course: CourseCalcRow,
    groups: Vec<AssignmentGroupCalcRow>,
    group_rules: HashMap<i64, GroupRules>,
    assignments: Vec<AssignmentCalcRow>,
    periods: Vec<GradingPeriodCalcRow>,
    now: NaiveDateTime,
    deprioritize_nonactive_section_overrides: bool,
    score_statistics: bool,
}

struct BatchData<'a> {
    user_ids: &'a [i64],
    enrollments: Vec<EnrollmentCalcRow>,
    submissions: Vec<SubmissionCalcRow>,
    /// `(assignment_id, student_id) -> Option<grading_period_id>` (key presence = visible!)
    edd: HashMap<(i64, i64), Option<i64>>,
}

// GradingPeriod.for(course) filters periods directly. The course and
// inherited term associations do not filter the enclosing group's state.
async fn load_grading_periods(
    pool: &PgPool,
    course: &CourseCalcRow,
) -> Result<Vec<GradingPeriodCalcRow>, sqlx::Error> {
    let course_periods: Vec<GradingPeriodCalcRow> = sqlx::query_as(
        "SELECT gp.id, gp.weight, COALESCE(gpg.weighted, false) AS weighted_group
         FROM grading_periods gp
         INNER JOIN grading_period_groups gpg ON gpg.id = gp.grading_period_group_id
         WHERE gpg.course_id = $1 AND gp.workflow_state = 'active'
         ORDER BY gp.start_date ASC, gp.id ASC",
    )
    .bind(course.id)
    .fetch_all(pool)
    .await?;
    if !course_periods.is_empty() {
        return Ok(course_periods);
    }

    sqlx::query_as(
        "SELECT gp.id, gp.weight, COALESCE(gpg.weighted, false) AS weighted_group
         FROM grading_periods gp
         INNER JOIN grading_period_groups gpg ON gpg.id = gp.grading_period_group_id
         INNER JOIN enrollment_terms et ON et.grading_period_group_id = gpg.id
         WHERE et.id = $1 AND gp.workflow_state = 'active'
         ORDER BY gp.start_date ASC, gp.id ASC",
    )
    .bind(course.enrollment_term_id)
    .fetch_all(pool)
    .await
}

async fn load_effective_due_dates(
    pool: &PgPool,
    course_id: i64,
    assignment_ids: &[i64],
    user_ids: &[i64],
    now: NaiveDateTime,
    deprioritize_nonactive: bool,
) -> Result<HashMap<(i64, i64), Option<i64>>, sqlx::Error> {
    if assignment_ids.is_empty() || user_ids.is_empty() {
        return Ok(HashMap::new());
    }
    let active_in_section_sql = if deprioritize_nonactive {
        "e.workflow_state = 'active'"
    } else {
        "TRUE"
    };
    let sql = format!(
        "WITH models AS (
            SELECT * FROM assignments
            WHERE id = ANY($1)
              AND workflow_state <> 'deleted'
              AND context_id = $2 AND context_type = 'Course'
        ),
        direct_assignment_overrides AS (
            SELECT o.id, o.assignment_id, o.set_type, o.set_id, o.due_at_overridden,
                   CASE WHEN o.due_at_overridden IS TRUE THEN o.due_at ELSE a.due_at END AS due_at,
                   o.unassign_item
            FROM models a
            INNER JOIN assignment_overrides o ON o.assignment_id = a.id
            WHERE o.workflow_state = 'active'
        ),
        tags AS (
            SELECT t.id, t.context_module_id, t.content_id,
                   qt.context_module_id AS quiz_context_module_id,
                   q.assignment_id AS quiz_assignment_id,
                   dt.context_module_id AS discussion_context_module_id,
                   d.assignment_id AS discussion_assignment_id
            FROM models a
            LEFT JOIN content_tags t ON t.content_id = a.id AND t.content_type = 'Assignment'
            LEFT JOIN quizzes q ON q.assignment_id = a.id
            LEFT JOIN content_tags qt ON qt.content_id = q.id AND qt.content_type = 'Quizzes::Quiz'
            LEFT JOIN discussion_topics d ON d.assignment_id = a.id
            LEFT JOIN content_tags dt ON dt.content_id = d.id AND dt.content_type = 'DiscussionTopic'
            WHERE COALESCE(t.tag_type, qt.tag_type, dt.tag_type) = 'context_module'
              AND COALESCE(t.workflow_state, qt.workflow_state, dt.workflow_state) <> 'deleted'
        ),
        modules AS (
            SELECT a.id AS item_assignment_id, m.id
            FROM models a, tags t
            INNER JOIN context_modules m ON m.id = COALESCE(t.context_module_id, t.quiz_context_module_id, t.discussion_context_module_id)
            WHERE m.workflow_state <> 'deleted'
              AND a.id = COALESCE(t.content_id, t.quiz_assignment_id, t.discussion_assignment_id)
        ),
        module_overrides AS (
            SELECT o.id, a.id AS assignment_id, o.set_type, o.set_id, FALSE AS due_at_overridden,
                   a.due_at, o.unassign_item
            FROM models a, tags t, modules m
            INNER JOIN assignment_overrides o ON o.context_module_id = m.id
            WHERE o.workflow_state = 'active'
              AND m.id = COALESCE(t.context_module_id, t.quiz_context_module_id, t.discussion_context_module_id)
              AND a.id = COALESCE(t.content_id, t.quiz_assignment_id, t.discussion_assignment_id)
        ),
        overrides AS (
            SELECT * FROM direct_assignment_overrides
            UNION ALL
            SELECT * FROM module_overrides
        ),
        override_adhoc_students AS (
            SELECT os.user_id AS student_id, TRUE AS active_in_section, o.assignment_id,
                   o.id AS override_id, date_trunc('minute', o.due_at) AS trunc_due_at,
                   o.due_at, o.set_type AS override_type, o.due_at_overridden,
                   o.unassign_item, 1 AS priority
            FROM overrides o
            INNER JOIN assignment_override_students os ON os.assignment_override_id = o.id
              AND os.workflow_state = 'active'
            WHERE o.set_type = 'ADHOC' AND os.user_id = ANY($3)
        ),
        override_groups_students AS (
            SELECT gm.user_id AS student_id, TRUE AS active_in_section, o.assignment_id,
                   o.id AS override_id, date_trunc('minute', o.due_at) AS trunc_due_at,
                   o.due_at, o.set_type AS override_type, o.due_at_overridden,
                   o.unassign_item, 2 AS priority
            FROM overrides o
            INNER JOIN groups g ON g.id = o.set_id
            INNER JOIN group_memberships gm ON gm.group_id = g.id
            WHERE o.set_type = 'Group' AND g.workflow_state <> 'deleted'
              AND gm.workflow_state = 'accepted' AND gm.user_id = ANY($3)
        ),
        override_sections_students AS (
            SELECT e.user_id AS student_id, {active_in_section_sql} AS active_in_section, o.assignment_id,
                   o.id AS override_id, date_trunc('minute', o.due_at) AS trunc_due_at,
                   o.due_at, o.set_type AS override_type, o.due_at_overridden,
                   o.unassign_item, 2 AS priority
            FROM overrides o
            INNER JOIN course_sections s ON s.id = o.set_id
            INNER JOIN enrollments e ON e.course_section_id = s.id
            WHERE o.set_type = 'CourseSection' AND s.workflow_state <> 'deleted'
              AND e.workflow_state NOT IN ('rejected', 'deleted')
              AND e.type IN ('StudentEnrollment', 'StudentViewEnrollment')
              AND e.user_id = ANY($3)
        ),
        override_course_students AS (
            SELECT e.user_id AS student_id, TRUE AS active_in_section, o.assignment_id,
                   o.id AS override_id, date_trunc('minute', o.due_at) AS trunc_due_at,
                   o.due_at, o.set_type AS override_type, o.due_at_overridden,
                   o.unassign_item, 2 AS priority
            FROM overrides o
            INNER JOIN enrollments e ON e.course_id = o.set_id
            WHERE o.set_type = 'Course'
              AND e.workflow_state NOT IN ('rejected', 'deleted')
              AND e.type IN ('StudentEnrollment', 'StudentViewEnrollment')
              AND e.user_id = ANY($3)
        ),
        override_everyonelse_students AS (
            SELECT e.user_id AS student_id, TRUE AS active_in_section, a.id AS assignment_id,
                   NULL::bigint AS override_id, date_trunc('minute', a.due_at) AS trunc_due_at,
                   a.due_at, 'Everyone Else'::varchar AS override_type, FALSE AS due_at_overridden,
                   FALSE AS unassign_item, 3 AS priority
            FROM models a
            INNER JOIN enrollments e ON e.course_id = a.context_id
            WHERE e.workflow_state NOT IN ('rejected', 'deleted')
              AND e.type IN ('StudentEnrollment', 'StudentViewEnrollment')
              AND e.user_id = ANY($3)
              AND a.only_visible_to_overrides IS NOT TRUE
              AND (NOT EXISTS (
                    SELECT 1 FROM modules m WHERE m.item_assignment_id = a.id AND m.id IS NOT NULL
                  ) OR EXISTS (
                    SELECT 1 FROM tags t, modules m
                    LEFT JOIN assignment_overrides o ON o.context_module_id = m.id AND o.workflow_state = 'active'
                    WHERE o.context_module_id IS NULL
                      AND a.id = COALESCE(t.content_id, t.quiz_assignment_id, t.discussion_assignment_id)
                      AND m.id = COALESCE(t.context_module_id, t.quiz_context_module_id, t.discussion_context_module_id)
                  ))
        ),
        override_adhoc_everyoneelse_students AS (
            SELECT * FROM override_everyonelse_students
            UNION ALL
            SELECT * FROM override_adhoc_students
        ),
        calculated_adhoc_overrides AS (
            SELECT DISTINCT ON (student_id, assignment_id) *
            FROM override_adhoc_everyoneelse_students
            ORDER BY student_id ASC, assignment_id ASC, active_in_section DESC, due_at_overridden DESC, priority ASC, due_at DESC NULLS FIRST
        ),
        override_group_section_students AS (
            SELECT * FROM calculated_adhoc_overrides WHERE unassign_item = FALSE
            UNION ALL
            SELECT * FROM override_groups_students
            UNION ALL
            SELECT * FROM override_sections_students
        ),
        calculated_group_section_overrides AS (
            SELECT DISTINCT ON (student_id, assignment_id) *
            FROM override_group_section_students
            ORDER BY student_id ASC, assignment_id ASC, active_in_section DESC, due_at_overridden DESC, priority ASC, due_at DESC NULLS FIRST
        ),
        override_all_students AS (
            SELECT * FROM calculated_group_section_overrides WHERE unassign_item = FALSE
            UNION ALL
            SELECT * FROM override_course_students
        ),
        calculated_overrides AS (
            SELECT DISTINCT ON (student_id, assignment_id) *
            FROM override_all_students
            ORDER BY student_id ASC, assignment_id ASC, active_in_section DESC, due_at_overridden DESC, priority ASC, due_at DESC NULLS FIRST
        ),
        course_and_account_grading_periods AS (
            SELECT DISTINCT ON (gp.id)
                gp.id,
                date_trunc('minute', gp.start_date) AS start_date,
                date_trunc('minute', gp.end_date) AS end_date,
                date_trunc('minute', gp.close_date) AS close_date,
                gpg.course_id,
                gpg.account_id
            FROM models a
            INNER JOIN courses c ON c.id = a.context_id
            INNER JOIN enrollment_terms term ON c.enrollment_term_id = term.id
            LEFT OUTER JOIN grading_period_groups gpg ON gpg.course_id = c.id OR gpg.id = term.grading_period_group_id
            LEFT OUTER JOIN grading_periods gp ON gp.grading_period_group_id = gpg.id
            WHERE gpg.workflow_state = 'active' AND gp.workflow_state = 'active'
        ),
        applied_grading_periods AS (
            SELECT * FROM course_and_account_grading_periods
            WHERE EXISTS (SELECT 1 FROM course_and_account_grading_periods WHERE course_id IS NOT NULL)
              AND course_id IS NOT NULL
            UNION ALL
            SELECT * FROM course_and_account_grading_periods
            WHERE NOT EXISTS (SELECT 1 FROM course_and_account_grading_periods WHERE course_id IS NOT NULL)
              AND account_id IS NOT NULL
        ),
        last_period AS (
            SELECT id, close_date FROM applied_grading_periods ORDER BY end_date DESC LIMIT 1
        )
        SELECT overrides.assignment_id, overrides.student_id,
               CASE
                 WHEN overrides.due_at IS NULL AND overrides.override_type <> 'Submission'
                   THEN (SELECT id FROM last_period)
                 ELSE periods.id
               END AS grading_period_id
        FROM calculated_overrides overrides
        LEFT OUTER JOIN applied_grading_periods periods
          ON periods.start_date < overrides.trunc_due_at AND overrides.trunc_due_at <= periods.end_date"
    );

    let _ = now; // close_date comparison only affects `closed`, not `grading_period_id`
    let rows: Vec<EffectiveDueDateRow> = sqlx::query_as(&sql)
        .bind(assignment_ids)
        .bind(course_id)
        .bind(user_ids)
        .fetch_all(pool)
        .await?;

    let mut map = HashMap::with_capacity(rows.len());
    for r in rows {
        map.insert((r.assignment_id, r.student_id), r.grading_period_id);
    }
    Ok(map)
}

fn compute_and_save_branch<'a>(
    pool: &'a PgPool,
    shared: &'a SharedData,
    batch: &'a BatchData<'a>,
    grading_period: Option<&'a GradingPeriodCalcRow>,
    ignore_muted: bool,
    update_all_grading_period_scores: bool,
    update_course_score: bool,
    mut conn: Option<&'a mut sqlx::PgConnection>,
) -> std::pin::Pin<Box<dyn std::future::Future<Output = Result<(), sqlx::Error>> + Send + 'a>> {
    Box::pin(async move {
        if update_all_grading_period_scores {
            for gp in &shared.periods {
                compute_and_save_branch(pool, shared, batch, Some(gp), ignore_muted, false, false, conn.as_deref_mut())
                    .await?;
            }
            // Soft-delete any stale grading period scores
            let mut scope = crate::shards::WriteScope::for_parent(pool, shared.course.id).await?;
            let local_users = scope.stored_slice(batch.user_ids)?;
            let local_course = scope.stored(shared.course.id)?;
            if shared.periods.is_empty() {
                sqlx::query(
                    "UPDATE scores SET workflow_state = 'deleted'
                     WHERE workflow_state = 'active'
                       AND grading_period_id IS NOT NULL
                       AND enrollment_id IN (
                         SELECT id FROM enrollments
                         WHERE user_id = ANY($1) AND course_id = $2
                       )",
                )
                .bind(&local_users)
                .bind(local_course)
                .execute(&mut *scope.tx)
                .await?;
            } else {
                let gp_ids: Vec<i64> = shared.periods.iter().map(|p| p.id).collect();
                let local_gps = scope.stored_slice(&gp_ids)?;
                sqlx::query(
                    "UPDATE scores SET workflow_state = 'deleted'
                     WHERE workflow_state = 'active'
                       AND grading_period_id IS NOT NULL
                       AND NOT (grading_period_id = ANY($3))
                       AND enrollment_id IN (
                         SELECT id FROM enrollments
                         WHERE user_id = ANY($1) AND course_id = $2
                       )",
                )
                .bind(&local_users)
                .bind(local_course)
                .bind(&local_gps)
                .execute(&mut *scope.tx)
                .await?;
            }
            scope.tx.commit().await?;
        }

        // Index enrollments & submissions by user_id
        let mut enrollments_by_user: HashMap<i64, Vec<&EnrollmentCalcRow>> = HashMap::new();
        for e in &batch.enrollments {
            enrollments_by_user.entry(e.user_id).or_default().push(e);
        }

        let mut subs_by_user: HashMap<i64, HashMap<i64, &SubmissionCalcRow>> = HashMap::new();
        for s in &batch.submissions {
            subs_by_user
                .entry(s.user_id)
                .or_default()
                .insert(s.assignment_id, s);
        }

        let weighted_periods = grading_period.is_none()
            && !shared.periods.is_empty()
            && shared.periods[0].weighted_group;

        let gp_scores_by_enrollment: HashMap<i64, Vec<PeriodScoreRow>> = if weighted_periods {
            load_gp_scores_by_enrollment(pool, &batch.enrollments, &shared.periods).await?
        } else {
            HashMap::new()
        };

        let gp_weights: HashMap<i64, f64> = shared
            .periods
            .iter()
            .map(|p| (p.id, p.weight.unwrap_or(0.0)))
            .collect();

        let mut current_updates: HashMap<i64, TotalScore> = HashMap::new();
        let mut final_updates: HashMap<i64, TotalScore> = HashMap::new();
        let mut current_groups: HashMap<i64, Vec<GroupSum>> = HashMap::new();
        let mut final_groups: HashMap<i64, Vec<GroupSum>> = HashMap::new();

        for &uid in batch.user_ids {
            let Some(user_enrollments) = enrollments_by_user.get(&uid) else {
                continue;
            };
            if user_enrollments.is_empty() {
                continue;
            }
            let all_completed = user_enrollments
                .iter()
                .all(|e| e.workflow_state == "completed");
            let user_subs = subs_by_user.get(&uid);

            let cg = create_group_sums(
                shared,
                batch,
                uid,
                user_subs,
                all_completed,
                grading_period.map(|g| g.id),
                ignore_muted,
                true,
                false,
            );
            let fg = create_group_sums(
                shared,
                batch,
                uid,
                user_subs,
                all_completed,
                grading_period.map(|g| g.id),
                ignore_muted,
                false,
                false,
            );

            let (curr_total, fin_total) = if weighted_periods {
                let first_eid = user_enrollments[0].id;
                let scores = gp_scores_by_enrollment
                    .get(&first_eid)
                    .map(Vec::as_slice)
                    .unwrap_or(&[]);
                calculate_total_from_weighted_grading_periods(scores, &gp_weights)
            } else {
                let percent = shared.course.group_weighting_scheme.as_deref() == Some("percent");
                (
                    calculate_total_from_group_scores(&cg, percent),
                    calculate_total_from_group_scores(&fg, percent),
                )
            };

            current_updates.insert(uid, curr_total);
            final_updates.insert(uid, fin_total);
            current_groups.insert(uid, cg);
            final_groups.insert(uid, fg);
        }

        if !current_updates.is_empty() || !final_updates.is_empty() {
            let mut owned = None;
            let (tx, login_shard, active_shard) = match conn.as_deref_mut() {
                Some(c) => {
                    let active = canvas_core::id::GlobalId(shared.course.id).shard();
                    let login = if active == 0 { 0 } else { crate::shards::default_shard_id(pool).await? };
                    (c, login, active)
                }
                None => {
                    let scope = owned.insert(crate::shards::WriteScope::for_parent(pool, shared.course.id).await?);
                    let (login, active) = (scope.login_shard(), scope.active_shard());
                    (&mut *scope.tx, login, active)
                }
            };
            save_scores_in_tx(
                tx,
                login_shard,
                active_shard,
                shared,
                &enrollments_by_user,
                grading_period.map(|g| g.id),
                ignore_muted,
                &current_updates,
                &final_updates,
                &current_groups,
                &final_groups,
            )
            .await?;
            if let Some(scope) = owned {
                scope.tx.commit().await?;
            }
        }

        // `update_score_statistics`: course final scores only
        if grading_period.is_none() && ignore_muted && shared.score_statistics {
            crate::score_statistics::update(pool, shared.course.id, shared.now).await?;
        }

        if ignore_muted {
            compute_and_save_branch(pool, shared, batch, grading_period, false, false, false, conn.as_deref_mut())
                .await?;
        }

        if update_course_score {
            compute_and_save_branch(pool, shared, batch, None, ignore_muted, false, false, conn.as_deref_mut()).await?;
        }

        Ok(())
    })
}

#[allow(clippy::too_many_arguments)]
fn create_group_sums(
    shared: &SharedData,
    batch: &BatchData<'_>,
    user_id: i64,
    user_subs: Option<&HashMap<i64, &SubmissionCalcRow>>,
    all_completed: bool,
    grading_period_id: Option<i64>,
    ignore_muted: bool,
    ignore_ungraded: bool,
    use_what_if_scores: bool,
) -> Vec<GroupSum> {
    let mut assignments_by_group: HashMap<i64, Vec<&AssignmentCalcRow>> = HashMap::new();
    for a in &shared.assignments {
        let Some(&edd_gp) = batch.edd.get(&(a.id, user_id)) else {
            continue; // not visible to student
        };
        if let Some(gp_id) = grading_period_id {
            if edd_gp != Some(gp_id) {
                continue;
            }
        }
        if let Some(ag_id) = a.assignment_group_id {
            assignments_by_group.entry(ag_id).or_default().push(a);
        }
    }

    shared
        .groups
        .iter()
        .map(|group| {
            let group_assignments = assignments_by_group
                .get(&group.id)
                .map(Vec::as_slice)
                .unwrap_or(&[]);

            let mut raw_items: Vec<GroupSubmission> = group_assignments
                .iter()
                .map(|a| {
                    let mut s = user_subs.and_then(|m| m.get(&a.id).copied());
                    let use_wi = |sub: Option<&SubmissionCalcRow>| {
                        use_what_if_scores && sub.and_then(|x| x.student_entered_score).is_some()
                    };
                    // `ignore_submission?`: never ignore when testing a what-if score
                    if !use_wi(s) && ignore_muted && s.is_none_or(|sub| sub.posted_at.is_none()) {
                        s = None;
                    }
                    // ignore pending_review when ignore_ungraded
                    if ignore_ungraded && s.is_some_and(|sub| sub.workflow_state == "pending_review")
                    {
                        s = None;
                    }
                    let what_if = use_wi(s);
                    GroupSubmission {
                        assignment_id: a.id,
                        submission_id: s.map(|sub| sub.id),
                        score: if what_if {
                            s.and_then(|sub| sub.student_entered_score)
                        } else {
                            s.and_then(|sub| sub.score)
                        },
                        total: a.points_possible.unwrap_or(0.0),
                        excused: if what_if {
                            false
                        } else {
                            s.and_then(|sub| sub.excused).unwrap_or(false)
                        },
                        omit_from_final_grade: a.omit_from_final_grade,
                        has_submission: s.is_some(),
                    }
                })
                .collect();

            if all_completed {
                raw_items.retain(|s| s.has_submission);
            }
            if ignore_ungraded {
                raw_items.retain(|s| s.score.is_some());
            }
            raw_items.retain(|s| !s.excused && !s.omit_from_final_grade);

            let items: Vec<KeptItem> = raw_items
                .into_iter()
                .map(|s| KeptItem {
                    assignment_id: s.assignment_id,
                    submission_id: s.submission_id,
                    score: s.score.unwrap_or(0.0),
                    total: s.total,
                })
                .collect();

            let rules = shared
                .group_rules
                .get(&group.id)
                .cloned()
                .unwrap_or_default();
            let kept = drop_assignments(&items, &rules);

            let kept_aids: HashSet<i64> = kept.iter().map(|k| k.assignment_id).collect();
            let dropped: Vec<i64> = items
                .iter()
                .filter(|s| !kept_aids.contains(&s.assignment_id))
                .filter_map(|s| s.submission_id)
                .collect();

            let kept_empty = kept.is_empty();
            let (score_dec, possible_dec) = kept.iter().fold((0_i128, 0_i128), |(ss, ps), k| {
                (ss + f64_to_dec(k.score), ps + f64_to_dec(k.total))
            });
            let score = dec_to_f64(score_dec);
            let possible = dec_to_f64(possible_dec);
            let grade = if possible > 0.0 {
                Some(ruby_round((score / possible) * 100.0, 2))
            } else {
                None
            };

            GroupSum {
                id: group.id,
                score,
                possible,
                score_dec,
                possible_dec,
                kept_empty,
                weight: group.group_weight.unwrap_or(0.0),
                raw_weight: group.group_weight,
                grade,
                dropped,
            }
        })
        .collect()
}

fn calculate_total_from_group_scores(group_sums: &[GroupSum], percent_weighted: bool) -> TotalScore {
    let mut dropped = Vec::new();
    let mut seen_drop = HashSet::new();
    for gs in group_sums {
        for &id in &gs.dropped {
            if seen_drop.insert(id) {
                dropped.push(id);
            }
        }
    }

    if percent_weighted {
        let relevant: Vec<&GroupSum> = group_sums.iter().filter(|gs| gs.possible > 0.0).collect();
        let mut final_grade = 0.0_f64;
        let mut full_weight_dec: i128 = 0;
        for gs in &relevant {
            final_grade += (gs.score / gs.possible) * gs.weight;
            full_weight_dec += f64_to_dec(gs.weight);
        }
        let full_weight = dec_to_f64(full_weight_dec);
        let rounded = if full_weight == 0.0 {
            None
        } else {
            let scaled = if full_weight < 100.0 {
                (final_grade / full_weight) * 100.0
            } else {
                final_grade
            };
            Some(ruby_round(scaled, 2))
        };
        TotalScore {
            grade: rounded,
            total: rounded,
            possible: None,
            dropped: Some(dropped),
        }
    } else {
        let (total_dec, possible_dec) = group_sums.iter().fold((0_i128, 0_i128), |(m, n), gs| {
            (m + f64_to_dec(gs.score), n + f64_to_dec(gs.possible))
        });
        let total = dec_to_f64(total_dec);
        let possible = dec_to_f64(possible_dec);
        if possible > 0.0 {
            let grade = ruby_round((total / possible) * 100.0, 2);
            TotalScore {
                grade: Some(grade),
                total: Some(total),
                possible: Some(possible),
                dropped: Some(dropped),
            }
        } else {
            TotalScore {
                grade: None,
                total: Some(total),
                possible: None,
                dropped: Some(dropped),
            }
        }
    }
}

fn calculate_total_from_weighted_grading_periods(
    gp_scores: &[PeriodScoreRow],
    gp_weights: &HashMap<i64, f64>,
) -> (TotalScore, TotalScore) {
    let mut curr_weight = 0.0_f64;
    let mut fin_weight = 0.0_f64;
    let mut curr_grade = 0.0_f64;
    let mut fin_grade = 0.0_f64;
    let mut any_current = false;

    for s in gp_scores {
        let w = *gp_weights.get(&s.grading_period_id).unwrap_or(&0.0);
        fin_weight += w;
        if let Some(cs) = s.current_score {
            curr_weight += w;
            curr_grade += cs * (w / 100.0);
            any_current = true;
        }
        fin_grade += s.final_score.unwrap_or(0.0) * (w / 100.0);
    }

    let scale = |score: f64, weight: f64| -> f64 {
        if weight < 100.0 {
            if weight == 0.0 { 0.0 } else { (score * 100.0) / weight }
        } else {
            score
        }
    };

    let c_scaled = scale(curr_grade, curr_weight);
    let c_opt = if c_scaled.abs() < f64::EPSILON && !any_current {
        None
    } else {
        Some(ruby_round(c_scaled, 2))
    };
    let f_opt = Some(ruby_round(scale(fin_grade, fin_weight), 2));

    (
        TotalScore {
            grade: c_opt,
            total: c_opt,
            possible: None,
            dropped: None,
        },
        TotalScore {
            grade: f_opt,
            total: f_opt,
            possible: None,
            dropped: None,
        },
    )
}

fn opt_f64_json(v: Option<f64>) -> String {
    match v {
        None => "null".to_string(),
        Some(x) if !x.is_finite() => "null".to_string(),
        Some(x) => format!("{x}"),
    }
}

fn dropped_json(curr: Option<&[i64]>, fin: Option<&[i64]>) -> String {
    let fmt_list = |xs: Option<&[i64]>| -> String {
        let Some(xs) = xs else {
            return "null".to_string();
        };
        let mut s = String::from("[");
        for (i, x) in xs.iter().enumerate() {
            if i > 0 {
                s.push(',');
            }
            s.push_str(&x.to_string());
        }
        s.push(']');
        s
    };
    format!(
        "{{\"current\":{{\"dropped\":{}}},\"final\":{{\"dropped\":{}}}}}",
        fmt_list(curr),
        fmt_list(fin)
    )
}

#[allow(clippy::too_many_arguments)]
async fn save_scores_in_tx(
    tx: &mut sqlx::PgConnection,
    login_shard: i64,
    active_shard: i64,
    shared: &SharedData,
    enrollments_by_user: &HashMap<i64, Vec<&EnrollmentCalcRow>>,
    grading_period_id: Option<i64>,
    ignore_muted: bool,
    current_updates: &HashMap<i64, TotalScore>,
    final_updates: &HashMap<i64, TotalScore>,
    current_groups: &HashMap<i64, Vec<GroupSum>>,
    final_groups: &HashMap<i64, Vec<GroupSum>>,
) -> Result<(), sqlx::Error> {
    let loc = |id: i64| crate::shards::relative_to(id, login_shard, active_shard);
    let loc_opt = |id: Option<i64>| id.map(loc).transpose();
    let loc_slice = |xs: Option<&[i64]>| -> Result<Option<Vec<i64>>, sqlx::Error> {
        xs.map(|s| s.iter().map(|&v| loc(v)).collect()).transpose()
    };
    let local_gp_id = loc_opt(grading_period_id)?;
    let local_root_account_id = loc(shared.course.root_account_id)?;
    let prefix = if ignore_muted { "" } else { "unposted_" };
    let cs_col = format!("{prefix}current_score");
    let fs_col = format!("{prefix}final_score");
    let cp_col = format!("{prefix}current_points");
    let fp_col = format!("{prefix}final_points");

    // 1. Course or GradingPeriod scores upsert
    let mut rows_json = String::from("[");
    let mut first = true;
    let mut enrollment_ids = Vec::new();
    let mut uids: Vec<i64> = current_updates.keys().copied().collect();
    uids.sort_unstable();

    for uid in &uids {
        let curr = &current_updates[uid];
        let fin = &final_updates[uid];
        if let Some(enrolls) = enrollments_by_user.get(uid) {
            for e in enrolls {
                let le_id = loc(e.id)?;
                enrollment_ids.push(le_id);
                if !first {
                    rows_json.push(',');
                }
                first = false;
                rows_json.push_str(&format!(
                    "[{},{},{},{},{}]",
                    le_id,
                    opt_f64_json(curr.grade),
                    opt_f64_json(fin.grade),
                    opt_f64_json(curr.total),
                    opt_f64_json(fin.total),
                ));
            }
        }
    }
    rows_json.push(']');

    if enrollment_ids.is_empty() {
        return Ok(());
    }

    let conflict_target = if local_gp_id.is_some() {
        "(enrollment_id, grading_period_id) WHERE grading_period_id IS NOT NULL"
    } else {
        "(enrollment_id) WHERE course_score"
    };
    let is_course_score = local_gp_id.is_none();

    let sql = format!(
        "INSERT INTO scores (
            enrollment_id, grading_period_id,
            {cs_col}, {fs_col}, {cp_col}, {fp_col},
            course_score, root_account_id, created_at, updated_at
         )
         SELECT
            e.id AS enrollment_id,
            $1::bigint AS grading_period_id,
            j.cs, j.fs, j.cp, j.fp,
            $2::boolean AS course_score,
            $3::bigint AS root_account_id,
            $4::timestamp AS created_at,
            $4::timestamp AS updated_at
         FROM (
            SELECT (x->>0)::int8 AS enrollment_id,
                   (x->>1)::float8 AS cs,
                   (x->>2)::float8 AS fs,
                   (x->>3)::float8 AS cp,
                   (x->>4)::float8 AS fp
            FROM jsonb_array_elements($5::jsonb) x
         ) j
         INNER JOIN enrollments e ON j.enrollment_id = e.id
         ORDER BY e.id
         ON CONFLICT {conflict_target}
         DO UPDATE SET
            {cs_col} = excluded.{cs_col},
            {fs_col} = excluded.{fs_col},
            {cp_col} = excluded.{cp_col},
            {fp_col} = excluded.{fp_col},
            updated_at = excluded.updated_at,
            root_account_id = excluded.root_account_id,
            workflow_state = COALESCE(NULLIF(excluded.workflow_state, 'deleted'), 'active')
         WHERE
            scores.{cs_col} IS DISTINCT FROM excluded.{cs_col}
            OR scores.{fs_col} IS DISTINCT FROM excluded.{fs_col}
            OR scores.{cp_col} IS DISTINCT FROM excluded.{cp_col}
            OR scores.{fp_col} IS DISTINCT FROM excluded.{fp_col}
            OR scores.root_account_id IS DISTINCT FROM excluded.root_account_id
            OR scores.workflow_state IS DISTINCT FROM COALESCE(NULLIF(excluded.workflow_state, 'deleted'), 'active')"
    );
    sqlx::query(&sql)
        .bind(local_gp_id)
        .bind(is_course_score)
        .bind(local_root_account_id)
        .bind(shared.now)
        .bind(&rows_json)
        .execute(&mut *tx)
        .await
        .map_err(|e| crate::retriable::on(e, COURSE_SCORES_DEADLOCK))?;

    // 2. Course/GP score_metadata (only for posted branch `ignore_muted == true`)
    if ignore_muted {
        let mut meta_entries: Vec<(i64, String)> = Vec::new();
        for uid in &uids {
            let curr = &current_updates[uid];
            let fin = &final_updates[uid];
            let c_drop = loc_slice(curr.dropped.as_deref())?;
            let f_drop = loc_slice(fin.dropped.as_deref())?;
            let details = dropped_json(c_drop.as_deref(), f_drop.as_deref());
            if let Some(enrolls) = enrollments_by_user.get(uid) {
                for e in enrolls {
                    meta_entries.push((loc(e.id)?, details.clone()));
                }
            }
        }
        for (eid, details) in meta_entries {
            let meta_sql = if local_gp_id.is_some() {
                "INSERT INTO score_metadata (score_id, calculation_details, created_at, updated_at)
                 SELECT s.id, CAST($3 AS json), $4, $4
                 FROM scores s
                 WHERE s.enrollment_id = $1 AND s.assignment_group_id IS NULL AND s.grading_period_id = $2
                 ON CONFLICT (score_id) DO UPDATE SET
                   calculation_details = excluded.calculation_details,
                   updated_at = excluded.updated_at
                 WHERE score_metadata.calculation_details #>> '{current,dropped}' IS DISTINCT FROM excluded.calculation_details #>> '{current,dropped}'
                    OR score_metadata.calculation_details #>> '{final,dropped}' IS DISTINCT FROM excluded.calculation_details #>> '{final,dropped}'"
            } else {
                "INSERT INTO score_metadata (score_id, calculation_details, created_at, updated_at)
                 SELECT s.id, CAST($3 AS json), $4, $4
                 FROM scores s
                 WHERE s.enrollment_id = $1 AND s.assignment_group_id IS NULL AND s.course_score IS TRUE AND ($2::bigint IS NULL)
                 ON CONFLICT (score_id) DO UPDATE SET
                   calculation_details = excluded.calculation_details,
                   updated_at = excluded.updated_at
                 WHERE score_metadata.calculation_details #>> '{current,dropped}' IS DISTINCT FROM excluded.calculation_details #>> '{current,dropped}'
                    OR score_metadata.calculation_details #>> '{final,dropped}' IS DISTINCT FROM excluded.calculation_details #>> '{final,dropped}'"
            };
            sqlx::query(meta_sql)
                .bind(eid)
                .bind(local_gp_id)
                .bind(&details)
                .bind(shared.now)
                .execute(&mut *tx)
                .await?;
        }
    }

    // 3. Assignment group scores + metadata (only when grading_period_id is None)
    if local_gp_id.is_none() && !shared.groups.is_empty() {
        let mut ag_rows_json = String::from("[");
        let mut ag_first = true;
        let mut ag_meta: Vec<(i64, i64, String)> = Vec::new();

        for uid in &uids {
            let cg_map: HashMap<i64, &GroupSum> = current_groups
                .get(uid)
                .map(|v| v.iter().map(|g| (g.id, g)).collect())
                .unwrap_or_default();
            let fg_map: HashMap<i64, &GroupSum> = final_groups
                .get(uid)
                .map(|v| v.iter().map(|g| (g.id, g)).collect())
                .unwrap_or_default();
            if let Some(enrolls) = enrollments_by_user.get(uid) {
                for g in &shared.groups {
                    let Some(c) = cg_map.get(&g.id) else { continue };
                    let Some(f) = fg_map.get(&g.id) else { continue };
                    let lg_id = loc(g.id)?;
                    let c_drop = loc_slice(Some(&c.dropped))?;
                    let f_drop = loc_slice(Some(&f.dropped))?;
                    for e in enrolls {
                        let le_id = loc(e.id)?;
                        if !ag_first {
                            ag_rows_json.push(',');
                        }
                        ag_first = false;
                        ag_rows_json.push_str(&format!(
                            "[{},{},{},{},{},{}]",
                            le_id,
                            lg_id,
                            opt_f64_json(c.grade),
                            opt_f64_json(f.grade),
                            opt_f64_json(Some(c.score)),
                            opt_f64_json(Some(f.score)),
                        ));
                        if ignore_muted {
                            ag_meta.push((le_id, lg_id, dropped_json(c_drop.as_deref(), f_drop.as_deref())));
                        }
                    }
                }
            }
        }
        ag_rows_json.push(']');

        if !ag_first {
            let ag_sql = format!(
                "INSERT INTO scores (
                    enrollment_id, assignment_group_id,
                    {cs_col}, {fs_col}, {cp_col}, {fp_col},
                    course_score, root_account_id, created_at, updated_at
                 )
                 SELECT
                    val.enrollment_id, val.assignment_group_id,
                    val.cs, val.fs, val.cp, val.fp,
                    FALSE AS course_score,
                    $1::bigint AS root_account_id,
                    $2::timestamp AS created_at,
                    $2::timestamp AS updated_at
                 FROM (
                    SELECT (x->>0)::int8 AS enrollment_id,
                           (x->>1)::int8 AS assignment_group_id,
                           (x->>2)::float8 AS cs,
                           (x->>3)::float8 AS fs,
                           (x->>4)::float8 AS cp,
                           (x->>5)::float8 AS fp
                    FROM jsonb_array_elements($3::jsonb) x
                 ) val
                 ORDER BY val.assignment_group_id, val.enrollment_id
                 ON CONFLICT (enrollment_id, assignment_group_id) WHERE assignment_group_id IS NOT NULL
                 DO UPDATE SET
                    {cs_col} = excluded.{cs_col},
                    {fs_col} = excluded.{fs_col},
                    {cp_col} = excluded.{cp_col},
                    {fp_col} = excluded.{fp_col},
                    updated_at = excluded.updated_at,
                    root_account_id = excluded.root_account_id,
                    workflow_state = COALESCE(NULLIF(excluded.workflow_state, 'deleted'), 'active')
                 WHERE
                    scores.{cs_col} IS DISTINCT FROM excluded.{cs_col}
                    OR scores.{fs_col} IS DISTINCT FROM excluded.{fs_col}
                    OR scores.{cp_col} IS DISTINCT FROM excluded.{cp_col}
                    OR scores.{fp_col} IS DISTINCT FROM excluded.{fp_col}
                    OR scores.root_account_id IS DISTINCT FROM excluded.root_account_id
                    OR scores.workflow_state IS DISTINCT FROM COALESCE(NULLIF(excluded.workflow_state, 'deleted'), 'active')"
            );
            sqlx::query(&ag_sql)
                .bind(local_root_account_id)
                .bind(shared.now)
                .bind(&ag_rows_json)
                .execute(&mut *tx)
                .await
                .map_err(|e| crate::retriable::on(e, GROUP_SCORES_DEADLOCK))?;

            if ignore_muted && !ag_meta.is_empty() {
                // one statement in score id order, as Rails writes them, so
                // new rows take their ids in the same order
                let (eids, rest): (Vec<i64>, Vec<(i64, String)>) =
                    ag_meta.into_iter().map(|(e, g, d)| (e, (g, d))).unzip();
                let (gids, details): (Vec<i64>, Vec<String>) = rest.into_iter().unzip();
                sqlx::query(
                    "INSERT INTO score_metadata (score_id, calculation_details, created_at, updated_at)
                     SELECT s.id, CAST(v.details AS json), $4, $4
                     FROM unnest($1::bigint[], $2::bigint[], $3::text[]) AS v(enrollment_id, assignment_group_id, details)
                     JOIN scores s ON s.enrollment_id = v.enrollment_id AND s.assignment_group_id = v.assignment_group_id
                     ORDER BY s.id
                     ON CONFLICT (score_id) DO UPDATE SET
                       calculation_details = excluded.calculation_details,
                       updated_at = excluded.updated_at
                     WHERE score_metadata.calculation_details #>> '{current,dropped}' IS DISTINCT FROM excluded.calculation_details #>> '{current,dropped}'
                        OR score_metadata.calculation_details #>> '{final,dropped}' IS DISTINCT FROM excluded.calculation_details #>> '{final,dropped}'",
                )
                .bind(&eids)
                .bind(&gids)
                .bind(&details)
                .bind(shared.now)
                .execute(&mut *tx)
                .await
                .map_err(|e| crate::retriable::on(e, GROUP_SCORES_DEADLOCK))?;
            }
        }
    }

    Ok(())
}

/// `save_course_and_grading_period_scores`' `rescue ActiveRecord::Deadlocked`.
const COURSE_SCORES_DEADLOCK: &[(&str, &str)] =
    &[(crate::retriable::DEADLOCK, "Deadlock in upserting course or grading period scores")];
/// `save_assignment_group_scores`' `rescue ActiveRecord::Deadlocked`.
const GROUP_SCORES_DEADLOCK: &[(&str, &str)] =
    &[(crate::retriable::DEADLOCK, "Deadlock in upserting assignment group scores")];

/// Active submission belonging to `user_id` for `WhatIfGradesApiController#update`.
pub async fn what_if_submission_lookup(
    pool: &PgPool,
    submission_id: i64,
    user_id: i64,
) -> Result<Option<(i64, i64, String)>, sqlx::Error> {
    sqlx::query_as(
        "SELECT s.id, a.context_id, a.workflow_state
         FROM submissions s
         INNER JOIN assignments a ON a.id = s.assignment_id
         WHERE s.id = $1 AND s.user_id = $2 AND s.workflow_state <> 'deleted'",
    )
    .bind(submission_id)
    .bind(user_id)
    .fetch_optional(pool)
    .await
}

pub async fn course_root_account_id(
    pool: &PgPool,
    course_id: i64,
) -> Result<Option<i64>, sqlx::Error> {
    sqlx::query_scalar("SELECT root_account_id FROM courses WHERE id = $1")
        .bind(course_id)
        .fetch_optional(pool)
        .await
}

/// `submission.update_column(:student_entered_score, score)` — does NOT touch `updated_at`.
pub async fn set_student_entered_score(
    pool: &PgPool,
    submission_id: i64,
    score: Option<f64>,
) -> Result<(), sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, submission_id).await?;
    sqlx::query("UPDATE submissions SET student_entered_score = $2 WHERE id = $1")
        .bind(scope.stored(submission_id)?)
        .bind(score)
        .execute(&mut *scope.tx)
        .await?;
    scope.tx.commit().await
}

/// `Submission.where(user:, course:).update_all(student_entered_score: nil, updated_at: now)`.
pub async fn reset_student_entered_scores(
    pool: &PgPool,
    user_id: i64,
    course_id: i64,
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, course_id).await?;
    sqlx::query(
        "UPDATE submissions SET student_entered_score = NULL, updated_at = $3
         WHERE user_id = $1 AND course_id = $2",
    )
    .bind(scope.stored(user_id)?)
    .bind(scope.stored(course_id)?)
    .bind(now)
    .execute(&mut *scope.tx)
    .await?;
    scope.tx.commit().await
}

#[cfg(test)]
mod tests {
    #[test]
    fn decimal_sums_like_bigdecimal() {
        use super::{dec_to_f64, f64_to_dec};
        // Ruby: (6.666636363636364.to_d + 0.to_d).to_f, (0.1.to_d + 0.2.to_d).to_f
        assert_eq!(dec_to_f64(f64_to_dec(6.666636363636364)), 6.666636363636364);
        assert_eq!(dec_to_f64(f64_to_dec(0.1) + f64_to_dec(0.2)), 0.3);
        assert_eq!(dec_to_f64(f64_to_dec(-2.5) + f64_to_dec(1.25)), -1.25);
        assert_eq!(dec_to_f64(f64_to_dec(123456.78901234568)), 123456.78901234568);
    }

    use super::*;

    #[test]
    fn test_drop_rules_basic_and_never_drop() {
        let items = vec![
            KeptItem { assignment_id: 1, submission_id: Some(10), score: 5.0, total: 10.0 },
            KeptItem { assignment_id: 2, submission_id: Some(20), score: 9.0, total: 10.0 },
            KeptItem { assignment_id: 3, submission_id: Some(30), score: 8.0, total: 10.0 },
        ];
        let rules = GroupRules { drop_lowest: 1, drop_highest: 0, never_drop: vec![] };
        let kept = drop_assignments(&items, &rules);
        assert_eq!(kept.len(), 2);
        assert!(kept.iter().any(|k| k.assignment_id == 2));
        assert!(kept.iter().any(|k| k.assignment_id == 3));

        let rules_nd = GroupRules { drop_lowest: 1, drop_highest: 0, never_drop: vec![1] };
        let kept_nd = drop_assignments(&items, &rules_nd);
        assert_eq!(kept_nd.len(), 2);
        assert!(kept_nd.iter().any(|k| k.assignment_id == 1));
        assert!(kept_nd.iter().any(|k| k.assignment_id == 2));
    }

    #[test]
    fn test_drop_rules_different_point_values() {
        // 0/10 vs 5/100: dropping 5/100 yields 100/110 = 90.91%, dropping 0/10 yields 105/200 = 52.5%
        let items = vec![
            KeptItem { assignment_id: 1, submission_id: Some(1), score: 0.0, total: 10.0 },
            KeptItem { assignment_id: 2, submission_id: Some(2), score: 5.0, total: 100.0 },
            KeptItem { assignment_id: 3, submission_id: Some(3), score: 100.0, total: 100.0 },
        ];
        let rules = GroupRules { drop_lowest: 1, drop_highest: 0, never_drop: vec![] };
        let kept = drop_assignments(&items, &rules);
        let mut ids: Vec<i64> = kept.iter().map(|k| k.assignment_id).collect();
        ids.sort_unstable();
        assert_eq!(ids, vec![1, 3]);
    }

    #[test]
    fn test_late_policy_math() {
        let d = late_policy_points_deducted(true, 10.0, "day", true, 50.0, Some(80.0), 100.0, 2.5 * 86400.0, "points");
        assert!((d - 30.0).abs() < 1e-9);
        // Capped by minimum percent 50%: score 80 -> min 50 -> max deduct 30 even if 5 days late
        let d_cap = late_policy_points_deducted(true, 10.0, "day", true, 50.0, Some(80.0), 100.0, 5.0 * 86400.0, "points");
        assert!((d_cap - 30.0).abs() < 1e-9);
    }
}
