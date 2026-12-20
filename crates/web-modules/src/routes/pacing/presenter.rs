//! JSON presenters for `pacing`: `CoursePacePresenter`,
//! `CoursePacing::PaceContextsPresenter`, `CourseDateRange`, `BlackoutDate`,
//! and `CalendarEvent` blackout dates.

use std::collections::{HashMap, HashSet};

use canvas_core::yaml::Value as YamlVal;
use canvas_db::modules_rows as mdb;
use canvas_db::pacing_rows::{
    self as db, BlackoutDateRow, CalendarEventRow, ContentTagRow, ContextModuleRow, CoursePaceRow,
    CourseRow, EnrollmentRow, ProgressRow, SectionRow, TermRow,
};
use canvas_flags::Env as FlagEnv;
use canvas_policy::Policy;
use canvas_policy::enrollment_facts::{GroupScope, load_groups};
use canvas_policy::ids::{AccountId, CourseId, UserId};
use canvas_db::civil_date::CivilDate;
use chrono::{NaiveDateTime, Timelike};
use serde_json::{Map, Value, json};

use crate::api::Fallback;
use crate::api::raised;
use crate::policy_flags::PolicyFlags;
use crate::routes::calendar::tz::CalTz;

/// UTC whole-second ISO8601 format matching ActiveSupport `time_precision = 0`.
pub fn fmt_time(t: NaiveDateTime) -> String {
    t.format("%Y-%m-%dT%H:%M:%SZ").to_string()
}

pub fn fmt_opt_time(t: Option<NaiveDateTime>) -> Value {
    t.map_or(Value::Null, |dt| Value::String(fmt_time(dt)))
}

pub fn fmt_date(d: CivilDate) -> String {
    d.to_string()
}

pub fn fmt_date_midnight_utc(d: CivilDate) -> String {
    format!("{}T00:00:00Z", fmt_date(d))
}

/// `TextHelper.round_if_whole`.
pub fn round_if_whole(v: Option<f64>) -> Value {
    let Some(f) = v else { return Value::Null };
    if !f.is_nan() && f.fract() == 0.0 && f >= i64::MIN as f64 && f <= i64::MAX as f64 {
        json!(f as i64)
    } else {
        json!(f)
    }
}

/// `CourseDateRange.new(course)`.
#[derive(Clone, Debug)]
pub struct CourseDateRange {
    pub start_date: Option<NaiveDateTime>,
    pub start_context: &'static str,
    pub end_date: Option<NaiveDateTime>,
    pub end_context: &'static str,
}

impl CourseDateRange {
    pub fn compute(course: &CourseRow, term: &TermRow) -> CourseDateRange {
        let restrict = course.restrict_enrollments_to_course_dates.unwrap_or(false);
        let (start_date, start_context) = if restrict && course.start_at.is_some() {
            (course.start_at, "course")
        } else {
            (term.start_at, "term")
        };
        let (end_date, end_context) = if restrict && course.conclude_at.is_some() {
            (course.conclude_at, "course")
        } else {
            (term.end_at, "term")
        };
        CourseDateRange { start_date, start_context, end_date, end_context }
    }

    pub fn to_json(&self) -> Value {
        json!({
            "start_at": {
                "date": fmt_opt_time(self.start_date),
                "date_context": self.start_context,
            },
            "end_at": {
                "date": fmt_opt_time(self.end_date),
                "date_context": self.end_context,
            }
        })
    }
}

/// An in-memory or persisted `CoursePaceModuleItem`.
#[derive(Clone, Debug)]
pub struct PaceItemModel {
    pub id: Option<i64>,
    pub duration: i32,
    pub course_pace_id: Option<i64>,
    pub root_account_id: Option<i64>,
    pub module_item_id: i64,
}

/// An in-memory, duplicated, or persisted `CoursePace`.
#[derive(Clone, Debug)]
pub struct PaceModel {
    pub id: Option<i64>,
    pub course_id: i64,
    pub course_section_id: Option<i64>,
    pub user_id: Option<i64>,
    pub workflow_state: String,
    pub end_date: Option<CivilDate>,
    pub exclude_weekends: bool,
    pub selected_days_to_skip: Vec<String>,
    pub hard_end_dates: bool,
    pub created_at: Option<NaiveDateTime>,
    pub updated_at: Option<NaiveDateTime>,
    pub published_at: Option<NaiveDateTime>,
    pub root_account_id: Option<i64>,
    pub assignments_weighting: Option<String>,
    pub time_to_complete_calendar_days: Option<i32>,
    pub items: Vec<PaceItemModel>,
}

impl PaceModel {
    pub fn from_row(row: &CoursePaceRow, items: Vec<db::CoursePaceModuleItemRow>) -> PaceModel {
        PaceModel {
            id: Some(row.id),
            course_id: row.course_id,
            course_section_id: row.course_section_id,
            user_id: row.user_id,
            workflow_state: row.workflow_state.clone(),
            end_date: row.end_date,
            exclude_weekends: row.exclude_weekends,
            selected_days_to_skip: row.selected_days_to_skip.clone(),
            hard_end_dates: row.hard_end_dates,
            created_at: Some(row.created_at),
            updated_at: Some(row.updated_at),
            published_at: row.published_at,
            root_account_id: Some(row.root_account_id),
            assignments_weighting: row.assignments_weighting.clone(),
            time_to_complete_calendar_days: row.time_to_complete_calendar_days,
            items: items
                .into_iter()
                .filter_map(|i| {
                    Some(PaceItemModel {
                        id: Some(i.id),
                        duration: i.duration,
                        course_pace_id: i.course_pace_id,
                        root_account_id: Some(i.root_account_id),
                        module_item_id: i.module_item_id?,
                    })
                })
                .collect(),
        }
    }

    /// `CoursePace#duplicate(opts)`.
    pub fn duplicate_for(
        row: &CoursePaceRow,
        items: Vec<db::CoursePaceModuleItemRow>,
        course_section_id: Option<i64>,
        user_id: Option<i64>,
    ) -> PaceModel {
        PaceModel {
            id: None,
            course_id: row.course_id,
            course_section_id,
            user_id,
            workflow_state: "unpublished".into(),
            end_date: row.end_date,
            exclude_weekends: row.exclude_weekends,
            selected_days_to_skip: row.selected_days_to_skip.clone(),
            hard_end_dates: row.hard_end_dates,
            created_at: None,
            updated_at: None,
            published_at: None,
            root_account_id: Some(row.root_account_id),
            assignments_weighting: row.assignments_weighting.clone(),
            time_to_complete_calendar_days: row.time_to_complete_calendar_days,
            items: items
                .into_iter()
                .filter_map(|i| {
                    Some(PaceItemModel {
                        id: None,
                        duration: i.duration,
                        course_pace_id: None,
                        root_account_id: Some(i.root_account_id),
                        module_item_id: i.module_item_id?,
                    })
                })
                .collect(),
        }
    }

    /// Unsaved `course.course_paces.new(pace_params)`.
    pub fn new_unsaved(
        course_id: i64,
        course_section_id: Option<i64>,
        user_id: Option<i64>,
        module_item_ids: Vec<i64>,
    ) -> PaceModel {
        PaceModel {
            id: None,
            course_id,
            course_section_id,
            user_id,
            workflow_state: "unpublished".into(),
            end_date: None,
            exclude_weekends: true,
            selected_days_to_skip: vec!["sat".into(), "sun".into()],
            hard_end_dates: false,
            created_at: None,
            updated_at: None,
            published_at: None,
            root_account_id: None,
            assignments_weighting: None,
            time_to_complete_calendar_days: None,
            items: module_item_ids
                .into_iter()
                .map(|mid| PaceItemModel {
                    id: None,
                    duration: 0,
                    course_pace_id: None,
                    root_account_id: None,
                    module_item_id: mid,
                })
                .collect(),
        }
    }

    pub fn weekends_excluded(&self, skip_selected_days: bool) -> bool {
        if skip_selected_days {
            self.selected_days_to_skip.iter().any(|d| d == "sun")
                && self.selected_days_to_skip.iter().any(|d| d == "sat")
        } else {
            self.exclude_weekends
        }
    }
}

/// Loaded content-tag metadata for presenting `CoursePacePresenter#modules_json`
/// or filtering assignable tags.
pub struct TagBundle {
    pub tags: HashMap<i64, ContentTagRow>,
    pub modules: HashMap<i64, ContextModuleRow>,
    /// `content_tag.id` -> resolved `assignment_id` (only present if assignable).
    pub assignment_ids: HashMap<i64, i64>,
    /// `content_tag.id` -> `points_possible` for Assignment and Quizzes::Quiz.
    pub points_possible: HashMap<i64, Option<f64>>,
}

impl TagBundle {
    pub async fn load(pool: &canvas_db::PgPool, tags: Vec<ContentTagRow>) -> Result<TagBundle, canvas_db::Error> {
        let mut mod_ids = Vec::new();
        let mut a_ids = Vec::new();
        let mut q_ids = Vec::new();
        let mut w_ids = Vec::new();
        let mut d_ids = Vec::new();
        for t in &tags {
            if let Some(m) = t.context_module_id {
                mod_ids.push(m);
            }
            if let (Some(ct), Some(cid)) = (t.content_type.as_deref(), t.content_id) {
                match ct {
                    "Assignment" => a_ids.push(cid),
                    "Quizzes::Quiz" => q_ids.push(cid),
                    "WikiPage" => w_ids.push(cid),
                    "DiscussionTopic" => d_ids.push(cid),
                    _ => {}
                }
            }
        }
        mod_ids.sort_unstable();
        mod_ids.dedup();
        a_ids.sort_unstable();
        a_ids.dedup();
        q_ids.sort_unstable();
        q_ids.dedup();
        w_ids.sort_unstable();
        w_ids.dedup();
        d_ids.sort_unstable();
        d_ids.dedup();

        let modules: HashMap<i64, ContextModuleRow> =
            db::context_modules_by_ids(pool, &mod_ids).await?.into_iter().map(|m| (m.id, m)).collect();
        let assignments: HashMap<i64, Option<f64>> =
            db::assignments_by_ids(pool, &a_ids).await?.into_iter().map(|a| (a.id, a.points_possible)).collect();
        let quizzes: HashMap<i64, (Option<i64>, Option<f64>)> = db::quizzes_by_ids(pool, &q_ids)
            .await?
            .into_iter()
            .map(|q| (q.id, (q.assignment_id, q.points_possible)))
            .collect();
        let pages: HashMap<i64, Option<i64>> =
            db::wiki_pages_by_ids(pool, &w_ids).await?.into_iter().map(|p| (p.id, p.assignment_id)).collect();
        let discussions: HashMap<i64, Option<i64>> = db::discussion_topics_by_ids(pool, &d_ids)
            .await?
            .into_iter()
            .map(|d| (d.id, d.assignment_id))
            .collect();

        // Also check linked assignments exist for Quiz/WikiPage/DiscussionTopic
        let mut linked_a_ids: Vec<i64> = Vec::new();
        for (aid, _) in quizzes.values() {
            if let Some(id) = aid {
                linked_a_ids.push(*id);
            }
        }
        for aid in pages.values().chain(discussions.values()) {
            if let Some(id) = aid {
                linked_a_ids.push(*id);
            }
        }
        linked_a_ids.sort_unstable();
        linked_a_ids.dedup();
        let existing_linked: HashMap<i64, Option<f64>> = db::assignments_by_ids(pool, &linked_a_ids)
            .await?
            .into_iter()
            .map(|a| (a.id, a.points_possible))
            .collect();

        let mut assignment_ids = HashMap::new();
        let mut points_possible = HashMap::new();
        let mut tag_map = HashMap::with_capacity(tags.len());

        for t in tags {
            if let (Some(ct), Some(cid)) = (t.content_type.as_deref(), t.content_id) {
                match ct {
                    "Assignment" => {
                        if let Some(&pts) = assignments.get(&cid) {
                            assignment_ids.insert(t.id, cid);
                            points_possible.insert(t.id, pts);
                        }
                    }
                    "Quizzes::Quiz" => {
                        if let Some(&(aid, pts)) = quizzes.get(&cid) {
                            points_possible.insert(t.id, pts);
                            if let Some(aid) = aid.filter(|id| existing_linked.contains_key(id)) {
                                assignment_ids.insert(t.id, aid);
                            }
                        }
                    }
                    "WikiPage" => {
                        if let Some(&Some(aid)) = pages.get(&cid) {
                            if existing_linked.contains_key(&aid) {
                                assignment_ids.insert(t.id, aid);
                            }
                        }
                    }
                    "DiscussionTopic" => {
                        if let Some(&Some(aid)) = discussions.get(&cid) {
                            if existing_linked.contains_key(&aid) {
                                assignment_ids.insert(t.id, aid);
                            }
                        }
                    }
                    _ => {}
                }
            }
            tag_map.insert(t.id, t);
        }

        Ok(TagBundle { tags: tag_map, modules, assignment_ids, points_possible })
    }
}

/// The zones a pace's dates pass through: `Time.zone` (the request's), in
/// which `to_date` reads a stored time, and `course.time_zone`, in which
/// `start_date` and `effective_end_date` put their dates.
#[derive(Clone)]
pub struct PaceZones {
    pub request: CalTz,
    pub course: CalTz,
}

impl PaceZones {
    pub async fn load(ctx: &crate::ctx::Ctx, course: &CourseRow) -> Result<Self, Fallback> {
        let pool = ctx.app.db.default_pool();
        Ok(Self {
            request: crate::time_parse::request_zone(ctx).await?,
            course: crate::time_parse::course_zone(pool, course.time_zone.as_deref(), course.root_account_id).await?,
        })
    }

    /// `time.to_date` under `Time.zone`.
    pub fn request_date(&self, t: NaiveDateTime) -> CivilDate {
        self.request.utc_to_local(t).date().into()
    }

    /// `date.in_time_zone(course.time_zone)`: the course's midnight, in UTC.
    pub fn midnight_seconds(&self, d: CivilDate) -> i64 {
        let wall = d.midnight_seconds();
        self.course.inner.as_ref().map_or(wall, |tz| tz.local_to_utc_secs(wall))
    }

    pub fn midnight_json(&self, d: CivilDate, local: bool) -> String {
        let utc = self.midnight_seconds(d);
        let offset = if local && !self.course.is_utc() {
            self.course.inner.as_ref().map(|tz| tz.offset_at_utc(utc))
        } else {
            None
        };
        let seconds = utc + i64::from(offset.unwrap_or_default());
        let suffix = match offset {
            None => "Z".to_owned(),
            Some(s) => format!("{}{:02}:{:02}", if s < 0 { '-' } else { '+' }, s.abs() / 3600, s.abs() / 60 % 60),
        };
        let day = CivilDate::from_unix_day(seconds.div_euclid(86400));
        let time = seconds.rem_euclid(86400);
        // Oj's TimeWithZone formatter includes the sign in its four
        // characters. Date#iso8601 and ActiveSupport pad the magnitude.
        let date = if local {
            format!("{:04}-{:02}-{:02}", day.year(), day.month(), day.day())
        } else {
            day.to_string()
        };
        format!("{date}T{:02}:{:02}:{:02}{suffix}", time / 3600, time / 60 % 60, time % 60)
    }
}

pub(super) async fn enrollment_start(
    pool: &canvas_db::PgPool,
    course: &CourseRow,
    term: &TermRow,
    student_enrollment: Option<&EnrollmentRow>,
) -> Result<Option<NaiveDateTime>, Fallback> {
    // enrollment_start_date = student_enrollment&.start_at || [effective_start_at, created_at].compact.max
    let enrollment_start_date: Option<NaiveDateTime> = if let Some(enr) = student_enrollment {
        if let Some(s) = enr.start_at {
            Some(s)
        } else {
            let enr_sec = db::find_section(pool, enr.course_section_id).await?;
            // Match `EnrollmentDateBuilder#build` (`lib/canvas/builders/enrollment_date_builder.rb:80-93`)
            // and `Enrollment#effective_start_at` (`app/models/enrollment.rb:1560-1572`).
            let builder_start = if enr_sec
                .as_ref()
                .is_some_and(|s| s.restrict_enrollments_to_section_dates.unwrap_or(false))
            {
                enr_sec.as_ref().and_then(|s| s.start_at)
            } else if course.restrict_enrollments_to_course_dates.unwrap_or(false) {
                course.start_at
            } else {
                db::term_enrollment_override_start_at(pool, term.id, "StudentEnrollment")
                    .await?
                    .or(term.start_at)
            };
            let eff_start = builder_start
                .or(enr.start_at)
                .or_else(|| enr_sec.as_ref().and_then(|s| s.start_at))
                .or(course.start_at)
                .or(term.start_at)
                .or_else(|| enr_sec.as_ref().map(|s| s.created_at))
                .unwrap_or(course.created_at);
            Some(eff_start.max(enr.created_at))
        }
    } else {
        None
    };

    Ok(enrollment_start_date)
}

/// `CoursePace#start_date(with_context: true)` and
/// `effective_end_date(with_context: true)`: the start as a UTC instant, the
/// end as the date whose course midnight it is.
#[allow(clippy::too_many_arguments)]
pub async fn pace_start_and_end_dates(
    pool: &canvas_db::PgPool,
    pace: &PaceModel,
    course: &CourseRow,
    term: &TermRow,
    all_paces: &[CoursePaceRow],
    zones: &PaceZones,
    now: NaiveDateTime,
) -> Result<(NaiveDateTime, &'static str, Option<CivilDate>, &'static str), Fallback> {
    let range = CourseDateRange::compute(course, term);
    let student_enrollment: Option<EnrollmentRow> = if let Some(uid) = pace.user_id {
        db::latest_student_enrollments(pool, course.id, &[uid])
            .await?
            .into_iter()
            .next()
    } else {
        None
    };
    let pace_section: Option<SectionRow> = if let Some(sid) = pace.course_section_id {
        db::find_section(pool, sid).await?
    } else {
        None
    };

    let enrollment_start_date = enrollment_start(pool, course, term, student_enrollment.as_ref()).await?;

    let raw_start = enrollment_start_date
        .or_else(|| pace_section.as_ref().and_then(|s| s.start_at))
        .or(range.start_date);
    // `course.time_zone.today`, put in the course's zone
    let today_midnight = zones.course.beginning_of_day_utc(zones.course.today(now));
    let (start_dt, start_ctx) = if let Some(dt) = raw_start {
        let ctx = if student_enrollment.is_some() {
            "user"
        } else if pace_section.as_ref().and_then(|s| s.start_at).is_some() {
            "section"
        } else {
            range.start_context
        };
        (dt, ctx)
    } else {
        (today_midnight, "hypothetical")
    };

    // effective_end_date(with_context: true)
    let mut range_end = range.end_date;
    if let Some(re) = range_end {
        let local = zones.request.utc_to_local(re);
        if local.hour() == 0 && local.minute() == 0 {
            // CanvasTime.fancy_midnight(range_end - 1.minute) -> previous day 23:59:59
            let prev = re - chrono::Duration::minutes(1);
            range_end = Some(prev);
        }
    }

    let is_student_plan = student_enrollment.is_some();
    let individual_end: Option<NaiveDateTime> = if is_student_plan {
        if let Some(uid) = pace.user_id {
            if let Some(active_enr) = db::latest_active_student_enrollment(pool, course.id, uid).await? {
                let has_sec_pace = all_paces.iter().any(|p| p.course_section_id == Some(active_enr.course_section_id));
                if has_sec_pace {
                    db::find_section(pool, active_enr.course_section_id).await?.and_then(|s| s.end_at)
                } else {
                    None
                }
            } else {
                None
            }
        } else {
            None
        }
    } else {
        None
    };

    let to_date = |d: NaiveDateTime| zones.request_date(d);
    let end_date_opt: Option<CivilDate> = if pace.hard_end_dates {
        pace.end_date.or_else(|| range_end.map(to_date))
    } else if is_student_plan {
        individual_end.or(range_end).map(to_date)
    } else {
        pace_section.as_ref().and_then(|s| s.end_at).or(range_end).map(to_date)
    };

    let end_ctx = if is_student_plan && end_date_opt.is_some() {
        "user"
    } else if pace_section.as_ref().and_then(|s| s.end_at).is_some() {
        "section"
    } else if end_date_opt.is_some() {
        if pace.hard_end_dates { "hard" } else { range.end_context }
    } else {
        "hypothetical"
    };

    Ok((start_dt, start_ctx, end_date_opt, end_ctx))
}

/// Decode `course_paces.assignments_weighting` (`CoursePacePresenter#assignments_weighting`):
/// `return {} unless course_pace.assignments_weighting.present?`
/// `course_pace.assignments_weighting.to_h { |w| [w["resource_type"].to_sym, w["duration"]] }`.
fn decode_assignments_weighting(raw: Option<&str>) -> Result<Value, Fallback> {
    let Some(text) = raw.filter(|s| !s.trim().is_empty()) else {
        return Ok(json!({}));
    };
    let doc = raised::yaml(text)?;
    let ruby_class = |v: &YamlVal| -> &'static str {
        match v {
            YamlVal::Nil => "nil",
            YamlVal::Bool(true) => "true",
            YamlVal::Bool(false) => "false",
            YamlVal::Int(_) | YamlVal::BigInt(_) => "an instance of Integer",
            YamlVal::Float(_) => "an instance of Float",
            YamlVal::Str(_) | YamlVal::Binary(_) => "an instance of String",
            YamlVal::Symbol(_) => "an instance of Symbol",
            YamlVal::Array(_) => "an instance of Array",
            YamlVal::Hash(_) => "an instance of Hash",
            YamlVal::HashWithIndifferentAccess(_) => "an instance of ActiveSupport::HashWithIndifferentAccess",
            YamlVal::Time(_) => "an instance of Time",
            YamlVal::DateTime(_) => "an instance of DateTime",
            YamlVal::Date(_) => "an instance of Date",
            YamlVal::BigDecimal(_) => "an instance of BigDecimal",
            YamlVal::Object { .. } => "an instance of Object",
        }
    };
    // `present?` is false for nil, false, empty string/array/hash
    match &doc {
        YamlVal::Nil | YamlVal::Bool(false) => return Ok(json!({})),
        YamlVal::Str(s) if s.trim().is_empty() => return Ok(json!({})),
        YamlVal::Array(a) if a.is_empty() => return Ok(json!({})),
        YamlVal::Hash(h) | YamlVal::HashWithIndifferentAccess(h) if h.is_empty() => return Ok(json!({})),
        _ => {}
    }
    match doc {
        YamlVal::Array(items) => {
            let mut map = Map::new();
            for item in items {
                let (entries, indifferent) = match &item {
                    YamlVal::Hash(h) => (h.as_slice(), false),
                    YamlVal::HashWithIndifferentAccess(h) => (h.as_slice(), true),
                    YamlVal::Array(_) => {
                        return Err(Fallback::raised(
                            "TypeError",
                            "no implicit conversion of String into Integer".to_string(),
                        ));
                    }
                    other => {
                        return Err(Fallback::raised(
                            "NoMethodError",
                            format!("undefined method '[]' for {}", ruby_class(other)),
                        ));
                    }
                };
                let get = |k: &str| -> Option<&YamlVal> {
                    entries.iter().rev().find_map(|(ek, ev)| match ek {
                        YamlVal::Str(s) if s == k => Some(ev),
                        YamlVal::Symbol(s) if indifferent && s == k => Some(ev),
                        _ => None,
                    })
                };
                let key = match get("resource_type") {
                    Some(YamlVal::Str(s)) | Some(YamlVal::Symbol(s)) => s.clone(),
                    None | Some(YamlVal::Nil) => return Err(Fallback::nil_method("to_sym")),
                    Some(other) => {
                        return Err(Fallback::raised(
                            "NoMethodError",
                            format!("undefined method 'to_sym' for {}", ruby_class(other)),
                        ));
                    }
                };
                let val = match get("duration") {
                    Some(v) => raised::yaml_json_utc(v)?,
                    None => Value::Null,
                };
                map.insert(key, val);
            }
            Ok(Value::Object(map))
        }
        YamlVal::Hash(_) | YamlVal::HashWithIndifferentAccess(_) => Err(Fallback::nil_method("to_sym")),
        other => Err(Fallback::raised(
            "NoMethodError",
            format!("undefined method 'to_h' for {}", ruby_class(&other)),
        )),
    }
}

/// `CoursePacePresenter#unreleased_item_statuses`.
async fn unreleased_item_statuses(
    ctx: &crate::ctx::Ctx,
    course: &CourseRow,
    uid: i64,
    bundle: &TagBundle,
    now: NaiveDateTime,
) -> Result<HashSet<i64>, Fallback> {
    let pool = ctx.app.db.default_pool();
    let sa_id = crate::site_admin::id(ctx).await?;
    // `DifferentiableAssignment.filter` -> `teacher_or_public_user?`
    let gscope = GroupScope {
        users: vec![UserId(uid)],
        accounts: vec![AccountId(sa_id), AccountId(ctx.domain_root_account.id)],
        courses: vec![CourseId(course.id)],
        ..Default::default()
    };
    let facts = load_groups(pool, &gscope).await?;
    let fenv = FlagEnv {
        pool,
        registry: &ctx.app.flags,
        site_admin_id: Some(sa_id),
        domain_root_account_id: Some(ctx.domain_root_account.id),
        local: ctx.app.test_mode,
    };
    let mut pflags = PolicyFlags::new(&ctx.app.flags);
    let is_teacher_or_not_enrolled = pflags
        .settle(&fenv, |features| {
            let p = Policy::new(&facts, features, now);
            let Some(c) = facts.courses.get(&CourseId(course.id)) else {
                return true;
            };
            let enrolled = facts
                .enrollments
                .iter()
                .any(|e| e.course == CourseId(course.id) && e.user == UserId(uid) && e.workflow_state != "deleted");
            if !enrolled {
                return true;
            }
            const RIGHTS: &[&str] = &[
                "read_as_admin",
                "manage_grades",
                "manage_assignments_add",
                "manage_assignments_edit",
                "manage_assignments_delete",
                "manage_course_content_add",
                "manage_course_content_edit",
                "manage_course_content_delete",
            ];
            RIGHTS.iter().any(|r| p.grants(c, Some(UserId(uid)), r))
        })
        .await?;
    if is_teacher_or_not_enrolled {
        return Ok(HashSet::new());
    }
    let user_ids = if mdb::course_user_has_been_observer(pool, course.id, uid).await? {
        let obs = mdb::observed_student_ids(pool, course.id, uid).await?;
        if obs.is_empty() {
            return Ok(HashSet::new());
        }
        let mut v = vec![uid];
        v.extend(obs);
        v
    } else {
        vec![uid]
    };

    let mut asg_map: HashMap<i64, Vec<i64>> = HashMap::new();
    let mut quiz_map: HashMap<i64, Vec<i64>> = HashMap::new();
    let mut page_map: HashMap<i64, Vec<i64>> = HashMap::new();
    let mut disc_map: HashMap<i64, Vec<i64>> = HashMap::new();
    for tag in bundle.tags.values() {
        let Some(cid) = tag.content_id else { continue };
        match tag.content_type.as_deref() {
            Some("Assignment") => asg_map.entry(cid).or_default().push(tag.id),
            Some("Quizzes::Quiz") => quiz_map.entry(cid).or_default().push(tag.id),
            Some("WikiPage") => page_map.entry(cid).or_default().push(tag.id),
            Some("DiscussionTopic") => disc_map.entry(cid).or_default().push(tag.id),
            _ => {}
        }
    }

    let mut unreleased = HashSet::new();
    let vis_asgs = if !asg_map.is_empty() || !disc_map.is_empty() {
        mdb::visible_assignment_ids_for_students(pool, course.id, &user_ids).await?
    } else {
        HashSet::new()
    };
    for (aid, tag_ids) in &asg_map {
        if !vis_asgs.contains(aid) {
            unreleased.extend(tag_ids);
        }
    }
    if !quiz_map.is_empty() {
        let vis_quizzes = mdb::visible_quiz_ids_for_students(pool, course.id, &user_ids).await?;
        for (qid, tag_ids) in &quiz_map {
            if !vis_quizzes.contains(qid) {
                unreleased.extend(tag_ids);
            }
        }
    }
    if !page_map.is_empty() {
        let vis_pages = mdb::visible_wiki_page_ids_for_students(pool, course.id, &user_ids).await?;
        for (pid, tag_ids) in &page_map {
            if !vis_pages.contains(pid) {
                unreleased.extend(tag_ids);
            }
        }
    }
    if !disc_map.is_empty() {
        let vis_discs = mdb::visible_discussion_ids_for_students(pool, course.id, &user_ids, &vis_asgs).await?;
        for (did, tag_ids) in &disc_map {
            if !vis_discs.contains(did) {
                unreleased.extend(tag_ids);
            }
        }
    }
    Ok(unreleased)
}

/// `CoursePacePresenter.new(pace).as_json`.
pub async fn course_pace_json(
    ctx: &crate::ctx::Ctx,
    pool: &canvas_db::PgPool,
    pace: &PaceModel,
    course: &CourseRow,
    term: &TermRow,
    all_paces: &[CoursePaceRow],
    skip_selected_days: bool,
    mastery_paths_enabled: bool,
    zones: &PaceZones,
    now: NaiveDateTime,
) -> Result<Value, Fallback> {
    let mut tag_ids: Vec<i64> = pace.items.iter().map(|i| i.module_item_id).collect();
    tag_ids.sort_unstable();
    tag_ids.dedup();
    let tags = db::content_tags_by_ids(pool, &tag_ids).await?;
    let bundle = TagBundle::load(pool, tags).await?;

    let unreleased_tags = if mastery_paths_enabled {
        if let Some(uid) = pace.user_id {
            unreleased_item_statuses(ctx, course, uid, &bundle, now).await?
        } else {
            HashSet::new()
        }
    } else {
        HashSet::new()
    };

    // Submission statuses (for student paces)
    let mut sub_statuses: HashMap<i64, &'static str> = HashMap::new();
    if let Some(uid) = pace.user_id {
        let mut assignment_to_mi: HashMap<i64, i64> = HashMap::new();
        for (&mi_id, &aid) in &bundle.assignment_ids {
            assignment_to_mi.insert(aid, mi_id);
        }
        for aid in db::missing_submission_assignment_ids(pool, course.id, uid).await? {
            if let Some(&mi_id) = assignment_to_mi.get(&aid) {
                sub_statuses.insert(mi_id, "missing");
            }
        }
        for aid in db::late_submission_assignment_ids(pool, course.id, uid).await? {
            if let Some(&mi_id) = assignment_to_mi.get(&aid) {
                sub_statuses.insert(mi_id, "late");
            }
        }
    }

    // Group items by context_module, preserving item order within each module.
    // Persisted paces join `content_tags` (dropping missing tags); unsaved paces call `ppmi.module_item.context_module`.
    let mut grouped: Vec<(i64, Vec<&PaceItemModel>)> = Vec::new();
    let mut mod_idx: HashMap<i64, usize> = HashMap::new();
    let persisted = pace.id.is_some();
    for item in &pace.items {
        let Some(tag) = bundle.tags.get(&item.module_item_id) else {
            if persisted {
                continue;
            }
            return Err(Fallback::nil_method("context_module"));
        };
        let Some(cm_id) = tag.context_module_id.filter(|id| bundle.modules.contains_key(id)) else {
            // `group_by` groups under `nil`, then `modules_json` calls `context_module.id`
            return Err(Fallback::nil_method("id"));
        };
        if let Some(&idx) = mod_idx.get(&cm_id) {
            grouped[idx].1.push(item);
        } else {
            mod_idx.insert(cm_id, grouped.len());
            grouped.push((cm_id, vec![item]));
        }
    }
    grouped.sort_by_key(|(cm_id, _)| bundle.modules[cm_id].position.unwrap_or(i32::MAX));

    let mut modules_json = Vec::with_capacity(grouped.len());
    for (cm_id, items) in grouped {
        let cm = &bundle.modules[&cm_id];
        let mut items_json = Vec::with_capacity(items.len());
        for ppmi in items {
            let tag = &bundle.tags[&ppmi.module_item_id];
            let assignment_id = bundle.assignment_ids.get(&tag.id).copied();
            let pts = bundle.points_possible.get(&tag.id).copied().flatten();
            let submission_status = sub_statuses.get(&tag.id).copied().unwrap_or("");
            let unreleased = if unreleased_tags.contains(&tag.id) { Value::Bool(true) } else { Value::Null };
            let mut item_obj = Map::new();
            item_obj.insert("id".into(), json!(ppmi.id));
            item_obj.insert("duration".into(), json!(ppmi.duration));
            item_obj.insert("course_pace_id".into(), json!(ppmi.course_pace_id));
            item_obj.insert("root_account_id".into(), json!(ppmi.root_account_id));
            item_obj.insert("module_item_id".into(), json!(tag.id));
            item_obj.insert("assignment_title".into(), json!(tag.title));
            item_obj.insert("assignment_id".into(), json!(assignment_id));
            item_obj.insert("points_possible".into(), round_if_whole(pts));
            item_obj.insert("assignment_link".into(), json!(format!("/courses/{}/modules/items/{}", course.id, tag.id)));
            item_obj.insert("position".into(), json!(tag.position));
            item_obj.insert("module_item_type".into(), json!(tag.content_type));
            item_obj.insert("published".into(), json!(tag.workflow_state == "active"));
            item_obj.insert("submission_status".into(), json!(submission_status));
            item_obj.insert("unreleased".into(), unreleased);
            items_json.push(Value::Object(item_obj));
        }
        let mut mod_obj = Map::new();
        mod_obj.insert("id".into(), json!(cm.id));
        mod_obj.insert("name".into(), json!(cm.name));
        mod_obj.insert("position".into(), json!(cm.position));
        mod_obj.insert("items".into(), Value::Array(items_json));
        modules_json.push(Value::Object(mod_obj));
    }

    let (start_dt, start_ctx, end_date, end_ctx) =
        pace_start_and_end_dates(pool, pace, course, term, all_paces, zones, now).await?;
    let context_id = pace.user_id.or(pace.course_section_id).unwrap_or(pace.course_id);
    let context_type = if pace.user_id.is_some() {
        "Enrollment"
    } else if pace.course_section_id.is_some() {
        "Section"
    } else {
        "Course"
    };
    let weighting = decode_assignments_weighting(pace.assignments_weighting.as_deref())?;

    let mut obj = Map::new();
    obj.insert("id".into(), json!(pace.id));
    obj.insert("course_id".into(), json!(pace.course_id));
    obj.insert("course_section_id".into(), json!(pace.course_section_id));
    obj.insert("user_id".into(), json!(pace.user_id));
    obj.insert("workflow_state".into(), json!(pace.workflow_state));
    obj.insert("exclude_weekends".into(), json!(pace.weekends_excluded(skip_selected_days)));
    obj.insert("selected_days_to_skip".into(), json!(pace.selected_days_to_skip));
    obj.insert("hard_end_dates".into(), json!(pace.hard_end_dates));
    obj.insert("created_at".into(), fmt_opt_time(pace.created_at));
    obj.insert("updated_at".into(), fmt_opt_time(pace.updated_at));
    obj.insert("published_at".into(), fmt_opt_time(pace.published_at));
    obj.insert("root_account_id".into(), json!(pace.root_account_id));
    obj.insert("modules".into(), Value::Array(modules_json));
    obj.insert("context_id".into(), json!(context_id));
    obj.insert("assignments_weighting".into(), weighting);
    obj.insert("time_to_complete_calendar_days".into(), json!(pace.time_to_complete_calendar_days.unwrap_or(0)));
    obj.insert("context_type".into(), json!(context_type));
    obj.insert("start_date".into(), Value::String(fmt_time(start_dt)));
    obj.insert("start_date_context".into(), json!(start_ctx));
    obj.insert("end_date".into(), json!(end_date.map(|d| zones.midnight_json(d, false))));
    obj.insert("end_date_context".into(), json!(end_ctx));
    Ok(Value::Object(obj))
}

/// `CoursePacing::PaceContextsPresenter.applied_pace_for`.
pub fn applied_pace_json(
    pace: &CoursePaceRow,
    course: &CourseRow,
    sections_by_id: &HashMap<i64, String>,
    users_by_id: &HashMap<i64, Option<String>>,
    duration_sums: &HashMap<i64, i64>,
) -> Value {
    let (name, kind) = if let Some(uid) = pace.user_id {
        (users_by_id.get(&uid).and_then(|n| n.clone()), "StudentEnrollment")
    } else if let Some(sid) = pace.course_section_id {
        (sections_by_id.get(&sid).cloned(), "Section")
    } else {
        (course.name.clone(), "Course")
    };
    let duration = duration_sums.get(&pace.id).copied().unwrap_or(0) + 1;
    let mut obj = Map::new();
    obj.insert("name".into(), json!(name));
    obj.insert("type".into(), json!(kind));
    obj.insert("duration".into(), json!(duration));
    obj.insert("last_modified".into(), fmt_opt_time(pace.published_at));
    Value::Object(obj)
}

/// `CoursePacing::PaceContextsPresenter.as_json`.
pub fn pace_context_json(
    name: Option<&str>,
    kind: &'static str,
    item_id: i64,
    associated_section_count: Option<i64>,
    associated_student_count: Option<i64>,
    applied_pace: Option<Value>,
    on_pace: Option<bool>,
) -> Value {
    let mut obj = Map::new();
    obj.insert("name".into(), json!(name));
    obj.insert("type".into(), json!(kind));
    obj.insert("item_id".into(), json!(item_id));
    obj.insert("associated_section_count".into(), json!(associated_section_count));
    obj.insert("associated_student_count".into(), json!(associated_student_count));
    obj.insert("applied_pace".into(), applied_pace.unwrap_or(Value::Null));
    obj.insert("on_pace".into(), json!(on_pace));
    Value::Object(obj)
}

/// `BlackoutDate#as_json(include_root: false)`.
pub fn blackout_date_json(bd: &BlackoutDateRow) -> Value {
    let mut obj = Map::new();
    obj.insert("id".into(), json!(bd.id));
    obj.insert("context_type".into(), json!(bd.context_type));
    obj.insert("context_id".into(), json!(bd.context_id));
    obj.insert("start_date".into(), json!(fmt_date(bd.start_date)));
    obj.insert("end_date".into(), json!(fmt_date(bd.end_date)));
    obj.insert("event_title".into(), json!(bd.event_title));
    obj.insert("created_at".into(), Value::String(fmt_time(bd.created_at)));
    obj.insert("updated_at".into(), Value::String(fmt_time(bd.updated_at)));
    obj.insert("root_account_id".into(), json!(bd.root_account_id));
    Value::Object(obj)
}

/// `CalendarEvent#as_json(include_root: false)`.
pub fn calendar_event_json(ce: &CalendarEventRow) -> Value {
    let mut obj = Map::new();
    obj.insert("id".into(), json!(ce.id));
    obj.insert("title".into(), json!(ce.title));
    obj.insert("description".into(), json!(ce.description));
    obj.insert("location_name".into(), json!(ce.location_name));
    obj.insert("location_address".into(), json!(ce.location_address));
    obj.insert("start_at".into(), fmt_opt_time(ce.start_at));
    obj.insert("end_at".into(), fmt_opt_time(ce.end_at));
    obj.insert("context_id".into(), json!(ce.context_id));
    obj.insert("context_type".into(), json!(ce.context_type));
    obj.insert("workflow_state".into(), json!(ce.workflow_state));
    obj.insert("created_at".into(), Value::String(fmt_time(ce.created_at)));
    obj.insert("updated_at".into(), Value::String(fmt_time(ce.updated_at)));
    obj.insert("user_id".into(), json!(ce.user_id));
    obj.insert("all_day".into(), json!(ce.all_day.unwrap_or(false)));
    obj.insert("all_day_date".into(), ce.all_day_date.map_or(Value::Null, |d| json!(fmt_date(d))));
    obj.insert("deleted_at".into(), fmt_opt_time(ce.deleted_at));
    obj.insert("cloned_item_id".into(), json!(ce.cloned_item_id));
    obj.insert("context_code".into(), json!(ce.context_code));
    obj.insert("migration_id".into(), json!(ce.migration_id));
    obj.insert("time_zone_edited".into(), json!(ce.time_zone_edited.as_deref().unwrap_or("")));
    obj.insert("parent_calendar_event_id".into(), json!(ce.parent_calendar_event_id));
    obj.insert("effective_context_code".into(), json!(ce.effective_context_code));
    obj.insert("participants_per_appointment".into(), json!(ce.participants_per_appointment));
    obj.insert("override_participants_per_appointment".into(), json!(ce.override_participants_per_appointment));
    obj.insert("comments".into(), json!(ce.comments));
    obj.insert("timetable_code".into(), json!(ce.timetable_code));
    obj.insert("web_conference_id".into(), json!(ce.web_conference_id));
    obj.insert("root_account_id".into(), json!(ce.root_account_id));
    obj.insert("important_dates".into(), json!(ce.important_dates));
    obj.insert("rrule".into(), json!(ce.rrule));
    obj.insert("series_uuid".into(), json!(ce.series_uuid));
    obj.insert("series_head".into(), json!(ce.series_head));
    obj.insert("blackout_date".into(), json!(ce.blackout_date));
    Value::Object(obj)
}

/// `Api::V1::Progress#progress_json`.
pub fn progress_json(p: &ProgressRow, origin: &str) -> Result<Value, Fallback> {
    let pending = matches!(p.workflow_state.as_str(), "queued" | "running" | "waiting_for_external_tool");
    let results = if !pending {
        if let Some(raw) = p.results.as_deref().filter(|s| !s.trim().is_empty()) {
            let y = raised::yaml(raw)?;
            if matches!(y, YamlVal::Nil) { None } else { Some(raised::yaml_json_utc(&y)?) }
        } else {
            None
        }
    } else {
        None
    };
    let progress = canvas_jobs::progress::Progress {
        id: p.id,
        context_id: p.context_id,
        context_type: p.context_type.clone(),
        user_id: p.user_id,
        tag: p.tag.clone(),
        completion: p.completion,
        delayed_job_id: p.delayed_job_id.clone(),
        workflow_state: p.workflow_state.clone(),
        created_at: p.created_at,
        updated_at: p.updated_at,
        message: p.message.clone(),
        results: p.results.clone(),
    };
    Ok(progress.json(results, origin))
}
