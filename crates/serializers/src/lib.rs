//! The core API serializers (`lib/api/v1/{user,section}.rb`) as pure
//! functions over rows loaded in batches ([`Rows`]) and one request's
//! [`Policy`]. A serializer returns the JSON object Rails builds, keys in
//! Rails' order. A projection can request another module progression,
//! report a stored-data error, or identify a missing caller preload.

use std::collections::{BTreeSet, HashMap, HashSet};

use canvas_db::serializer_course_rows as cdb;
use canvas_db::serializer_rows as db;
use canvas_policy::Policy;
use canvas_policy::enrollment_facts::GroupScope;
use canvas_policy::facts::Settings;
use canvas_policy::ids::{AccountId, CourseId, UserId};
use chrono::NaiveDateTime;
use serde_json::{Map, Value};

pub mod account;
pub mod assignment;
pub mod assignment_group;
pub mod avatar;
pub mod attachment;
pub mod course;
pub mod context_module;
pub mod discussion;
pub mod enrollment;
pub mod locked_for;
pub mod group;
pub mod section;
pub mod submission;
pub mod submissions_ext;
pub mod sis;
pub mod user;

/// Projection is synchronous. The caller can load a requested lock and
/// retry with the same rows. The other variants are terminal errors.
#[derive(Clone, Debug, PartialEq)]
pub enum ProjectionError {
    AssignmentLock(i64),
    AttachmentLock(i64),
    DiscussionLock { topic: i64, user: i64 },
    SigningKey,
    RecordNotFound,
    PreviewRoute(String),
    InvalidYaml(Box<canvas_db::serializer_assignment_rows::YamlError>),
    NilMethod(&'static str),
    UnknownBlueprintClass(String),
    SerializedColumn { name: &'static str, expected: &'static str, raw: Option<String> },
    ModuleYaml(Box<canvas_db::modules_rows::StoredYamlError>),
    /// The content renderer has already recorded the exception.
    RenderError,
    DatabaseError,
    /// Invariant violation in the caller's batch of rows or policy facts.
    Missing(&'static str),
}

/// `api_user_content` rendered ahead of serializing, by `location` (an asset
/// string such as `assignment_12`): the raw HTML it was rendered from, and the
/// output or the exception raised while rendering it.
pub type PreRendered = HashMap<String, (String, Result<String, ProjectionError>)>;

/// The pre-rendered output for `raw` at `location`, if the web layer made one.
pub(crate) fn pre_rendered(map: &PreRendered, location: &str, raw: Option<&str>) -> Option<Result<Option<String>, ProjectionError>> {
    let raw = raw?;
    let (pre_raw, out) = map.get(location)?;
    (pre_raw == raw).then(|| out.clone().map(Some))
}

pub type Json = Result<Map<String, Value>, ProjectionError>;

/// Deserialize serialized attributes as Rails renders them, including nested
/// times, symbols and non-string members of array columns.
fn stored_json(raw: Option<&str>) -> Result<Value, ProjectionError> {
    let Some(raw) = raw.filter(|s| !s.trim().is_empty()) else { return Ok(Value::Null) };
    canvas_db::serializer_assignment_rows::decode_yaml(raw)
        .and_then(|v| v.as_json_utc())
        .map_err(|e| ProjectionError::InvalidYaml(Box::new(e)))
}

fn stored_hash(name: &'static str, raw: Option<&str>) -> Json {
    match stored_json(raw)? {
        Value::Null => Ok(Map::new()),
        Value::Object(hash) => Ok(hash),
        _ => Err(ProjectionError::SerializedColumn { name, expected: "Hash", raw: raw.map(str::to_owned) }),
    }
}

#[cfg(test)]
mod stored_columns {
    use super::*;

    #[test]
    fn serialized_hash_preserves_nested_member_types() {
        let hash = stored_hash("integration_data", Some("---\n:ids: [1, true, ~]")).unwrap();
        assert_eq!(hash["ids"], serde_json::json!([1, true, null]));
        assert!(stored_hash("integration_data", None).unwrap().is_empty());
    }

    #[test]
    fn wrong_column_type_keeps_the_original_input() {
        assert_eq!(stored_hash("restrictions", Some("[]")), Err(ProjectionError::SerializedColumn {
            name: "restrictions", expected: "Hash", raw: Some("[]".into()),
        }));
    }
}

pub struct Course {
    pub row: db::Course,
    pub settings: Settings,
}

pub struct Account {
    pub row: db::Account,
    pub settings: Settings,
}

/// What a serializer call needs loaded.
#[derive(Clone, Debug, Default)]
pub struct Need {
    /// The `@context` course.
    pub course: Option<i64>,
    pub users: Vec<i64>,
    pub enrollments: Vec<i64>,
    pub sections: Vec<i64>,
    /// Observed students' enrollments in `course` (`include[]=observed_users`).
    pub observed: bool,
    /// Section `total_students` and `user_count`.
    pub section_counts: bool,
    /// The courses `course_json` builds.
    pub course_json: Vec<i64>,
    /// The accounts `account_json` builds.
    pub account_json: Vec<i64>,
    /// `@current_user`, whose course nicknames `course_json` reads.
    pub viewer: Option<i64>,
    /// `include[]=current_grading_period_scores`: `course`'s grading periods
    /// and its students' period scores, for `user_json`'s enrollments.
    pub current_period_scores: bool,
}

/// Every row the serializers read, loaded once per request.
#[derive(Default)]
pub struct Rows {
    pub users: HashMap<i64, db::User>,
    /// Per user, every login in position order.
    pub pseudonyms: HashMap<i64, Vec<db::Pseudonym>>,
    pub pseudonyms_by_id: HashMap<i64, db::Pseudonym>,
    pub emails: HashMap<i64, String>,
    pub profiles: HashMap<i64, db::Profile>,
    pub enrollments: HashMap<i64, db::Enrollment>,
    pub sections: HashMap<i64, db::Section>,
    pub courses: HashMap<i64, Course>,
    pub accounts: HashMap<i64, Account>,
    pub roles: HashMap<i64, String>,
    pub scores: HashMap<i64, db::Score>,
    /// `@_sis_enrollment_pseudonym_cache` of the context course.
    pub enrollment_sis: HashMap<i64, i64>,
    /// Observed user -> their not-ended student enrollments in the course.
    pub observed: HashMap<i64, Vec<i64>>,
    pub section_counts: HashMap<i64, (i64, i64)>,
    pub admin_analytics_tool: bool,
    /// `roster_user_custom_links`' course placements (`student_context_card`
    /// display hashes) and the users who have been students there, when the
    /// caller computed them; `None` keeps the admin analytics fallback.
    pub roster_custom_links: Option<(Vec<Value>, std::collections::HashSet<i64>)>,
    /// `Need::course_json` rows: the course columns `course_json` reads.
    pub course_details: HashMap<i64, cdb::Course>,
    /// `course_json`'s `tabs` (`tabs_available_json`) per course, when the
    /// caller computed them; load one entry per requested course.
    pub course_tabs: HashMap<i64, Value>,
    /// Course image and banner attachment URLs, resolved in the request's domain.
    pub course_attributes: HashMap<i64, Map<String, Value>>,
    pub course_images: HashMap<(i64, &'static str), Option<String>>,
    /// `course_json`'s `needs_grading_count` per course, when the caller
    /// computed it (`None` in the map: not a participating instructor).
    pub course_needs_grading: Option<HashMap<i64, Option<i64>>>,
    pub terms: HashMap<i64, cdb::Term>,
    /// Each term-with-overrides' `enrollment_dates_overrides`:
    /// `(enrollment_type, start_at, end_at)` in id order.
    pub term_overrides: HashMap<i64, Vec<(String, Option<chrono::NaiveDateTime>, Option<chrono::NaiveDateTime>)>>,
    /// Every loaded account's `account_json` columns, when any course or
    /// account json is needed.
    pub account_details: HashMap<i64, cdb::Account>,
    /// Course -> `(user, active)` teachers in `order(:sortable_name)`.
    pub teachers: HashMap<i64, Vec<(i64, bool)>>,
    pub student_counts: HashMap<i64, i64>,
    pub templated_accounts: HashMap<i64, Vec<(i64, Option<String>)>>,
    pub blueprints: HashSet<i64>,
    /// Course -> its full blueprint template's `(use_default_restrictions_by_type,
    /// default_restrictions, default_restrictions_by_type)`.
    pub blueprint_templates: HashMap<i64, (bool, Option<String>, Option<String>)>,
    /// Course -> every section id, deleted ones included.
    pub course_sections: HashMap<i64, Vec<i64>>,
    /// Courses with an active course-level grading period group.
    pub grading_period_courses: HashSet<i64>,
    /// Course -> its active course groups, then its term's active group.
    pub period_groups: HashMap<i64, Vec<cdb::CoursePeriodGroup>>,
    /// Grading period group -> its active grading periods.
    pub grading_periods: HashMap<i64, Vec<cdb::GradingPeriod>>,
    /// `(enrollment, grading period)` -> the active grading period score.
    pub period_scores: HashMap<(i64, i64), db::Score>,
    /// `Need::current_period_scores` was set.
    pub current_period_scores_loaded: bool,
    pub viewer_nicknames: bool,
    /// The viewer's `course_nickname` per `course_json` course, when
    /// `viewer_nicknames`; `None` for a legacy inline preference hash.
    pub viewer_course_nicknames: Option<HashMap<i64, String>>,
    /// Grading standards referenced by loaded courses or accounts.
    pub grading_standards: HashMap<i64, canvas_db::grading_config_rows::Standard>,
    /// Course -> `final_grades_override` flag state, filled by callers that
    /// resolved it. A course with `allow_final_grade_override` missing here is unported.
    pub final_grades_override: HashMap<i64, bool>,
    /// True when any `brand_configs` row has mobile CSS/JS overrides (for `api_user_content`).
    pub has_brand_overrides: bool,
    /// `request.protocol` + `HostUrl.context_host`, for `course_json`'s
    /// `html_url`; `None` leaves that include unported.
    pub context_origin: Option<String>,
    /// `api_user_content` output the web layer rendered before serializing.
    pub user_content: PreRendered,
    /// Course -> its `accessibility_course_statistics` row.
    pub accessibility_course_statistics: HashMap<i64, cdb::AccessibilityCourseStatistic>,
    /// Course -> total bytes used for `storage_quota_used_mb`.
    pub storage_quota_used_bytes: HashMap<i64, i64>,
    /// Term grading period group -> all grading periods (`include[]=grading_periods`).
    pub term_grading_periods: HashMap<i64, Vec<cdb::TermGradingPeriod>>,
    /// Course -> latest 5 syllabus versions (`include[]=syllabus_versions`).
    pub syllabus_versions: HashMap<i64, Vec<cdb::SyllabusVersionRow>>,
    /// User -> name for `syllabus_versions` `edited_by`.
    pub syllabus_version_users: HashMap<i64, Option<String>>,
    /// Account -> `a11y_checker_account_statistics?` flag state (filled by callers).
    pub a11y_checker_stats_enabled: HashMap<i64, bool>,
    /// Account -> `syllabus_versioning` flag state (filled by callers).
    pub syllabus_versioning_enabled: HashMap<i64, bool>,
    /// Default shard id (`switchman_shards.id WHERE "default"`), or 0 when single-shard.
    pub default_shard_id: i64,
    /// Loaded users with a `fake_student` preference and a `StudentViewEnrollment`
    /// (`User#fake_student?`); `fake_students_loaded` says `load` filled it.
    pub fake_students: HashSet<i64>,
    pub fake_students_loaded: bool,
    /// `HostUrl.default_host`, when the caller knows it: `avatar_url_for_user`
    /// rewrites a thumbnail stored on that host (`Account.find_by_domain`).
    pub default_host: Option<String>,
}

fn uniq(ids: impl IntoIterator<Item = i64>) -> Vec<i64> {
    ids.into_iter().collect::<BTreeSet<_>>().into_iter().collect()
}

impl Rows {
    /// About a dozen queries, however many rows.
    pub async fn load(pool: &canvas_db::PgPool, need: &Need, domain_root: i64) -> Result<Rows, canvas_db::Error> {
        let mut rows = Rows::default();
        let mut enrollments = db::enrollments(pool, &uniq(need.enrollments.iter().copied())).await?;
        let mut observed = vec![];
        if let (true, Some(course)) = (need.observed, need.course) {
            observed = uniq(
                enrollments
                    .iter()
                    .filter(|e| e.kind == "ObserverEnrollment")
                    .filter_map(|e| e.associated_user_id),
            );
            for e in db::not_ended_student_enrollments(pool, course, &observed).await? {
                rows.observed.entry(e.user_id).or_default().push(e.id);
                enrollments.push(e);
            }
        }
        let course_json = uniq(need.course_json.iter().copied());
        if !course_json.is_empty() {
            for (course, user, active) in cdb::teachers(pool, &course_json).await? {
                rows.teachers.entry(course).or_default().push((user, active));
            }
            for (course, section) in cdb::course_sections(pool, &course_json).await? {
                rows.course_sections.entry(course).or_default().push(section);
            }
            if let Some(viewer) = need.viewer {
                rows.viewer_nicknames = cdb::has_course_nicknames(pool, viewer).await?;
                if rows.viewer_nicknames && !course_json.is_empty() {
                    rows.viewer_course_nicknames =
                        cdb::course_nicknames(pool, viewer, &course_json).await?.map(|v| v.into_iter().collect());
                }
            }
            rows.has_brand_overrides = canvas_db::discussions_store::has_brand_overrides(pool).await?;
            rows.default_shard_id = canvas_db::default_shard_id(pool).await?;
        }
        let teachers = rows.teachers.values().flatten().map(|(u, _)| *u);
        let enrolled = enrollments.iter().map(|e| e.user_id);
        let user_ids = uniq(need.users.iter().copied().chain(observed).chain(enrolled).chain(teachers));
        let course_sections = rows.course_sections.values().flatten().copied();
        let section_ids = uniq(
            need.sections.iter().copied().chain(enrollments.iter().map(|e| e.course_section_id)).chain(course_sections),
        );
        let sections = db::sections(pool, &section_ids).await?;
        let course_ids = uniq(
            need.course
                .into_iter()
                .chain(course_json.iter().copied())
                .chain(enrollments.iter().map(|e| e.course_id))
                .chain(sections.iter().map(|s| s.course_id)),
        );
        let courses = db::courses(pool, &course_ids).await?;
        if !course_json.is_empty() {
            rows.course_details = cdb::courses(pool, &course_json).await?.into_iter().map(|c| (c.id, c)).collect();
            let terms = uniq(rows.course_details.values().map(|c| c.enrollment_term_id));
            rows.terms = cdb::terms(pool, &terms).await?.into_iter().map(|t| (t.id, t)).collect();
            let with_overrides: Vec<i64> = rows.terms.values().filter(|t| t.has_overrides).map(|t| t.id).collect();
            if !with_overrides.is_empty() {
                for (term, kind, start, end) in cdb::term_date_overrides(pool, &with_overrides).await? {
                    rows.term_overrides.entry(term).or_default().push((kind, start, end));
                }
            }
            rows.student_counts = cdb::student_counts(pool, &course_json).await?.into_iter().collect();
            for (course, id, name) in cdb::templated_accounts(pool, &course_json).await? {
                rows.templated_accounts.entry(course).or_default().push((id, name));
            }
            rows.blueprints = cdb::blueprints(pool, &course_json).await?.into_iter().collect();
            if !rows.blueprints.is_empty() {
                let ids: Vec<i64> = rows.blueprints.iter().copied().collect();
                for (course, by_type, defaults, defaults_by_type) in cdb::full_master_templates(pool, &ids).await? {
                    rows.blueprint_templates.insert(course, (by_type, defaults, defaults_by_type));
                }
            }
            rows.grading_period_courses =
                cdb::courses_with_grading_period_groups(pool, &course_json).await?.into_iter().collect();
            for st in cdb::accessibility_course_statistics(pool, &course_json).await? {
                rows.accessibility_course_statistics.insert(st.course_id, st);
            }
            rows.storage_quota_used_bytes =
                cdb::storage_quota_used_bytes(pool, &course_json).await?.into_iter().collect();
            let term_gpg_ids = uniq(rows.terms.values().filter_map(|t| t.grading_period_group_id));
            if !term_gpg_ids.is_empty() {
                for gp in cdb::all_grading_periods(pool, &term_gpg_ids).await? {
                    rows.term_grading_periods
                        .entry(gp.grading_period_group_id)
                        .or_default()
                        .push(gp);
                }
            }
            let mut sv_uids = Vec::new();
            for sv in cdb::syllabus_versions(pool, &course_json).await? {
                if let Some(uid) = sv.user_id {
                    sv_uids.push(uid);
                }
                rows.syllabus_versions.entry(sv.course_id).or_default().push(sv);
            }
            let sv_uids = uniq(sv_uids);
            if !sv_uids.is_empty() {
                rows.syllabus_version_users = cdb::user_names(pool, &sv_uids).await?.into_iter().collect();
            }
        }
        let students: Vec<i64> = enrollments.iter().filter(|e| enrollment::is_student(&e.kind)).map(|e| e.id).collect();
        for s in db::course_scores(pool, &students).await? {
            rows.scores.insert(s.enrollment_id, s);
        }
        let mut period_courses = course_json.clone();
        rows.current_period_scores_loaded = need.current_period_scores;
        if need.current_period_scores {
            period_courses.extend(need.course.filter(|c| !course_json.contains(c)));
        }
        if !period_courses.is_empty() {
            for g in cdb::course_period_groups(pool, &period_courses).await? {
                rows.period_groups.entry(g.course_id).or_default().push(g);
            }
            for list in rows.period_groups.values_mut() {
                list.sort_by_key(|g| !g.course_group);
            }
            let groups = uniq(rows.period_groups.values().flatten().map(|g| g.id));
            if !groups.is_empty() {
                for p in cdb::active_grading_periods(pool, &groups).await? {
                    rows.grading_periods.entry(p.grading_period_group_id).or_default().push(p);
                }
                let periods: Vec<i64> = rows.grading_periods.values().flatten().map(|p| p.id).collect();
                for (gp, s) in db::grading_period_scores(pool, &students, &periods).await? {
                    rows.period_scores.insert((s.enrollment_id, gp), s);
                }
            }
        }
        rows.roles = db::role_names(pool, &uniq(enrollments.iter().map(|e| e.role_id))).await?.into_iter().collect();
        if let Some(course) = need.course {
            rows.enrollment_sis = db::enrollment_sis_pseudonyms(pool, course, &user_ids).await?.into_iter().collect();
        }
        for u in db::users(pool, &user_ids).await? {
            rows.users.insert(u.id, u);
        }
        let fake: Vec<i64> = rows
            .users
            .values()
            .filter(|u| canvas_policy::facts::Settings::parse(u.preferences.as_deref()).truthy("fake_student"))
            .map(|u| u.id)
            .collect();
        if !fake.is_empty() {
            rows.fake_students = db::student_view_users(pool, &fake).await?.into_iter().collect();
        }
        rows.fake_students_loaded = true;
        let logins = db::pseudonyms(pool, &user_ids).await?;
        let extra = uniq(
            rows.enrollment_sis
                .values()
                .copied()
                .chain(enrollments.iter().filter_map(|e| e.sis_pseudonym_id))
                .filter(|id| !logins.iter().any(|p| p.id == *id)),
        );
        for p in logins.into_iter().chain(db::pseudonyms_by_id(pool, &extra).await?) {
            rows.pseudonyms_by_id.insert(p.id, p.clone());
            if user_ids.contains(&p.user_id) {
                rows.pseudonyms.entry(p.user_id).or_default().push(p);
            }
        }
        for list in rows.pseudonyms.values_mut() {
            list.sort_by_key(|p| (p.position, p.id));
            list.dedup_by_key(|p| p.id);
        }
        rows.emails = db::emails(pool, &user_ids).await?.into_iter().collect();
        for p in db::profiles(pool, &user_ids).await? {
            rows.profiles.insert(p.user_id, p);
        }
        let account_ids = uniq(
            courses
                .iter()
                .flat_map(|c| [c.account_id, c.root_account_id])
                .chain(rows.pseudonyms_by_id.values().map(|p| p.account_id))
                .chain([domain_root])
                .chain(need.account_json.iter().copied())
                .chain(rows.terms.values().map(|t| t.root_account_id))
                .chain(canvas_db::accounts::special(pool, "default").await?.map(|a| a.id)),
        );
        for a in db::accounts_with_chain(pool, &account_ids).await? {
            let settings = Settings::parse(a.settings.as_deref());
            rows.accounts.insert(a.id, Account { row: a, settings });
        }
        if !course_json.is_empty() || !need.account_json.is_empty() {
            let ids: Vec<i64> = rows.accounts.keys().copied().collect();
            rows.account_details = cdb::accounts(pool, &ids).await?.into_iter().map(|a| (a.id, a)).collect();
        }
        for c in courses {
            let settings = Settings::parse(c.settings.as_deref());
            rows.courses.insert(c.id, Course { row: c, settings });
        }
        let std_ids = uniq(
            rows.courses
                .values()
                .filter_map(|c| c.row.grading_standard_id)
                .chain(rows.accounts.values().filter_map(|a| a.row.grading_standard_id))
                .filter(|&id| id > 0),
        );
        if !std_ids.is_empty() {
            for s in canvas_db::grading_config_rows::standards(
                pool,
                &canvas_db::grading_config_rows::Scope::Ids(std_ids),
            )
            .await?
            {
                rows.grading_standards.insert(s.id, s);
            }
        }
        if need.section_counts {
            let counts = db::section_counts(pool, &section_ids).await?;
            rows.section_counts = counts.into_iter().map(|(id, t, u)| (id, (t, u))).collect();
        }
        rows.admin_analytics_tool = db::any_admin_analytics_tool(pool).await?;
        rows.sections = sections.into_iter().map(|s| (s.id, s)).collect();
        rows.enrollments = enrollments.into_iter().map(|e| (e.id, e)).collect();
        Ok(rows)
    }

    /// What the policy loader must load for these rows and `viewer`.
    pub fn policy_scope(&self, viewer: Option<i64>, domain_root: i64) -> GroupScope {
        GroupScope {
            users: uniq(self.users.keys().copied().chain(viewer)).into_iter().map(UserId).collect(),
            accounts: uniq(self.accounts.keys().copied().chain([domain_root])).into_iter().map(AccountId).collect(),
            courses: uniq(self.courses.keys().copied()).into_iter().map(CourseId).collect(),
            enrollments: uniq(self.enrollments.keys().copied()),
            course_sections: uniq(self.sections.keys().copied()),
            ..GroupScope::default()
        }
    }
}

/// One request's serializer inputs: the viewer, the rows, the permissions.
pub struct View<'a> {
    pub p: &'a Policy<'a>,
    pub rows: &'a Rows,
    /// `@current_user`.
    pub viewer: Option<i64>,
    /// `@domain_root_account`.
    pub domain_root: i64,
    /// `request.base_url`, for absolute URLs.
    pub origin: &'a str,
}

impl View<'_> {
    fn me(&self) -> Option<UserId> {
        self.viewer.map(UserId)
    }

    pub fn course_can(&self, course: i64, right: &str) -> bool {
        self.p.grants(&self.p.facts.courses[&CourseId(course)], self.me(), right)
    }

    pub fn account_can(&self, account: i64, right: &str) -> bool {
        self.p.grants(self.p.account(AccountId(account)), self.me(), right)
    }

    fn account(&self, id: i64) -> &Account {
        self.rows.accounts.get(&id).unwrap_or_else(|| panic!("account {id} not loaded"))
    }

    fn course(&self, id: i64) -> &Course {
        self.rows.courses.get(&id).unwrap_or_else(|| panic!("course {id} not loaded"))
    }

    /// `account_chain.map(&:id)`.
    fn chain(&self, id: i64) -> Vec<i64> {
        let mut chain = vec![id];
        while let Some(parent) = self.account(*chain.last().unwrap()).row.parent_account_id {
            chain.push(parent);
        }
        chain
    }

    fn url(&self, path: &str) -> Value {
        Value::String(format!("{}{path}", self.origin))
    }

    /// `Course#concluded?` via policy facts (works without `Need::course_json`).
    pub(crate) fn course_is_concluded(&self, id: i64) -> bool {
        let c = &self.p.facts.courses[&CourseId(id)];
        if c.state == canvas_policy::facts::CourseState::Completed {
            return true;
        }
        let end = match c.conclude_at {
            Some(at) if c.restrict_to_dates => Some(at),
            _ => c
                .term
                .and_then(|t| self.p.facts.terms.get(&t).and_then(|term| term.end_at)),
        };
        end.is_some_and(|end| end < self.p.now())
    }

    /// `Account#default_grading_standard`: first account in chain with a
    /// `grading_standard_id`, resolved to its `Standard` row if present.
    fn account_default_grading_standard(
        &self,
        account_id: i64,
    ) -> Option<&canvas_db::grading_config_rows::Standard> {
        let gid = self
            .chain(account_id)
            .into_iter()
            .find_map(|a| self.account(a).row.grading_standard_id)?;
        if gid <= 0 {
            return None;
        }
        self.rows.grading_standards.get(&gid)
    }

    /// `Course#default_grading_standard`.
    pub(crate) fn course_default_grading_standard(
        &self,
        course_id: i64,
    ) -> Option<&canvas_db::grading_config_rows::Standard> {
        let course = self.course(course_id);
        match course.row.grading_standard_id {
            Some(gid) if gid > 0 => self.rows.grading_standards.get(&gid),
            Some(_) => None,
            None => {
                if self.course_is_concluded(course_id) {
                    None
                } else {
                    self.account_default_grading_standard(course.row.account_id)
                }
            }
        }
    }

    /// `Course#grading_standard_enabled?`.
    pub(crate) fn course_grading_standard_enabled(&self, course_id: i64) -> bool {
        let course = self.course(course_id);
        course.row.grading_standard_id.is_some()
            || self.account_default_grading_standard(course.row.account_id).is_some()
    }

    /// `Course#score_to_grade(score)` (assuming `restrict_quantitative_data?` is false).
    pub(crate) fn course_score_to_grade(
        &self,
        course_id: i64,
        score: Option<f64>,
    ) -> Result<Value, ProjectionError> {
        if !self.course_grading_standard_enabled(course_id) {
            return Ok(Value::Null);
        }
        self.course_standard_score_to_grade(course_id, score)
    }

    /// `grading_standard_or_default.score_to_grade(score)`, whether or not
    /// the course enables its grading standard.
    pub(crate) fn course_standard_score_to_grade(&self, course_id: i64, score: Option<f64>) -> Result<Value, ProjectionError> {
        let Some(score) = score else {
            return Ok(Value::Null);
        };
        Ok(Value::String(Self::grade_on_standard(self.course_default_grading_standard(course_id), score)?))
    }

    pub(crate) fn grade_on_standard(
        standard: Option<&canvas_db::grading_config_rows::Standard>,
        score: f64,
    ) -> Result<String, ProjectionError> {
        let grade = match standard {
            Some(std) => {
                let data = canvas_db::grading_config_rows::parse_standard_data(
                    std.data.as_deref(),
                    std.version,
                )
                .ok_or(ProjectionError::Missing("score_to_grade with unparseable grading standard"))?;
                canvas_db::grading_config_rows::score_to_grade(
                    &data,
                    std.points_based,
                    std.scaling_factor,
                    score,
                )
            }
            None => {
                let def: Vec<(String, f64)> = canvas_db::grading_config_rows::DEFAULT_GRADING_SCHEME
                    .iter()
                    .map(|(n, v)| ((*n).to_string(), *v))
                    .collect();
                canvas_db::grading_config_rows::score_to_grade(&def, false, 1.0, score)
            }
        };
        match grade {
            Some(g) => Ok(g),
            None => Err(ProjectionError::Missing("score_to_grade empty grading standard")),
        }
    }
}

/// A time as API JSON writes it: UTC, whole seconds.
pub fn time(t: Option<NaiveDateTime>) -> Value {
    t.map_or(Value::Null, |t| Value::String(t.format("%Y-%m-%dT%H:%M:%SZ").to_string()))
}

fn opt<T: Into<Value>>(v: Option<T>) -> Value {
    v.map_or(Value::Null, Into::into)
}

/// `Account#service_enabled?` for a service that is off by default
/// (`AccountServices.default_allowable_services` drops it).
fn service_enabled(allowed_services: Option<&str>, service: &str) -> bool {
    let mut on = false;
    for (i, switch) in allowed_services.unwrap_or("").split(',').filter(|s| !s.is_empty()).enumerate() {
        let (flag, name) = match switch.as_bytes()[0] {
            b'+' | b'-' => (&switch[..1], &switch[1..]),
            _ => ("", switch),
        };
        if i == 0 && flag.is_empty() {
            on = false;
        }
        if name == service {
            on = flag != "-";
        }
    }
    on
}

#[cfg(test)]
mod tests {
    #[test]
    fn reads_allowed_services() {
        use super::service_enabled as on;
        assert!(on(Some("+avatars"), "avatars"));
        assert!(on(Some("avatars,foo"), "avatars"));
        assert!(!on(Some("avatars,-avatars"), "avatars"));
        assert!(!on(None, "avatars"));
        assert!(!on(Some("-avatars"), "avatars"));
    }
}
