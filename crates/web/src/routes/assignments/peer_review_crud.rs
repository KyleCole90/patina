//! `PeerReview::PeerReviewCreatorService`, `PeerReview::PeerReviewUpdaterService`,
//! and `PeerReview::DateOverriderService` parity for `AssignmentsApiController#{create,update}`.

use std::collections::{HashMap, HashSet};

use canvas_db::assignments_store as store;
use canvas_db::serializer_assignment_rows as adb;
use chrono::NaiveDateTime;

use super::overrides::PlannedParentOverride;
use super::{
    all_day_interpretation, fancy_midnight, param_to_bool, parse_iso8601_utc, random_uuid_v4,
};
use crate::api::{Fallback, Param};

/// Ruby `String#to_f` / `Numeric#to_f` for `points_possible` assignment cast.
pub(super) fn ruby_to_f64(p: &Param) -> f64 {
    let Some(raw) = p.text() else {
        return 0.0;
    };
    let s = raw.trim_start();
    let bytes = s.as_bytes();
    let mut i = 0;
    if i < bytes.len() && (bytes[i] == b'+' || bytes[i] == b'-') {
        i += 1;
    }
    let start_digits = i;
    while i < bytes.len() && bytes[i].is_ascii_digit() {
        i += 1;
    }
    if i < bytes.len() && bytes[i] == b'.' && i + 1 < bytes.len() && bytes[i + 1].is_ascii_digit() {
        i += 1;
        while i < bytes.len() && bytes[i].is_ascii_digit() {
            i += 1;
        }
    }
    if i == start_digits {
        return 0.0;
    }
    let exp_start = i;
    if i < bytes.len() && (bytes[i] == b'e' || bytes[i] == b'E') {
        i += 1;
        if i < bytes.len() && (bytes[i] == b'+' || bytes[i] == b'-') {
            i += 1;
        }
        let d0 = i;
        while i < bytes.len() && bytes[i].is_ascii_digit() {
            i += 1;
        }
        if i == d0 {
            i = exp_start;
        }
    }
    s[..i].parse::<f64>().unwrap_or(0.0)
}

fn ruby_to_i64(p: &Param) -> i64 {
    match p.text() {
        Some(s) => crate::api::paginate::ruby_to_i128(s) as i64,
        None => 0,
    }
}

#[derive(Debug, Clone, PartialEq)]
pub(super) enum FieldUpdate<T> {
    NotProvided,
    Set(T),
}

impl<T> FieldUpdate<T> {
    pub(super) fn is_set(&self) -> bool {
        matches!(self, Self::Set(_))
    }
}

#[derive(Debug, Clone)]
pub(super) struct ParsedPrParams {
    pub(super) points_possible: FieldUpdate<Option<f64>>,
    pub(super) grading_type: FieldUpdate<Option<String>>,
    pub(super) due_at: FieldUpdate<Option<NaiveDateTime>>,
    pub(super) unlock_at: FieldUpdate<Option<NaiveDateTime>>,
    pub(super) lock_at: FieldUpdate<Option<NaiveDateTime>>,
    pub(super) overrides: Option<Vec<RawPrOverride>>,
}

#[derive(Debug, Clone)]
pub(super) struct RawPrOverride {
    pub(super) id: Option<i64>,
    pub(super) set_type: Option<String>,
    pub(super) set_id: Option<i64>,
    pub(super) student_ids: Option<Vec<i64>>,
    pub(super) due_at: FieldUpdate<Option<NaiveDateTime>>,
    pub(super) unlock_at: FieldUpdate<Option<NaiveDateTime>>,
    pub(super) lock_at: FieldUpdate<Option<NaiveDateTime>>,
    pub(super) unassign_item: Option<bool>,
}

/// Parse `assignment[peer_review]` matching `Api::V1::Assignment#prepare_peer_review_params`
/// and `PeerReview::DateOverriderService#format_overrides`.
pub(super) fn parse_peer_review_params(raw: Option<&Param>) -> Result<ParsedPrParams, PrPlanError> {
    let mut out = ParsedPrParams {
        points_possible: FieldUpdate::NotProvided,
        grading_type: FieldUpdate::NotProvided,
        due_at: FieldUpdate::NotProvided,
        unlock_at: FieldUpdate::NotProvided,
        lock_at: FieldUpdate::NotProvided,
        overrides: None,
    };
    let Some(param) = raw else {
        return Ok(out);
    };
    if matches!(param, Param::Null) {
        return Ok(out);
    }
    let Param::Hash(h) = param else {
        return Err(PrPlanError::Raised(
            "NoMethodError",
            format!("undefined method 'key?' for {}", crate::api::raised::receiver(param)),
        ));
    };

    if let Some(v) = h.get("points_possible") {
        match v {
            Param::Null => out.points_possible = FieldUpdate::Set(None),
            p if p.text().is_none_or(|s| s.trim().is_empty()) => {}
            p => {
                let n = ruby_to_f64(p);
                if n.is_nan() || n < 0.0 {
                    return Err(PrPlanError::ModelInvalid(
                        "Validation failed: Points possible The value of possible points for this assignment must be zero or greater.",
                    ));
                }
                if n >= 1_000_000_000.0 {
                    return Err(PrPlanError::ModelInvalid(
                        "Validation failed: Points possible must be less than 1000000000",
                    ));
                }
                out.points_possible = FieldUpdate::Set(Some(n));
            }
        }
    }

    if let Some(v) = h.get("grading_type") {
        match v {
            Param::Null => out.grading_type = FieldUpdate::Set(None),
            p => match p.text() {
                None | Some("") => {}
                Some("not_graded") => {
                    return Err(PrPlanError::Invalid(
                        "Peer review sub assignments cannot have a not_graded grading type".into(),
                    ));
                }
                Some(s)
                    if matches!(
                        s,
                        "pass_fail" | "percent" | "letter_grade" | "gpa_scale" | "points"
                    ) =>
                {
                    out.grading_type = FieldUpdate::Set(Some(s.to_string()));
                }
                Some(_) => {
                    return Err(PrPlanError::ModelInvalid(
                        "Validation failed: Grading type is not included in the list",
                    ));
                }
            },
        }
    }

    let parse_date_field = |key: &str| -> Result<FieldUpdate<Option<NaiveDateTime>>, PrPlanError> {
        let Some(v) = h.get(key) else {
            return Ok(FieldUpdate::NotProvided);
        };
        match v {
            Param::Null => Ok(FieldUpdate::Set(None)),
            p => match p.text() {
                None | Some("") => Ok(FieldUpdate::NotProvided),
                Some(s) => parse_iso8601_utc(s)
                    .map(|dt| FieldUpdate::Set(Some(dt)))
                    .ok_or_else(|| PrPlanError::Invalid(format!("Invalid datetime format for {key}"))),
            },
        }
    };
    out.due_at = parse_date_field("due_at")?;
    out.unlock_at = parse_date_field("unlock_at")?;
    out.lock_at = parse_date_field("lock_at")?;

    if let Some(ov_param) = h.get("peer_review_overrides") {
        match ov_param {
            Param::Null => out.overrides = None,
            Param::List(items) => {
                let mut parsed = Vec::new();
                for item in items {
                    if matches!(item, Param::Null)
                        || item.text().is_some_and(|s| s.trim().is_empty())
                    {
                        continue;
                    }
                    let Param::Hash(oh) = item else {
                        return Err(PrPlanError::Raised(
                            "TypeError",
                            "no implicit conversion of Symbol into Integer".into(),
                        ));
                    };
                    parsed.push(parse_raw_pr_override(oh)?);
                }
                out.overrides = Some(parsed);
            }
            other => {
                return Err(PrPlanError::Raised(
                    "NoMethodError",
                    format!(
                        "undefined method 'filter_map' for {}",
                        crate::api::raised::receiver(other)
                    ),
                ));
            }
        }
    }

    Ok(out)
}

fn parse_raw_pr_override(
    h: &indexmap::IndexMap<String, Param>,
) -> Result<RawPrOverride, PrPlanError> {
    let parse_opt_i64 = |key: &str| -> Option<i64> {
        match h.get(key) {
            None | Some(Param::Null) => None,
            Some(p) => match p.text() {
                None | Some("") => None,
                Some(_) => Some(ruby_to_i64(p)),
            },
        }
    };

    let parse_date_key = |key: &str| -> Result<FieldUpdate<Option<NaiveDateTime>>, PrPlanError> {
        let Some(v) = h.get(key) else {
            return Ok(FieldUpdate::NotProvided);
        };
        match v {
            Param::Null => Ok(FieldUpdate::Set(None)),
            p => match p.text() {
                None | Some("") => Ok(FieldUpdate::Set(None)),
                Some(s) => parse_iso8601_utc(s)
                    .map(|dt| FieldUpdate::Set(Some(dt)))
                    .ok_or_else(|| PrPlanError::Invalid(format!("Invalid datetime format for {key}"))),
            },
        }
    };

    let parse_sids = |v: &Param| -> Vec<i64> {
        match v {
            Param::List(items) => items.iter().map(ruby_to_i64).collect(),
            p => match p.text() {
                None | Some("") => vec![],
                Some(_) => vec![ruby_to_i64(p)],
            },
        }
    };

    let id = parse_opt_i64("id");
    let due_at = parse_date_key("due_at")?;
    let unlock_at = parse_date_key("unlock_at")?;
    let lock_at = parse_date_key("lock_at")?;
    let unassign_item = h.get("unassign_item").map(param_to_bool);

    let raw_set_type = h
        .get("set_type")
        .and_then(Param::text)
        .filter(|s| !s.trim().is_empty())
        .map(str::to_string);
    let raw_sec_id = parse_opt_i64("course_section_id");
    let raw_grp_id = parse_opt_i64("group_id");
    let raw_crs_id = parse_opt_i64("course_id");
    let raw_sids = match h.get("student_ids") {
        None | Some(Param::Null) => None,
        Some(v) => {
            let list = parse_sids(v);
            if list.is_empty() {
                None
            } else {
                Some(list)
            }
        }
    };

    let needs_formatting = raw_sec_id.is_some()
        || raw_grp_id.is_some()
        || raw_crs_id.is_some()
        || (raw_sids.is_some() && raw_set_type.is_none());

    let (set_type, set_id, student_ids) = if needs_formatting {
        if let Some(sid) = raw_sec_id {
            (Some("CourseSection".into()), Some(sid), None)
        } else if let Some(sids) = raw_sids {
            (Some("ADHOC".into()), None, Some(sids))
        } else if let Some(gid) = raw_grp_id {
            (Some("Group".into()), Some(gid), None)
        } else if let Some(cid) = raw_crs_id {
            (Some("Course".into()), Some(cid), None)
        } else {
            (raw_set_type, parse_opt_i64("set_id"), raw_sids)
        }
    } else {
        (raw_set_type, parse_opt_i64("set_id"), raw_sids)
    };

    Ok(RawPrOverride {
        id,
        set_type,
        set_id,
        student_ids,
        due_at,
        unlock_at,
        lock_at,
        unassign_item,
    })
}

/// Why [`plan_peer_review_sync`] refused: a `PeerReview::PeerReviewError`,
/// an `ActiveRecord::RecordInvalid` on the sub-assignment, a 404 missing section,
/// a Ruby exception before any write, or a DB error.
#[derive(Debug)]
pub(super) enum PrPlanError {
    Db(Fallback),
    Invalid(String),
    ModelInvalid(&'static str),
    NotFound,
    Raised(&'static str, String),
}

impl From<canvas_db::Error> for PrPlanError {
    fn from(e: canvas_db::Error) -> Self {
        PrPlanError::Db(e.into())
    }
}

/// `validate_peer_review_dates`: `unlock_at <= due_at <= lock_at`.
fn validate_pr_dates(
    due_at: Option<NaiveDateTime>,
    unlock_at: Option<NaiveDateTime>,
    lock_at: Option<NaiveDateTime>,
) -> Result<(), &'static str> {
    if let (Some(d), Some(u)) = (due_at, unlock_at) {
        if d < u {
            return Err("Due date cannot be before available from date");
        }
    }
    if let (Some(d), Some(l)) = (due_at, lock_at) {
        if d > l {
            return Err("Due date cannot be after until date");
        }
    }
    if let (Some(u), Some(l)) = (unlock_at, lock_at) {
        if u > l {
            return Err("Available from date cannot be after until date");
        }
    }
    Ok(())
}

/// `validate_dates_within_parent_boundaries(is_override:)`.
fn validate_dates_within_parent(
    parent_unlock: Option<NaiveDateTime>,
    parent_due: Option<NaiveDateTime>,
    parent_lock: Option<NaiveDateTime>,
    child_unlock: Option<NaiveDateTime>,
    child_due: Option<NaiveDateTime>,
    child_lock: Option<NaiveDateTime>,
    is_override: bool,
) -> Result<(), &'static str> {
    if let (Some(pu), Some(pd)) = (parent_unlock, parent_due) {
        if pu > pd {
            return Err(if is_override {
                "Parent override due date cannot be before parent override available from date"
            } else {
                "Assignment due date cannot be before assignment available from date"
            });
        }
    }
    if let Some(pd) = parent_due {
        if let Some(cu) = child_unlock {
            if pd > cu {
                return Err(if is_override {
                    "Peer review override available from date cannot be before parent override due date"
                } else {
                    "Peer review available from date cannot be before assignment due date"
                });
            }
        }
    } else if let (Some(pu), Some(cu)) = (parent_unlock, child_unlock) {
        if pu > cu {
            return Err(if is_override {
                "Peer review override available from date cannot be before parent override available from date"
            } else {
                "Peer review available from date cannot be before assignment available from date"
            });
        }
    }
    if let (Some(pu), Some(cd)) = (parent_unlock, child_due) {
        if pu > cd {
            return Err(if is_override {
                "Peer review override due date cannot be before parent override available from date"
            } else {
                "Peer review due date cannot be before assignment available from date"
            });
        }
    }
    if let (Some(pd), Some(cd)) = (parent_due, child_due) {
        if pd > cd {
            return Err(if is_override {
                "Peer review override due date cannot be before parent override due date"
            } else {
                "Peer review due date cannot be before assignment due date"
            });
        }
    }
    if let (Some(cd), Some(pl)) = (child_due, parent_lock) {
        if cd > pl {
            return Err(if is_override {
                "Peer review override due date cannot be after parent override until date"
            } else {
                "Peer review due date cannot be after assignment until date"
            });
        }
    }
    if let (Some(cl), Some(pl)) = (child_lock, parent_lock) {
        if cl > pl {
            return Err(if is_override {
                "Peer review override until date cannot be after parent override until date"
            } else {
                "Peer review until date cannot be after assignment until date"
            });
        }
    }
    Ok(())
}

pub(crate) fn generate_peer_review_title(parent_title: &str, peer_review_count: Option<i32>) -> String {
    match peer_review_count {
        Some(c) if c > 0 => format!("{parent_title} Peer Review ({c})"),
        _ => format!("{parent_title} Peer Review"),
    }
}

fn title_from_student_count(n: usize) -> String {
    if n == 0 {
        "No Students".into()
    } else if n == 1 {
        "1 student".into()
    } else {
        format!("{n} students")
    }
}

#[derive(Debug, Clone)]
pub(super) struct PlannedPrOverrideOp {
    /// Existing override ID when updating; `None` when creating.
    pub(super) existing_id: Option<i64>,
    pub(super) existing_row: Option<adb::AssignmentOverride>,
    pub(super) set_type: String,
    pub(super) set_id: Option<i64>,
    pub(super) student_ids: Option<Vec<i64>>,
    pub(super) title: String,
    pub(super) due_at: FieldUpdate<Option<NaiveDateTime>>,
    pub(super) unlock_at: FieldUpdate<Option<NaiveDateTime>>,
    pub(super) lock_at: FieldUpdate<Option<NaiveDateTime>>,
    pub(super) unassign_item: bool,
}

#[derive(Debug, Clone)]
pub(super) struct PlannedPrOverrides {
    pub(super) to_delete: Vec<i64>,
    pub(super) to_update: Vec<PlannedPrOverrideOp>,
    pub(super) to_create: Vec<PlannedPrOverrideOp>,
}

impl PlannedPrOverrides {
    pub(super) fn affected_count(&self) -> usize {
        self.to_delete.len() + self.to_update.len() + self.to_create.len()
    }
}

#[derive(Debug, Clone)]
pub(super) struct PlannedPeerReviewSync {
    pub(super) mode: PeerReviewSyncMode,
    pub(super) points_possible: Option<f64>,
    pub(super) grading_type: String,
    pub(super) due_at: Option<NaiveDateTime>,
    pub(super) unlock_at: Option<NaiveDateTime>,
    pub(super) lock_at: Option<NaiveDateTime>,
    pub(super) overrides: Option<PlannedPrOverrides>,
}

#[derive(Debug, Clone)]
pub(super) enum PeerReviewSyncMode {
    Create,
    Update(Box<store::PeerReviewSubFullRow>),
}

pub(super) struct ParentSnapshotForPr<'a> {
    pub(super) course_id: i64,
    pub(super) account_id: i64,
    pub(super) submission_types: &'a str,
    pub(super) group_category_id: Option<i64>,
    pub(super) due_at: Option<NaiveDateTime>,
    pub(super) unlock_at: Option<NaiveDateTime>,
    pub(super) lock_at: Option<NaiveDateTime>,
}

/// Validate and plan `PeerReviewSubAssignment` create/update and `peer_review_overrides`
/// BEFORE any DB write occurs. Any validation error falls back to Rails.
pub(super) async fn plan_peer_review_sync(
    pool: &canvas_db::PgPool,
    parent: &ParentSnapshotForPr<'_>,
    existing_sub: Option<store::PeerReviewSubFullRow>,
    parsed: &ParsedPrParams,
    parent_overrides_after_sync: &[PlannedParentOverride],
) -> Result<PlannedPeerReviewSync, PrPlanError> {
    // `validate_assignment_submission_types`
    if parent.submission_types == "external_tool" {
        return Err(PrPlanError::Invalid("Peer reviews cannot be used with External Tool assignments".into()));
    }
    if parent.submission_types == "discussion_topic" {
        return Err(PrPlanError::Invalid("Peer reviews cannot be used with Discussion Topic assignments".into()));
    }

    // Validate base peer review dates (only if at least one date field was explicitly provided).
    if parsed.due_at.is_set() || parsed.unlock_at.is_set() || parsed.lock_at.is_set() {
        let d = match parsed.due_at {
            FieldUpdate::Set(v) => v,
            FieldUpdate::NotProvided => None,
        };
        let u = match parsed.unlock_at {
            FieldUpdate::Set(v) => v,
            FieldUpdate::NotProvided => None,
        };
        let l = match parsed.lock_at {
            FieldUpdate::Set(v) => v,
            FieldUpdate::NotProvided => None,
        };
        validate_pr_dates(d, u, l).map_err(|m| PrPlanError::Invalid(m.into()))?;
        validate_dates_within_parent(parent.unlock_at, parent.due_at, parent.lock_at, u, d, l, false)
            .map_err(|m| PrPlanError::Invalid(m.into()))?;
    }

    let (mode, eff_points, eff_gt, eff_due, eff_unlock, eff_lock, existing_pr_ovs) =
        match existing_sub {
            None => {
                let pts = match parsed.points_possible {
                    FieldUpdate::Set(v) => v,
                    FieldUpdate::NotProvided => None,
                };
                let gt = match &parsed.grading_type {
                    FieldUpdate::Set(Some(s)) => s.clone(),
                    _ => "points".to_string(),
                };
                let d = match parsed.due_at {
                    FieldUpdate::Set(v) => v,
                    FieldUpdate::NotProvided => None,
                };
                let u = match parsed.unlock_at {
                    FieldUpdate::Set(v) => v,
                    FieldUpdate::NotProvided => None,
                };
                let l = match parsed.lock_at {
                    FieldUpdate::Set(v) => v,
                    FieldUpdate::NotProvided => None,
                };
                (PeerReviewSyncMode::Create, pts, gt, d, u, l, vec![])
            }
            Some(ex) => {
                let pts = match parsed.points_possible {
                    FieldUpdate::Set(v) => v,
                    FieldUpdate::NotProvided => ex.points_possible,
                };
                let gt = match &parsed.grading_type {
                    FieldUpdate::Set(Some(s)) => s.clone(),
                    FieldUpdate::Set(None) => "points".to_string(),
                    FieldUpdate::NotProvided => {
                        ex.grading_type.clone().unwrap_or_else(|| "points".to_string())
                    }
                };
                let d = match parsed.due_at {
                    FieldUpdate::Set(v) => v,
                    FieldUpdate::NotProvided => ex.due_at,
                };
                let u = match parsed.unlock_at {
                    FieldUpdate::Set(v) => v,
                    FieldUpdate::NotProvided => ex.unlock_at,
                };
                let l = match parsed.lock_at {
                    FieldUpdate::Set(v) => v,
                    FieldUpdate::NotProvided => ex.lock_at,
                };
                let ex_ovs = store::all_active_overrides_for_assignment(pool, ex.id).await?;
                (PeerReviewSyncMode::Update(Box::new(ex)), pts, gt, d, u, l, ex_ovs)
            }
        };

    let planned_overrides = if let Some(ref raw_ovs) = parsed.overrides {
        let ex_by_id: HashMap<i64, adb::AssignmentOverride> = existing_pr_ovs
            .iter()
            .cloned()
            .map(|o| (o.id, o))
            .collect();

        let update_ids: HashSet<i64> = raw_ovs.iter().filter_map(|o| o.id).collect();
        let to_delete: Vec<i64> = existing_pr_ovs
            .iter()
            .map(|o| o.id)
            .filter(|id| !update_ids.contains(id))
            .collect();

        let mut to_update = Vec::new();
        let mut to_create = Vec::new();

        // Check differentiation tag enablement lazily if any Group override appears.
        let mut allow_tags_cached: Option<bool> = None;

        for raw in raw_ovs {
            let d = match raw.due_at {
                FieldUpdate::Set(v) => v,
                FieldUpdate::NotProvided => None,
            };
            let u = match raw.unlock_at {
                FieldUpdate::Set(v) => v,
                FieldUpdate::NotProvided => None,
            };
            let l = match raw.lock_at {
                FieldUpdate::Set(v) => v,
                FieldUpdate::NotProvided => None,
            };
            let ex_row = if let Some(oid) = raw.id {
                if raw.set_type.is_none() {
                    Some(
                        ex_by_id
                            .get(&oid)
                            .cloned()
                            .ok_or_else(|| PrPlanError::Invalid("Override does not exist".into()))?,
                    )
                } else {
                    ex_by_id.get(&oid).cloned()
                }
            } else {
                None
            };

            let set_type = match (&raw.set_type, &ex_row) {
                (Some(st), _) => st.clone(),
                (None, Some(ex)) => ex
                    .set_type
                    .clone()
                    .ok_or_else(|| PrPlanError::Invalid("Set type is required".into()))?,
                (None, None) => return Err(PrPlanError::Invalid("Set type is required".into())),
            };

            if !matches!(set_type.as_str(), "ADHOC" | "CourseSection" | "Group" | "Course") {
                return Err(PrPlanError::Invalid(format!(
                    "Set type '{set_type}' is not supported. Supported types are: ADHOC, CourseSection, Group, Course"
                )));
            }

            validate_pr_dates(d, u, l).map_err(|m| PrPlanError::Invalid(m.into()))?;

            if raw.id.is_some()
                && ex_row.as_ref().is_none_or(|ex| ex.set_type.as_deref() != Some(set_type.as_str()))
            {
                return Err(PrPlanError::Invalid("Override does not exist".into()));
            }

            let (resolved_set_id, resolved_sids, resolved_title, parent_ov) = match set_type
                .as_str()
            {
                "CourseSection" => {
                    let sid = raw
                        .set_id
                        .or_else(|| ex_row.as_ref().and_then(|e| e.set_id))
                        .ok_or_else(|| PrPlanError::Invalid("Set id is required".into()))?;
                    let sec = store::find_active_section(pool, sid, Some(parent.course_id))
                        .await?
                        .ok_or(PrPlanError::NotFound)?;
                    let pov = parent_overrides_after_sync
                        .iter()
                        .find(|p| p.set_type == "CourseSection" && p.set_id == Some(sid))
                        .ok_or_else(|| {
                            PrPlanError::Invalid(format!(
                                "Parent assignment Section override not found for section {sid}"
                            ))
                        })?;
                    (Some(sid), None, sec.name, pov)
                }
                "Course" => {
                    let cid = parent.course_id;
                    let cname = store::course_name_by_id(pool, cid)
                        .await?
                        .unwrap_or_else(|| "Course".into());
                    let pov = parent_overrides_after_sync
                        .iter()
                        .find(|p| p.set_type == "Course" && p.set_id == Some(cid))
                        .ok_or_else(|| {
                            PrPlanError::Invalid(format!(
                                "Parent assignment Course override not found for course {cid}"
                            ))
                        })?;
                    (Some(cid), None, cname, pov)
                }
                "Group" => {
                    let gid = raw
                        .set_id
                        .or_else(|| ex_row.as_ref().and_then(|e| e.set_id))
                        .ok_or_else(|| PrPlanError::Invalid("Set id is required".into()))?;
                    let allow_tags = match allow_tags_cached {
                        Some(v) => v,
                        None => {
                            let chain = canvas_db::page_env_store::account_chain_settings(
                                pool,
                                parent.account_id,
                            )
                            .await?;
                            let v = crate::page::env_helpers::account_inherited_bool(
                                &chain,
                                "allow_assign_to_differentiation_tags",
                                false,
                            );
                            allow_tags_cached = Some(v);
                            v
                        }
                    };
                    let grp_opt = store::find_active_group_for_course(pool, gid, Some(parent.course_id)).await?;
                    let is_diff_tag = allow_tags && grp_opt.as_ref().is_some_and(|g| g.non_collaborative);
                    if !is_diff_tag && parent.group_category_id.is_none() {
                        return Err(PrPlanError::Invalid(
                            "Must be a group assignment to create group overrides".into(),
                        ));
                    }
                    let grp = match grp_opt {
                        Some(g) if is_diff_tag => g,
                        Some(g) if !g.non_collaborative && g.group_category_id == parent.group_category_id => g,
                        _ => return Err(PrPlanError::Invalid("Group does not exist".into())),
                    };
                    let pov = parent_overrides_after_sync
                        .iter()
                        .find(|p| p.set_type == "Group" && p.set_id == Some(gid))
                        .ok_or_else(|| {
                            PrPlanError::Invalid(format!(
                                "Parent assignment Group override not found for group {gid}"
                            ))
                        })?;
                    (
                        Some(gid),
                        None,
                        grp.name.unwrap_or_else(|| "Group".into()),
                        pov,
                    )
                }
                "ADHOC" => {
                    let raw_sids: Vec<i64> = match &raw.student_ids {
                        Some(list) => list.clone(),
                        None => {
                            if let Some(ref ex) = ex_row {
                                adb::override_students(pool, &[ex.id])
                                    .await?
                                    .into_iter()
                                    .map(|r| r.user_id)
                                    .collect()
                            } else {
                                vec![]
                            }
                        }
                    };
                    if raw_sids.is_empty() {
                        return Err(PrPlanError::Invalid("Student ids are required".into()));
                    }
                    let mut valid_sids =
                        store::course_all_student_ids_matching(pool, parent.course_id, &raw_sids)
                            .await?;
                    valid_sids.sort();
                    valid_sids.dedup();
                    if valid_sids.is_empty() {
                        return Err(PrPlanError::Invalid("Student ids are not in course".into()));
                    }
                    let pov = parent_overrides_after_sync
                        .iter()
                        .find(|p| p.set_type == "ADHOC" && p.student_ids == valid_sids)
                        .ok_or_else(|| {
                            let s = valid_sids
                                .iter()
                                .map(i64::to_string)
                                .collect::<Vec<_>>()
                                .join(", ");
                            PrPlanError::Invalid(format!(
                                "Parent assignment ADHOC override not found for students {s}"
                            ))
                        })?;
                    let title = title_from_student_count(valid_sids.len());
                    (None, Some(valid_sids), title, pov)
                }
                _ => unreachable!("set_type validated above"),
            };

            validate_dates_within_parent(
                parent_ov.unlock_at,
                parent_ov.due_at,
                parent_ov.lock_at,
                u,
                d,
                l,
                true,
            )
            .map_err(|m| PrPlanError::Invalid(m.into()))?;

            let op = PlannedPrOverrideOp {
                existing_id: raw.id,
                existing_row: ex_row.clone(),
                set_type,
                set_id: resolved_set_id,
                student_ids: resolved_sids,
                title: resolved_title,
                due_at: raw.due_at.clone(),
                unlock_at: raw.unlock_at.clone(),
                lock_at: raw.lock_at.clone(),
                unassign_item: raw
                    .unassign_item
                    .unwrap_or_else(|| ex_row.as_ref().is_some_and(|e| e.unassign_item)),
            };
            if raw.id.is_some() {
                to_update.push(op);
            } else {
                to_create.push(op);
            }
        }

        Some(PlannedPrOverrides {
            to_delete,
            to_update,
            to_create,
        })
    } else {
        None
    };

    Ok(PlannedPeerReviewSync {
        mode,
        points_possible: eff_points,
        grading_type: eff_gt,
        due_at: eff_due,
        unlock_at: eff_unlock,
        lock_at: eff_lock,
        overrides: planned_overrides,
    })
}

pub(super) struct ParentRowForPrSync<'a> {
    pub(super) id: i64,
    pub(super) course_id: i64,
    pub(super) root_account_id: i64,
    pub(super) assignment_group_id: Option<i64>,
    pub(super) title: &'a str,
    pub(super) description: Option<&'a str>,
    pub(super) workflow_state: &'a str,
    pub(super) omit_from_final_grade: bool,
    pub(super) peer_reviews: bool,
    pub(super) automatic_peer_reviews: bool,
    pub(super) peer_review_count: Option<i32>,
    pub(super) peer_reviews_due_at: Option<NaiveDateTime>,
    pub(super) peer_reviews_assigned: bool,
    pub(super) intra_group_peer_reviews: bool,
    pub(super) anonymous_peer_reviews: bool,
    pub(super) peer_review_submission_required: bool,
    pub(super) peer_review_across_sections: bool,
    pub(super) group_category_id: Option<i64>,
}

pub(super) struct AppliedPeerReviewSync {
    pub(super) pr_sub_id: i64,
    pub(super) should_recompute: bool,
    pub(super) created: bool,
    pub(super) changed: bool,
    pub(super) points_changed: bool,
    pub(super) due_changed: bool,
    pub(super) old_due_at: Option<NaiveDateTime>,
    pub(super) due_at: Option<NaiveDateTime>,
    pub(super) lead: Vec<&'static str>,
}

/// Apply a pre-validated [`PlannedPeerReviewSync`] after the parent assignment & its overrides
/// have been persisted.
pub(super) async fn apply_peer_review_sync(
    pool: &canvas_db::PgPool,
    parent: &ParentRowForPrSync<'_>,
    plan: &PlannedPeerReviewSync,
    now: NaiveDateTime,
) -> Result<AppliedPeerReviewSync, Fallback> {
    let expected_title = generate_peer_review_title(parent.title, parent.peer_review_count);

    let (pr_sub_id, pr_sub_ver, mut cur_only_visible, mut cached_dates_changed, created, changed, points_changed, due_changed, old_due_at, lead) = match &plan.mode {
        PeerReviewSyncMode::Create => {
            let (all_day, all_day_date) = all_day_interpretation(plan.due_at, None, false, None);
            let lti_id = random_uuid_v4()?;
            let id = store::create_peer_review_sub_assignment(
                pool,
                &store::NewPeerReviewSubRow {
                    parent_assignment_id: parent.id,
                    course_id: parent.course_id,
                    root_account_id: Some(parent.root_account_id),
                    assignment_group_id: parent.assignment_group_id,
                    title: &expected_title,
                    description: parent.description,
                    points_possible: plan.points_possible,
                    grading_type: &plan.grading_type,
                    workflow_state: parent.workflow_state,
                    due_at: plan.due_at,
                    unlock_at: plan.unlock_at,
                    lock_at: plan.lock_at,
                    all_day,
                    all_day_date,
                    omit_from_final_grade: parent.omit_from_final_grade,
                    peer_reviews: parent.peer_reviews,
                    automatic_peer_reviews: parent.automatic_peer_reviews,
                    peer_review_count: parent.peer_review_count,
                    peer_reviews_due_at: parent.peer_reviews_due_at,
                    peer_reviews_assigned: parent.peer_reviews_assigned,
                    intra_group_peer_reviews: parent.intra_group_peer_reviews,
                    anonymous_peer_reviews: parent.anonymous_peer_reviews,
                    peer_review_submission_required: parent.peer_review_submission_required,
                    peer_review_across_sections: parent.peer_review_across_sections,
                    group_category_id: parent.group_category_id,
                    lti_context_id: &lti_id,
                    now,
                },
            )
            .await?;
            (id, 0, false, true, true, true, false, plan.due_at.is_some(), None, Vec::new())
        }
        PeerReviewSyncMode::Update(ex) => {
            let due_changed = plan.due_at != ex.due_at;
            let unlock_changed = plan.unlock_at != ex.unlock_at;
            let lock_changed = plan.lock_at != ex.lock_at;
            let dates_changed = due_changed || unlock_changed || lock_changed;
            let pts_changed = ex.points_possible != plan.points_possible;
            let gt_changed = ex.grading_type.as_deref() != Some(plan.grading_type.as_str());
            let changed = dates_changed
                || ex.assignment_group_id != parent.assignment_group_id
                || ex.title.as_deref() != Some(expected_title.as_str())
                || ex.description.as_deref() != parent.description
                || pts_changed
                || gt_changed
                || ex.workflow_state != parent.workflow_state
                || ex.omit_from_final_grade != parent.omit_from_final_grade
                || ex.peer_reviews != parent.peer_reviews
                || ex.automatic_peer_reviews != parent.automatic_peer_reviews
                || ex.peer_review_count != parent.peer_review_count
                || ex.peer_reviews_due_at != parent.peer_reviews_due_at
                || ex.peer_reviews_assigned != parent.peer_reviews_assigned
                || ex.intra_group_peer_reviews != parent.intra_group_peer_reviews
                || ex.anonymous_peer_reviews != parent.anonymous_peer_reviews
                || ex.peer_review_submission_required != parent.peer_review_submission_required
                || ex.peer_review_across_sections != parent.peer_review_across_sections
                || ex.group_category_id != parent.group_category_id;

            let mut lead: Vec<&'static str> = vec!["parent_assignment_id"];
            if pts_changed {
                lead.push("points_possible");
            }
            if gt_changed {
                lead.push("grading_type");
            }
            if due_changed {
                lead.push("due_at");
            }
            if unlock_changed {
                lead.push("unlock_at");
            }
            if lock_changed {
                lead.push("lock_at");
            }
            lead.extend([
                "workflow_state",
                "final_grader_id",
                "grader_count",
                "grader_names_visible_to_final_grader",
                "grader_comments_visible_to_graders",
                "graders_anonymous_to_graders",
                "submission_types",
                "group_category_id",
                "turnitin_enabled",
                "vericite_enabled",
                "anonymous_grading",
                "moderated_grading",
                "lti_context_id",
                "title",
                "id",
            ]);
            if !pts_changed {
                lead.push("points_possible");
            }
            lead.push("context_type");

            if changed {
                let (all_day, all_day_date) =
                    all_day_interpretation(plan.due_at, ex.due_at, ex.all_day, ex.all_day_date);
                store::update_peer_review_sub_assignment(
                    pool,
                    &store::UpdatePeerReviewSubRow {
                        id: ex.id,
                        assignment_group_id: parent.assignment_group_id,
                        title: &expected_title,
                        description: parent.description,
                        points_possible: plan.points_possible,
                        grading_type: &plan.grading_type,
                        workflow_state: parent.workflow_state,
                        due_at: plan.due_at,
                        unlock_at: plan.unlock_at,
                        lock_at: plan.lock_at,
                        all_day,
                        all_day_date,
                        omit_from_final_grade: parent.omit_from_final_grade,
                        peer_reviews: parent.peer_reviews,
                        automatic_peer_reviews: parent.automatic_peer_reviews,
                        peer_review_count: parent.peer_review_count,
                        peer_reviews_due_at: parent.peer_reviews_due_at,
                        peer_reviews_assigned: parent.peer_reviews_assigned,
                        intra_group_peer_reviews: parent.intra_group_peer_reviews,
                        anonymous_peer_reviews: parent.anonymous_peer_reviews,
                        peer_review_submission_required: parent.peer_review_submission_required,
                        peer_review_across_sections: parent.peer_review_across_sections,
                        group_category_id: parent.group_category_id,
                        now,
                    },
                )
                .await?;
            }
            (
                ex.id,
                ex.version_number.unwrap_or(0),
                ex.only_visible_to_overrides,
                dates_changed || ex.workflow_state != parent.workflow_state,
                false,
                changed,
                pts_changed,
                due_changed,
                ex.due_at,
                lead,
            )
        }
    };

    let mut overrides_affected = 0usize;
    if let Some(ref ov_plan) = plan.overrides {
        for &del_id in &ov_plan.to_delete {
            store::destroy_object_override(pool, del_id, now).await?;
        }

        if !ov_plan.to_update.is_empty() || !ov_plan.to_create.is_empty() {
            // Reload parent's active overrides from DB to link exact `parent_override_id`s.
            let parent_ovs = store::all_active_overrides_for_assignment(pool, parent.id).await?;
            let adhoc_parent_ids: Vec<i64> = parent_ovs
                .iter()
                .filter(|o| o.set_type.as_deref() == Some("ADHOC"))
                .map(|o| o.id)
                .collect();
            let mut parent_adhoc_sids: HashMap<i64, Vec<i64>> = HashMap::new();
            if !adhoc_parent_ids.is_empty() {
                for row in adb::override_students(pool, &adhoc_parent_ids).await? {
                    parent_adhoc_sids
                        .entry(row.assignment_override_id)
                        .or_default()
                        .push(row.user_id);
                }
                for list in parent_adhoc_sids.values_mut() {
                    list.sort();
                    list.dedup();
                }
            }

            let find_parent_ov_id = |op: &PlannedPrOverrideOp| -> Result<i64, Fallback> {
                let found = match op.set_type.as_str() {
                    "CourseSection" | "Group" | "Course" => parent_ovs.iter().find(|o| {
                        o.set_type.as_deref() == Some(op.set_type.as_str())
                            && o.set_id == op.set_id
                    }),
                    "ADHOC" => {
                        let target = op.student_ids.as_deref().unwrap_or(&[]);
                        parent_ovs.iter().find(|o| {
                            o.set_type.as_deref() == Some("ADHOC")
                                && parent_adhoc_sids
                                    .get(&o.id)
                                    .map(Vec::as_slice)
                                    .unwrap_or(&[])
                                    == target
                        })
                    }
                    _ => None,
                };
                found
                    .map(|o| o.id)
                    .ok_or(crate::api::Fallback::AFTER_WRITE)
            };

            for op in &ov_plan.to_update {
                let ov_id = op.existing_id.unwrap();
                let ex = op.existing_row.as_ref().unwrap();
                let parent_override_id = find_parent_ov_id(op)?;

                let (due_ov, due_val, all_day, all_day_date) = match op.due_at {
                    FieldUpdate::Set(raw_d) => {
                        let d = raw_d.map(fancy_midnight);
                        let (ad, add) = all_day_interpretation(
                            d,
                            ex.due_at,
                            ex.all_day.unwrap_or(false),
                            ex.all_day_date,
                        );
                        (true, d, Some(ad), add)
                    }
                    FieldUpdate::NotProvided => {
                        (ex.due_at_overridden, ex.due_at, ex.all_day, ex.all_day_date)
                    }
                };
                let (unlock_ov, unlock_val) = match op.unlock_at {
                    FieldUpdate::Set(u) => (true, u),
                    FieldUpdate::NotProvided => (ex.unlock_at_overridden, ex.unlock_at),
                };
                let (lock_ov, lock_val) = match op.lock_at {
                    FieldUpdate::Set(raw_l) => (true, raw_l.map(fancy_midnight)),
                    FieldUpdate::NotProvided => (ex.lock_at_overridden, ex.lock_at),
                };

                store::update_peer_review_child_override(
                    pool,
                    ov_id,
                    &store::PeerReviewOverrideWrite {
                        pr_sub_id,
                        pr_sub_version: pr_sub_ver,
                        root_account_id: Some(parent.root_account_id),
                        parent_override_id,
                        set_type: &op.set_type,
                        set_id: op.set_id,
                        title: &op.title,
                        due_at_overridden: due_ov,
                        due_at: due_val,
                        all_day,
                        all_day_date,
                        unlock_at_overridden: unlock_ov,
                        unlock_at: unlock_val,
                        lock_at_overridden: lock_ov,
                        lock_at: lock_val,
                        unassign_item: op.unassign_item,
                        student_ids: op.student_ids.as_deref(),
                        now,
                    },
                )
                .await?;
            }

            for op in &ov_plan.to_create {
                let parent_override_id = find_parent_ov_id(op)?;
                let (due_ov, due_val, all_day, all_day_date) = match op.due_at {
                    FieldUpdate::Set(raw_d) => {
                        let d = raw_d.map(fancy_midnight);
                        let (ad, add) = all_day_interpretation(d, None, false, None);
                        (true, d, Some(ad), add)
                    }
                    FieldUpdate::NotProvided => (false, None, Some(false), None),
                };
                let (unlock_ov, unlock_val) = match op.unlock_at {
                    FieldUpdate::Set(u) => (true, u),
                    FieldUpdate::NotProvided => (false, None),
                };
                let (lock_ov, lock_val) = match op.lock_at {
                    FieldUpdate::Set(raw_l) => (true, raw_l.map(fancy_midnight)),
                    FieldUpdate::NotProvided => (false, None),
                };

                store::create_peer_review_child_override(
                    pool,
                    &store::PeerReviewOverrideWrite {
                        pr_sub_id,
                        pr_sub_version: pr_sub_ver,
                        root_account_id: Some(parent.root_account_id),
                        parent_override_id,
                        set_type: &op.set_type,
                        set_id: op.set_id,
                        title: &op.title,
                        due_at_overridden: due_ov,
                        due_at: due_val,
                        all_day,
                        all_day_date,
                        unlock_at_overridden: unlock_ov,
                        unlock_at: unlock_val,
                        lock_at_overridden: lock_ov,
                        lock_at: lock_val,
                        unassign_item: op.unassign_item,
                        student_ids: op.student_ids.as_deref(),
                        now,
                    },
                )
                .await?;
            }
        }

        overrides_affected = ov_plan.affected_count();

        // Update `only_visible_to_overrides` matching `DateOverriderService#update_only_visible_to_overrides`.
        let no_base_dates = plan.due_at.is_none() && plan.unlock_at.is_none() && plan.lock_at.is_none();
        let active_pr_ovs = store::all_active_overrides_for_assignment(pool, pr_sub_id).await?;
        let has_course = active_pr_ovs
            .iter()
            .any(|o| o.set_type.as_deref() == Some("Course"));
        let has_other = active_pr_ovs
            .iter()
            .any(|o| o.set_type.as_deref() != Some("Course"));
        let new_only_visible = no_base_dates && !has_course && has_other;
        if new_only_visible != cur_only_visible {
            store::update_assignment_only_visible_to_overrides(pool, pr_sub_id, new_only_visible, now)
                .await?;
            cur_only_visible = new_only_visible;
            cached_dates_changed = true;
        }
    }

    let _ = cur_only_visible;
    Ok(AppliedPeerReviewSync {
        pr_sub_id,
        should_recompute: overrides_affected > 0 || cached_dates_changed,
        created,
        changed,
        points_changed,
        due_changed,
        old_due_at,
        due_at: plan.due_at,
        lead,
    })
}
