//! `Api::V1::Course#course_json` with `Api::V1::CourseJson#to_hash`.

use canvas_db::serializer_course_rows as cdb;
use canvas_db::serializer_rows::Enrollment;
use canvas_policy::ids::AccountId;
use serde_json::{Map, Value, json};

use crate::enrollment::is_student;
use crate::{Json, Unported, View, opt, time};

/// The includes `course_json` reads that the port doesn't build.
const UNPORTED_INCLUDES: &[(&str, &str)] = &[
    ("access_restricted_by_date", "course_json access_restricted_by_date"),
    ("course_progress", "course_json course_progress"),
    ("passback_status", "course_json passback_status"),
    ("favorites", "course_json favorites"),
    ("post_manually", "course_json post_manually"),
];

/// `BASE_ATTRIBUTES`, the `only:` list before the includes.
const BASE_ATTRIBUTES: &[&str] = &[
    "id",
    "name",
    "course_code",
    "account_id",
    "created_at",
    "start_at",
    "default_view",
    "enrollment_term_id",
    "is_public",
    "grading_standard_id",
    "root_account_id",
    "uuid",
    "license",
    "grade_passback_setting",
];

/// Course columns. An include naming one adds that column to `only:`.
const COLUMNS: &[&str] = &[
    "id",
    "name",
    "account_id",
    "group_weighting_scheme",
    "workflow_state",
    "uuid",
    "start_at",
    "conclude_at",
    "grading_standard_id",
    "is_public",
    "allow_student_wiki_edits",
    "created_at",
    "updated_at",
    "show_public_context_messages",
    "syllabus_body",
    "allow_student_forum_attachments",
    "default_wiki_editing_roles",
    "wiki_id",
    "allow_student_organized_groups",
    "course_code",
    "default_view",
    "abstract_course_id",
    "root_account_id",
    "enrollment_term_id",
    "sis_source_id",
    "sis_batch_id",
    "open_enrollment",
    "storage_quota",
    "tab_configuration",
    "allow_wiki_comments",
    "turnitin_comments",
    "self_enrollment",
    "license",
    "indexed",
    "restrict_enrollments_to_course_dates",
    "template_course_id",
    "locale",
    "settings",
    "replacement_course_id",
    "stuck_sis_fields",
    "public_description",
    "self_enrollment_code",
    "self_enrollment_limit",
    "integration_id",
    "time_zone",
    "lti_context_id",
    "turnitin_id",
    "show_announcements_on_home_page",
    "home_page_announcement_limit",
    "latest_outcome_import_id",
    "grade_passback_setting",
    "template",
    "homeroom_course",
    "sync_enrollments_from_homeroom",
    "homeroom_course_id",
    "deleted_at",
    "archived_at",
    "horizon_course",
    "content_library",
    "career_learning_library_only",
];

/// `GradingStandard.default_grading_scheme`.
const DEFAULT_GRADING_SCHEME: &[(&str, f64)] = &[
    ("A", 0.94),
    ("A-", 0.9),
    ("B+", 0.87),
    ("B", 0.84),
    ("B-", 0.8),
    ("C+", 0.77),
    ("C", 0.74),
    ("C-", 0.7),
    ("D+", 0.67),
    ("D", 0.64),
    ("D-", 0.61),
    ("F", 0.0),
];

/// One `course_json` call.
pub struct CourseArgs<'a> {
    pub course: i64,
    pub includes: &'a [String],
    /// The enrollments passed in, in order; `None` when the call passes nil.
    pub enrollments: Option<&'a [i64]>,
    pub prefer_friendly_name: bool,
}

/// `include_total_scores?`, `include_grading_period_info?` and
/// `include_current_grading_period_scores?`.
struct ScoreFlags {
    total_scores: bool,
    period_info: bool,
    period_scores: bool,
}

struct CoursePeriods<'a> {
    has: bool,
    weighted: bool,
    display_totals: bool,
    current: Option<&'a cdb::GradingPeriod>,
}

fn has(list: &[String], name: &str) -> bool {
    list.iter().any(|s| s == name)
}

/// A boolean `add_setting`: the stored value, else `default`.
fn bool_setting(s: &canvas_policy::facts::Settings, key: &str, default: bool) -> Result<bool, Unported> {
    match s.get(key) {
        None => Ok(default),
        Some(v) => v.as_bool().ok_or(Unported("a non-boolean course setting")),
    }
}

/// A string `add_setting` (`val.to_s.presence`).
fn str_setting<'s>(s: &'s canvas_policy::facts::Settings, key: &str) -> Result<Option<&'s str>, Unported> {
    match s.get(key) {
        None => Ok(None),
        Some(v) => Ok(Some(v.as_str().ok_or(Unported("a non-string course setting"))?).filter(|v| !v.is_empty())),
    }
}

/// `ActiveSupport::TimeZone[name].tzinfo.name` for the names the port knows.
pub(crate) fn tz_name(name: &str) -> Result<&str, Unported> {
    match name {
        "UTC" => Ok("Etc/UTC"),
        n if n.contains('/') => Ok(n),
        n => rails_zone_iana(n).ok_or(Unported("a Rails time zone name")),
    }
}

/// `ActiveSupport::TimeZone::MAPPING` (Rails name to IANA name), dumped from Rails.
pub fn rails_zone_iana(name: &str) -> Option<&'static str> {
    static MAP: std::sync::OnceLock<std::collections::HashMap<String, String>> = std::sync::OnceLock::new();
    MAP.get_or_init(|| serde_json::from_str(include_str!("rails_time_zones.json")).expect("rails_time_zones.json"))
        .get(name)
        .map(String::as_str)
}

impl View<'_> {
    fn course_row(&self, id: i64) -> &cdb::Course {
        self.rows
            .course_details
            .get(&id)
            .unwrap_or_else(|| panic!("Need::course_json lacks {id}"))
    }

    /// `course_json(course, @current_user, session, includes, enrollments, prefer_friendly_name:)`.
    pub fn course_json(&self, a: &CourseArgs) -> Json {
        if let Some((_, why)) = UNPORTED_INCLUDES.iter().find(|(i, _)| has(a.includes, i)) {
            return Err(Unported(why));
        }
        let column_includes: Vec<&str> = {
            let mut seen = vec![];
            for i in a.includes.iter().map(String::as_str) {
                if COLUMNS.contains(&i) && !BASE_ATTRIBUTES.contains(&i) && !seen.contains(&i) {
                    seen.push(i);
                }
            }
            seen
        };
        if column_includes.iter().any(|i| {
            !matches!(
                *i,
                "syllabus_body"
                    | "public_description"
                    | "conclude_at"
                    | "allow_wiki_comments"
                    | "allow_student_forum_attachments"
                    | "open_enrollment"
                    | "self_enrollment"
                    | "restrict_enrollments_to_course_dates"
            )
        }) {
            return Err(Unported("course_json include naming a column"));
        }
        let id = a.course;
        let c = self.course_row(id);
        let course = self.course(id);
        let s = &course.settings;
        let account = course.row.account_id;
        let term = &self.rows.terms[&c.enrollment_term_id];
        let has_i = |name: &str| has(a.includes, name);

        let mut json = Map::new();
        json.insert("id".into(), id.into());
        json.insert("name".into(), opt(c.name.clone()));
        json.insert("course_code".into(), opt(c.course_code.clone()));
        json.insert("account_id".into(), account.into());
        json.insert("created_at".into(), time(Some(c.created_at)));
        json.insert("start_at".into(), time(c.start_at));
        json.insert("default_view".into(), opt(c.default_view.clone()));
        json.insert("enrollment_term_id".into(), c.enrollment_term_id.into());
        json.insert("is_public".into(), opt(c.is_public));
        json.insert("grading_standard_id".into(), opt(course.row.grading_standard_id));
        json.insert("root_account_id".into(), course.row.root_account_id.into());
        json.insert("uuid".into(), opt(c.uuid.clone()));
        json.insert("license".into(), opt(c.license.clone()));
        json.insert("grade_passback_setting".into(), opt(c.grade_passback_setting.clone()));
        for col in &column_includes {
            match *col {
                "syllabus_body" => json.insert("syllabus_body".into(), opt(c.syllabus_body.clone())),
                "conclude_at" => json.insert("conclude_at".into(), time(c.conclude_at)),
                "allow_wiki_comments" => {
                    json.insert("allow_wiki_comments".into(), opt(c.allow_wiki_comments))
                }
                "allow_student_forum_attachments" => json.insert(
                    "allow_student_forum_attachments".into(),
                    bool_setting(s, "allow_student_forum_attachments", true)?.into(),
                ),
                "open_enrollment" => json.insert("open_enrollment".into(), opt(c.open_enrollment)),
                "self_enrollment" => json.insert("self_enrollment".into(), opt(c.self_enrollment)),
                "restrict_enrollments_to_course_dates" => json.insert(
                    "restrict_enrollments_to_course_dates".into(),
                    opt(c.restrict_enrollments_to_course_dates),
                ),
                _ => json.insert("public_description".into(), opt(c.public_description.clone())),
            };
        }

        // methods
        let is_public_to_auth = bool_setting(s, "is_public_to_auth_users", false)?;
        json.insert("end_at".into(), time(c.conclude_at));
        json.insert(
            "public_syllabus".into(),
            bool_setting(s, "public_syllabus", c.is_public.unwrap_or(false))?.into(),
        );
        json.insert(
            "public_syllabus_to_auth".into(),
            bool_setting(s, "public_syllabus_to_auth", is_public_to_auth)?.into(),
        );
        json.insert(
            "storage_quota_mb".into(),
            (c.storage_quota.unwrap_or_else(|| self.storage_quota(account)) / 1_000_000).into(),
        );
        json.insert("is_public_to_auth_users".into(), is_public_to_auth.into());
        json.insert("homeroom_course".into(), c.homeroom_course.into());
        json.insert("course_color".into(), opt(str_setting(s, "course_color")?));
        let elementary = self
            .p
            .inherited_setting(AccountId(account), "enable_as_k5_account", false)
            .0;
        let friendly_name = if elementary { str_setting(s, "alt_name")? } else { None };
        json.insert("friendly_name".into(), opt(friendly_name));
        let hide_final_grades = bool_setting(s, "hide_final_grade", false)?;
        if has_i("hide_final_grades") && self.course_can(id, "update") {
            json.insert("hide_final_grades".into(), hide_final_grades.into());
        }
        if has_i("storage_quota_used_mb") {
            let bytes = self.rows.storage_quota_used_bytes.get(&id).copied().unwrap_or(0);
            json.insert("storage_quota_used_mb".into(), ((bytes as f64) / 1_000_000.0).into());
        }
        if has_i("account_name") {
            json.insert("account_name".into(), opt(self.account_row(account).name.clone()));
        }
        if has_i("global_id") {
            let gid = self.rows.default_shard_id * 10_000_000_000_000 + id;
            json.insert("global_id".into(), gid.into());
        }
        if has_i("permissions") {
            let create_discussion_topic = (self.course_can(id, "create_forum")
                || self.course_can(id, "moderate_forum"))
                && (self.course_can(id, "read_as_admin")
                    || bool_setting(s, "allow_student_discussion_topics", true)?);
            // DiscussionTopic's `read_forum && moderate_forum && available_for?` grant
            if !create_discussion_topic
                && self.course_can(id, "read_forum")
                && self.course_can(id, "moderate_forum")
            {
                return Err(Unported("course_json permissions moderator create"));
            }
            let create_announcement =
                self.course_can(id, "read_announcements") && self.course_can(id, "moderate_forum");
            json.insert(
                "permissions".into(),
                json!({
                    "create_discussion_topic": create_discussion_topic,
                    "create_announcement": create_announcement,
                }),
            );
        }

        if has_i("term") {
            json.insert(
                "term".into(),
                Value::Object(self.enrollment_term_json(term, a.enrollments)?),
            );
        }
        if has_i("grading_periods") {
            let val = match term.grading_period_group_id {
                None => Value::Null,
                Some(gid) => {
                    let list = self
                        .rows
                        .term_grading_periods
                        .get(&gid)
                        .map(Vec::as_slice)
                        .unwrap_or(&[]);
                    Value::Array(
                        list.iter()
                            .map(|gp| {
                                let mut m = Map::new();
                                m.insert("id".into(), gp.id.into());
                                m.insert("title".into(), opt(gp.title.clone()));
                                m.insert("start_date".into(), time(Some(gp.start_date)));
                                m.insert("end_date".into(), time(Some(gp.end_date)));
                                m.insert("workflow_state".into(), gp.workflow_state.clone().into());
                                Value::Object(m)
                            })
                            .collect(),
                    )
                }
            };
            json.insert("grading_periods".into(), val);
        }
        json.insert(
            "apply_assignment_group_weights".into(),
            (c.group_weighting_scheme.as_deref() == Some("percent")).into(),
        );
        if has_i("sections") {
            let enrollments = a
                .enrollments
                .ok_or(Unported("course_json sections without enrollments"))?;
            json.insert("sections".into(), self.course_sections_json(id, enrollments).into());
        }
        if has_i("total_students") {
            json.insert(
                "total_students".into(),
                self.rows.student_counts.get(&id).copied().unwrap_or(0).into(),
            );
        }
        let teachers = |active_only: bool| -> Result<Value, Unported> {
            let mut seen = vec![];
            for (user, active) in self.rows.teachers.get(&id).into_iter().flatten() {
                if (*active || !active_only) && !seen.contains(user) {
                    seen.push(*user);
                }
            }
            let list = seen
                .iter()
                .map(|u| self.user_display_json(*u, None, &[]).map(Value::Object));
            Ok(Value::Array(list.collect::<Result<_, _>>()?))
        };
        if has_i("teachers") {
            json.insert("teachers".into(), teachers(false)?);
        }
        if has_i("active_teachers") {
            json.insert("teachers".into(), teachers(true)?);
        }
        // `tabs_available_json`, computed by the caller
        if has_i("tabs") {
            let tabs = self.rows.course_tabs.get(&a.course).ok_or(Unported("course_json tabs"))?;
            json.insert("tabs".into(), tabs.clone());
        }
        if let Some(locale) = &c.locale {
            json.insert("locale".into(), locale.clone().into());
        }
        if has_i("account") {
            json.insert("account".into(), Value::Object(self.account_json(account, &[], false)?));
        }
        if has_i("subaccount") {
            json.insert("subaccount_id".into(), account.into());
            json.insert("subaccount_name".into(), opt(self.account_row(account).name.clone()));
        }
        let uuid = c.uuid.as_deref().unwrap_or_default();
        json.insert(
            "calendar".into(),
            json!({"ics": format!("{}/feeds/calendars/course_{uuid}.ics", self.origin)}),
        );
        if has_i("syllabus_body") {
            let body = match crate::pre_rendered(
                &self.rows.user_content,
                &format!("course_syllabus_{}", c.id),
                c.syllabus_body.as_deref(),
            ) {
                Some(r) => r?,
                None => crate::assignment::api_user_content(
                    c.syllabus_body.as_deref(),
                    self.rows.has_brand_overrides,
                )?,
            };
            json.insert("syllabus_body".into(), opt(body));
        }
        // `course_url(course, host: HostUrl.context_host(course, request.host_with_port))`
        if has_i("html_url") {
            let origin = self.rows.context_origin.as_deref().ok_or(Unported("course_json html_url"))?;
            json.insert("html_url".into(), format!("{origin}/courses/{}", c.id).into());
        }
        let zone = match &c.time_zone {
            Some(z) => z.clone(),
            None => self.default_time_zone(course.row.root_account_id)?,
        };
        json.insert("time_zone".into(), tz_name(&zone)?.into());

        let mut nickname = friendly_name.filter(|_| a.prefer_friendly_name).map(str::to_string);
        if nickname.is_none() && self.viewer.is_some() && self.rows.viewer_nicknames {
            let map = self.rows.viewer_course_nicknames.as_ref().ok_or(Unported("course nicknames"))?;
            nickname = map.get(&c.id).cloned();
        }
        if let Some(n) = nickname.take() {
            let name = json["name"].clone();
            json.insert("original_name".into(), name);
            json.insert("name".into(), n.into());
        }
        if has_i("course_image") {
            json.insert("image_download_url".into(), self.course_image(s, "image")?);
        }
        if has_i("banner_image") {
            json.insert(
                "banner_image_download_url".into(),
                self.course_image(s, "banner_image")?,
            );
        }
        if has_i("concluded") {
            json.insert("concluded".into(), self.course_concluded(id).into());
        }
        // `apply_master_course_settings`
        let is_mc = self.rows.blueprints.contains(&id);
        json.insert("blueprint".into(), is_mc.into());
        if is_mc {
            match self.rows.blueprint_templates.get(&id) {
                Some((true, _, by_type)) => {
                    json.insert(
                        "blueprint_restrictions_by_object_type".into(),
                        restrictions_by_type_for_api(by_type.as_deref())?,
                    );
                }
                Some((false, defaults, _)) => {
                    let v = crate::assignment::yaml_hash_to_json_value(defaults.as_deref())
                        .map_err(|_| Unported("blueprint default_restrictions"))?;
                    json.insert("blueprint_restrictions".into(), v);
                }
                None => {
                    json.insert("blueprint_restrictions".into(), Value::Null);
                }
            }
        }
        json.insert("template".into(), c.template.into());
        if c.template && has_i("templated_accounts") {
            let list = self.rows.templated_accounts.get(&id).into_iter().flatten();
            json.insert(
                "templated_accounts".into(),
                list.map(|(id, name)| json!({"id": id, "name": name})).collect(),
            );
        }
        if has_i("grading_scheme") {
            match self.course_default_grading_standard(id) {
                Some(std) => {
                    let parsed = canvas_db::grading_config_rows::parse_standard_data(
                        std.data.as_deref(),
                        std.version,
                    )
                    .ok_or(Unported("grading_scheme with a grading standard"))?;
                    let data: Vec<Value> = parsed.iter().map(|(n, v)| json!([n, v])).collect();
                    json.insert("grading_scheme".into(), data.into());
                    json.insert("points_based_grading_scheme".into(), std.points_based.into());
                    json.insert("scaling_factor".into(), std.scaling_factor.into());
                }
                None => {
                    let data: Vec<Value> = DEFAULT_GRADING_SCHEME.iter().map(|(n, v)| json!([n, v])).collect();
                    json.insert("grading_scheme".into(), data.into());
                    json.insert("points_based_grading_scheme".into(), false.into());
                    json.insert("scaling_factor".into(), 1.0.into());
                }
            }
        }
        if has_i("restrict_quantitative_data") {
            bool_setting(s, "restrict_quantitative_data", false)?;
            json.insert("restrict_quantitative_data".into(), self.course_rqd(id).into());
        }
        if has_i("syllabus_versions") {
            let flag_on = *self
                .rows
                .syllabus_versioning_enabled
                .get(&account)
                .ok_or(Unported("course_json syllabus_versioning flag"))?;
            if flag_on && self.course_can(id, "manage_course_content_edit") {
                let list = self
                    .rows
                    .syllabus_versions
                    .get(&id)
                    .map(Vec::as_slice)
                    .unwrap_or(&[]);
                let mut out = Vec::with_capacity(list.len());
                for v in list {
                    let body = crate::assignment::api_user_content(
                        v.syllabus_body.as_deref(),
                        self.rows.has_brand_overrides,
                    )?;
                    let updated_at = match (&v.updated_at, &v.updated_at_raw) {
                        (Some(dt), _) => time(Some(*dt)),
                        (None, Some(s)) => Value::String(s.clone()),
                        (None, None) => Value::Null,
                    };
                    let mut m = Map::new();
                    m.insert("version".into(), v.number.into());
                    m.insert("syllabus_body".into(), opt(body));
                    m.insert("created_at".into(), time(Some(v.created_at)));
                    m.insert("updated_at".into(), updated_at);
                    if let Some(uid) = v.user_id {
                        if let Some(uname) = self.rows.syllabus_version_users.get(&uid) {
                            let mut eb = Map::new();
                            eb.insert("id".into(), uid.into());
                            eb.insert("name".into(), opt(uname.clone()));
                            m.insert("edited_by".into(), Value::Object(eb));
                        }
                    }
                    out.push(Value::Object(m));
                }
                json.insert("syllabus_versions".into(), Value::Array(out));
            }
        }
        if has_i("accessibility_course_statistic")
            && self.viewer.is_some()
            && self.account_can(account, "read_course_list")
        {
            let flag_on = *self
                .rows
                .a11y_checker_stats_enabled
                .get(&account)
                .ok_or(Unported("course_json a11y_checker_account_statistics flag"))?;
            if flag_on {
                let val = match self.rows.accessibility_course_statistics.get(&id) {
                    None => Value::Null,
                    Some(st) => {
                        let mut m = Map::new();
                        m.insert("id".into(), st.id.into());
                        m.insert("course_id".into(), st.course_id.into());
                        m.insert("active_issue_count".into(), opt(st.active_issue_count));
                        m.insert("resolved_issue_count".into(), opt(st.resolved_issue_count));
                        m.insert("workflow_state".into(), st.workflow_state.clone().into());
                        m.insert("created_at".into(), time(Some(st.created_at)));
                        m.insert("updated_at".into(), time(Some(st.updated_at)));
                        Value::Object(m)
                    }
                };
                json.insert("accessibility_course_statistic".into(), val);
            }
        }

        // CourseJson#to_hash
        let sis = self.course_can(id, "read_sis") || self.course_can(id, "manage_sis");
        if sis {
            json.insert("sis_course_id".into(), opt(course.row.sis_source_id.clone()));
        }
        if self.course_can(id, "manage_sis") {
            json.insert("sis_import_id".into(), opt(c.sis_batch_id));
        }
        if sis {
            json.insert("integration_id".into(), opt(course.row.integration_id.clone()));
        }
        let total_scores = has_i("total_scores") && !hide_final_grades;
        let period_scores = has_i("current_grading_period_scores");
        let flags = ScoreFlags {
            total_scores,
            period_info: period_scores && has_i("total_scores"),
            period_scores: period_scores && total_scores,
        };
        if let Some(ids) = a.enrollments {
            let list = ids
                .iter()
                .map(|e| self.course_enrollment_hash(&self.rows.enrollments[e], &flags))
                .collect::<Result<Vec<_>, _>>()?;
            json.insert("enrollments".into(), list.into());
        }
        if has_i("needs_grading_count") {
            let counts = self.rows.course_needs_grading.as_ref().ok_or(Unported("course_json needs_grading_count"))?;
            if let Some(n) = counts.get(&a.course).copied().flatten() {
                json.insert("needs_grading_count".into(), n.into());
            }
        }
        if has_i("public_description") {
            match &c.public_description {
                Some(d) => json.insert("public_description".into(), d.clone().into()),
                None => json.shift_remove("public_description"),
            };
        }
        json.insert("hide_final_grades".into(), hide_final_grades.into());
        json.insert(
            "workflow_state".into(),
            match course.row.workflow_state.as_str() {
                "created" | "claimed" => "unpublished",
                w => w,
            }
            .into(),
        );
        if let Some(format) = str_setting(s, "course_format")? {
            json.insert("course_format".into(), format.into());
        }
        json.insert(
            "restrict_enrollments_to_course_dates".into(),
            c.restrict_enrollments_to_course_dates.unwrap_or(false).into(),
        );
        if let Some(v) = str_setting(s, "overridden_course_visibility")? {
            json.insert("overridden_course_visibility".into(), v.into());
        }
        if period_scores {
            let periods = self.course_periods(id)?;
            json.insert("has_grading_periods".into(), periods.has.into());
            json.insert("multiple_grading_periods_enabled".into(), periods.has.into());
            json.insert("has_weighted_grading_periods".into(), periods.weighted.into());
        }
        Ok(json)
    }

    /// `Course#concluded?`: completed, or past its end (the course's own
    /// when it restricts enrollments to its dates, else its term's).
    pub fn course_concluded(&self, id: i64) -> bool {
        let course = self.course(id);
        if course.row.workflow_state == "completed" {
            return true;
        }
        let c = self.course_row(id);
        let end = match c.conclude_at {
            Some(at) if c.restrict_enrollments_to_course_dates == Some(true) => Some(at),
            _ => self.rows.terms[&c.enrollment_term_id].end_at,
        };
        end.is_some_and(|end| end < self.p.now())
    }

    /// `Course#storage_quota`'s account fallback: `Account#default_storage_quota`.
    fn storage_quota(&self, account: i64) -> i64 {
        for id in self.chain(account) {
            let a = self.account_row(id);
            if let Some(q) = a.default_storage_quota {
                return q;
            }
            if a.root_account_id == 0 {
                return 500_000_000;
            }
        }
        500_000_000
    }

    /// `Course#image` / `#banner_image` from their settings.
    fn course_image(&self, s: &canvas_policy::facts::Settings, prefix: &str) -> Result<Value, Unported> {
        if str_setting(s, &format!("{prefix}_id"))?.is_some() {
            return Err(Unported("course image attachment"));
        }
        Ok(opt(str_setting(s, &format!("{prefix}_url"))?))
    }

    /// `section_enrollments_json(enrollments)`, or the course's sections
    /// when there are none.
    fn course_sections_json(&self, course: i64, enrollments: &[i64]) -> Vec<Value> {
        let section = |id: i64| {
            let s = &self.rows.sections[&id];
            let mut m = Map::new();
            m.insert("id".into(), s.id.into());
            m.insert("name".into(), s.name.clone().into());
            m.insert("start_at".into(), time(s.start_at));
            m.insert("end_at".into(), time(s.end_at));
            m
        };
        if enrollments.is_empty() {
            let ids = self.rows.course_sections.get(&course).into_iter().flatten();
            return ids.map(|id| Value::Object(section(*id))).collect();
        }
        enrollments
            .iter()
            .map(|e| {
                let e = &self.rows.enrollments[e];
                let mut m = section(e.course_section_id);
                m.insert("enrollment_role".into(), e.kind.clone().into());
                Value::Object(m)
            })
            .collect()
    }

    /// `CourseJson#enrollment_hash`.
    fn course_enrollment_hash(&self, e: &Enrollment, f: &ScoreFlags) -> Json {
        let mut m = Map::new();
        let sis_type = match e.kind.as_str() {
            "TeacherEnrollment" => "teacher",
            "TaEnrollment" => "ta",
            "DesignerEnrollment" => "designer",
            "ObserverEnrollment" => "observer",
            _ => "student",
        };
        m.insert("type".into(), sis_type.into());
        m.insert("role".into(), self.rows.roles[&e.role_id].clone().into());
        m.insert("role_id".into(), e.role_id.into());
        m.insert("user_id".into(), e.user_id.into());
        m.insert("enrollment_state".into(), e.workflow_state.clone().into());
        m.insert(
            "limit_privileges_to_course_section".into(),
            e.limit_privileges_to_course_section.into(),
        );
        if e.kind == "ObserverEnrollment" {
            if let Some(u) = e.associated_user_id {
                m.insert("associated_user_id".into(), u.into());
            }
        }
        let student = is_student(&e.kind);
        if f.period_info && student {
            let periods = self.course_periods(e.course_id)?;
            m.insert("current_grading_period_id".into(), opt(periods.current.map(|p| p.id)));
            m.insert("current_grading_period_title".into(), opt(periods.current.and_then(|p| p.title.clone())));
            m.insert("has_grading_periods".into(), periods.has.into());
            m.insert("multiple_grading_periods_enabled".into(), periods.has.into());
        }
        if f.total_scores && student {
            self.total_scores(e, f.period_scores, &mut m)?;
        }
        Ok(m)
    }

    /// `Course#restrict_quantitative_data?(@current_user)` (no extra permission check).
    fn course_rqd(&self, id: i64) -> bool {
        if self.viewer.is_none() {
            return false;
        }
        let row = &self.course(id).row;
        self.p.feature_enabled(AccountId(row.root_account_id), "restrict_quantitative_data")
            && self.course(id).settings.truthy("restrict_quantitative_data")
            && !self.account_can(row.account_id, "manage")
    }

    /// `GradingPeriod.current_period_for(course)`'s id.
    pub(crate) fn current_grading_period_id(&self, course: i64) -> Result<Option<i64>, Unported> {
        Ok(self.course_periods(course)?.current.map(|p| p.id))
    }

    /// `Course#grading_periods?`, `#weighted_grading_periods?`,
    /// `#display_totals_for_all_grading_periods?` and
    /// `CourseJson#current_grading_period`.
    fn course_periods(&self, id: i64) -> Result<CoursePeriods<'_>, Unported> {
        use chrono::Timelike;
        let groups = self.rows.period_groups.get(&id).map(Vec::as_slice).unwrap_or(&[]);
        let course_groups = groups.iter().filter(|g| g.course_group).count();
        if course_groups > 1 {
            // `grading_period_groups.detect` has no ORDER BY
            return Err(Unported("several active course grading period groups"));
        }
        let Some(group) = groups.first() else {
            return Ok(CoursePeriods { has: false, weighted: false, display_totals: false, current: None });
        };
        // `GradingPeriod#date_for_comparison`: compared to the minute
        let minute = |t: chrono::NaiveDateTime| t.with_second(0).and_then(|t| t.with_nanosecond(0)).unwrap_or(t);
        let now = minute(self.p.now());
        let mut current = self
            .rows
            .grading_periods
            .get(&group.id)
            .into_iter()
            .flatten()
            .filter(|p| minute(p.start_date) < now && now <= minute(p.end_date));
        let first = current.next();
        if current.next().is_some() {
            return Err(Unported("overlapping current grading periods"));
        }
        Ok(CoursePeriods {
            has: true,
            weighted: course_groups == 0 && group.weighted,
            display_totals: group.display_totals_for_all_grading_periods,
            current: first,
        })
    }

    /// `CourseJson#total_scores`.
    fn total_scores(&self, e: &Enrollment, period_scores: bool, m: &mut Map<String, Value>) -> Result<(), Unported> {
        let course = self.course(e.course_id);
        // `course.allow_final_grade_override?`
        let allow_override = if course
            .settings
            .get("allow_final_grade_override")
            .and_then(|v| v.as_str())
            == Some("true")
        {
            *self
                .rows
                .final_grades_override
                .get(&e.course_id)
                .ok_or(Unported("final grade override"))?
        } else {
            false
        };
        bool_setting(&course.settings, "restrict_quantitative_data", false)?;
        let rqd = self.course_rqd(e.course_id);
        let score = self.rows.scores.get(&e.id);
        let grade = |s: Option<f64>| self.course_score_to_grade(e.course_id, s);
        let field = |f: fn(&canvas_db::serializer_rows::Score) -> Option<f64>| score.and_then(f);
        let (cur, fin) = (field(|s| s.current_score), field(|s| s.final_score));
        let ov = if allow_override { field(|s| s.override_score) } else { None };
        let admin = self.course_can(e.course_id, "manage_grades") || self.course_can(e.course_id, "view_all_grades");
        if admin {
            let (ucur, ufin) = (field(|s| s.unposted_current_score), field(|s| s.unposted_final_score));
            m.insert("computed_current_grade".into(), grade(cur)?);
            m.insert("computed_current_score".into(), opt(cur));
            m.insert("computed_final_grade".into(), grade(fin)?);
            m.insert("computed_final_score".into(), opt(fin));
            m.insert("unposted_current_grade".into(), grade(ucur)?);
            m.insert("unposted_current_score".into(), opt(ucur));
            m.insert("unposted_final_grade".into(), grade(ufin)?);
            m.insert("unposted_final_score".into(), opt(ufin));
            if let Some(os) = ov {
                if let Value::String(g) = grade(Some(os))? {
                    if !g.is_empty() {
                        m.insert("override_grade".into(), g.into());
                    }
                }
                m.insert("override_score".into(), os.into());
            }
        } else {
            // `effective_*`: the override replaces both computed scores
            let (cur, fin) = (ov.or(cur), ov.or(fin));
            m.insert("computed_current_grade".into(), grade(cur)?);
            m.insert("computed_current_score".into(), opt(cur));
            // `@course.score_to_grade(score, user:)`
            let letter = if rqd { self.course_standard_score_to_grade(e.course_id, cur)? } else { grade(cur)? };
            m.insert("computed_current_letter_grade".into(), letter);
            m.insert("computed_final_grade".into(), grade(fin)?);
            m.insert("computed_final_score".into(), opt(fin));
        }
        if period_scores {
            let periods = self.course_periods(e.course_id)?;
            m.insert("totals_for_all_grading_periods_option".into(), periods.display_totals.into());
            let ps = periods.current.and_then(|p| self.rows.period_scores.get(&(e.id, p.id)));
            let pfield = |f: fn(&canvas_db::serializer_rows::Score) -> Option<f64>| ps.and_then(f);
            let pov = if allow_override { pfield(|s| s.override_score) } else { None };
            // `computed_*` for graders, else `effective_*` (the override wins)
            let (cur, fin) = (pfield(|s| s.current_score), pfield(|s| s.final_score));
            let (cur, fin) = if admin { (cur, fin) } else { (pov.or(cur), pov.or(fin)) };
            m.insert("current_period_computed_current_score".into(), opt(cur));
            m.insert("current_period_computed_final_score".into(), opt(fin));
            m.insert("current_period_computed_current_grade".into(), grade(cur)?);
            m.insert("current_period_computed_final_grade".into(), grade(fin)?);
            if admin {
                let (ucur, ufin) = (pfield(|s| s.unposted_current_score), pfield(|s| s.unposted_final_score));
                m.insert("current_period_unposted_current_score".into(), opt(ucur));
                m.insert("current_period_unposted_final_score".into(), opt(ufin));
                m.insert("current_period_unposted_current_grade".into(), grade(ucur)?);
                m.insert("current_period_unposted_final_grade".into(), grade(ufin)?);
                if let Some(os) = pov {
                    if let Value::String(g) = grade(Some(os))? {
                        if !g.is_empty() {
                            m.insert("current_period_override_grade".into(), g.into());
                        }
                    }
                    m.insert("current_period_override_score".into(), os.into());
                }
            }
        }
        Ok(())
    }

    /// `enrollment_term_json(term, user, session, enrollments, [])`.
    fn enrollment_term_json(&self, t: &cdb::Term, enrollments: Option<&[i64]>) -> Json {
        let mut m = Map::new();
        m.insert("id".into(), t.id.into());
        m.insert("name".into(), opt(t.name.clone()));
        m.insert("start_at".into(), time(t.start_at));
        m.insert("end_at".into(), time(t.end_at));
        m.insert("workflow_state".into(), t.workflow_state.clone().into());
        m.insert("grading_period_group_id".into(), opt(t.grading_period_group_id));
        m.insert("created_at".into(), time(Some(t.created_at)));
        let root = t.root_account_id;
        if self.account_can(root, "read_sis") || self.account_can(root, "manage_sis") {
            m.insert("sis_term_id".into(), opt(t.sis_source_id.clone()));
        }
        if self.account_can(root, "manage_sis") {
            m.insert("sis_import_id".into(), opt(t.sis_batch_id));
        }
        if let Some(ids) = enrollments.filter(|e| !e.is_empty()) {
            // `overridden_term_dates`: `enrollment_dates_for` each enrollment
            // type (an override's dates, else the term's, with no start for
            // admins); a nil start or end wins, else the min start / max end
            let none = Vec::new();
            let overrides = if t.has_overrides { self.rows.term_overrides.get(&t.id).unwrap_or(&none) } else { &none };
            let mut types: Vec<&str> = Vec::new();
            for e in ids {
                let kind = self.rows.enrollments[e].kind.as_str();
                if !types.contains(&kind) {
                    types.push(kind);
                }
            }
            let dates: Vec<_> = types
                .iter()
                .map(|kind| {
                    let ov = overrides.iter().find(|(k, _, _)| k == kind);
                    let admin = matches!(*kind, "TeacherEnrollment" | "TaEnrollment" | "DesignerEnrollment");
                    let start = ov.and_then(|o| o.1).or(if admin { None } else { t.start_at });
                    let end = ov.and_then(|o| o.2).or(t.end_at);
                    (start, end)
                })
                .collect();
            let start = if dates.iter().any(|d| d.0.is_none()) { None } else { dates.iter().filter_map(|d| d.0).min() };
            let end = if dates.iter().any(|d| d.1.is_none()) { None } else { dates.iter().filter_map(|d| d.1).max() };
            m.insert("start_at".into(), time(start));
            m.insert("end_at".into(), time(end));
        }
        Ok(m)
    }
}

/// `MasterTemplate#default_restrictions_by_type_for_api`: class name keys
/// become `table_name.singularize`.
fn restrictions_by_type_for_api(raw: Option<&str>) -> Result<Value, Unported> {
    let Value::Object(m) = crate::assignment::yaml_hash_to_json_value(raw)
        .map_err(|_| Unported("blueprint default_restrictions_by_type"))?
    else {
        return Err(Unported("blueprint default_restrictions_by_type"));
    };
    let mut out = serde_json::Map::new();
    for (class, v) in m {
        let key = match class.as_str() {
            "Assignment" => "assignment",
            "Attachment" => "attachment",
            "DiscussionTopic" => "discussion_topic",
            "Quizzes::Quiz" => "quiz",
            "WikiPage" => "wiki_page",
            "CoursePace" => "course_pace",
            _ => return Err(Unported("blueprint restriction type")),
        };
        out.insert(key.into(), v);
    }
    Ok(Value::Object(out))
}
