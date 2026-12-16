//! `Api::V1::User#enrollment_json` and its `grades_hash`.

use canvas_db::serializer_rows::{Enrollment, Pseudonym};
use canvas_policy::ids::{AccountId, UserId};
use serde_json::{Map, Value};

use crate::user::UserArgs;
use crate::{Json, ProjectionError, View, opt, time};

/// `enrollment_json_opts` from `user_json`.
pub struct Opts<'a> {
    /// `preloaded_user`
    pub user: i64,
    /// `sis_pseudonym`, set only when it has a SIS id.
    pub sis_pseudonym: Option<&'a Pseudonym>,
    /// `opts[:current_grading_period_scores]`; needs `Need::current_period_scores`.
    pub current_period_scores: bool,
}

/// `Enrollment#student?`: StudentEnrollment and its StudentViewEnrollment subclass.
pub fn is_student(kind: &str) -> bool {
    matches!(kind, "StudentEnrollment" | "StudentViewEnrollment")
}

fn has(list: &[String], name: &str) -> bool {
    list.iter().any(|s| s == name)
}

impl View<'_> {
    /// `enrollment_json(enrollment, @current_user, session, includes:, excludes:, opts:)`,
    /// with `@context` the course `context`.
    pub fn enrollment_json(
        &self,
        id: i64,
        includes: &[String],
        excludes: &[String],
        opts: &Opts,
        context: Option<i64>,
    ) -> Json {
        self.enrollment_json_ext(id, includes, excludes, opts, context, None, None)
    }

    /// Extended `enrollment_json` that also accepts a precomputed
    /// `temporary_enrollment_display_state` and course-level `final_grades_override` flag state.
    #[allow(clippy::too_many_arguments)]
    pub fn enrollment_json_ext(
        &self,
        id: i64,
        includes: &[String],
        excludes: &[String],
        opts: &Opts,
        context: Option<i64>,
        temp_display_state: Option<&str>,
        final_grade_override_enabled: Option<bool>,
    ) -> Json {
        let e = &self.rows.enrollments[&id];
        let me = self.viewer.ok_or(ProjectionError::Missing("enrollment_json without a viewer"))?;
        let course = self.course(e.course_id);
        let section = &self.rows.sections[&e.course_section_id];
        let temp = self.p.feature_enabled(AccountId(course.row.root_account_id), "temporary_enrollments");
        let mut json = Map::new();
        json.insert("id".into(), e.id.into());
        json.insert("root_account_id".into(), e.root_account_id.into());
        json.insert("user_id".into(), e.user_id.into());
        json.insert("course_id".into(), e.course_id.into());
        if !has(excludes, "course_section_id") {
            json.insert("course_section_id".into(), e.course_section_id.into());
        }
        json.insert("associated_user_id".into(), opt(e.associated_user_id));
        if temp {
            json.insert("temporary_enrollment_source_user_id".into(), opt(e.temporary_enrollment_source_user_id));
            json.insert("temporary_enrollment_pairing_id".into(), opt(e.temporary_enrollment_pairing_id));
        }
        json.insert("limit_privileges_to_course_section".into(), e.limit_privileges_to_course_section.into());
        json.insert("updated_at".into(), time(Some(e.updated_at)));
        json.insert("created_at".into(), time(Some(e.created_at)));
        json.insert("start_at".into(), time(e.start_at));
        json.insert("end_at".into(), time(e.end_at));
        json.insert("type".into(), e.kind.clone().into());
        let state = if course.row.workflow_state == "deleted" || section.workflow_state == "deleted" {
            "deleted".to_string()
        } else {
            e.workflow_state.clone()
        };
        json.insert("enrollment_state".into(), state.into());
        json.insert("role".into(), self.rows.roles[&e.role_id].clone().into());
        json.insert("role_id".into(), e.role_id.into());
        if e.user_id == me || self.course_can(e.course_id, "read_reports") {
            json.insert("last_activity_at".into(), time(e.last_activity_at));
            json.insert("last_attended_at".into(), e.last_attended_at.map_or(Value::Null, |t| Value::String(t.utc_iso())));
            // `total_activity_time`: `super.to_i`
            json.insert("total_activity_time".into(), e.total_activity_time.unwrap_or(0).into());
        }
        if self.account_can(e.root_account_id, "manage_sis") {
            json.insert("sis_import_id".into(), opt(e.sis_batch_id));
        }
        if is_student(&e.kind) {
            json.insert(
                "grades".into(),
                Value::Object(self.grades_hash(e, me, includes, final_grade_override_enabled, opts.current_period_scores)?),
            );
        }
        if self.can_read_sis_data(Some(e.course_id)) {
            let account = self.account(course.row.account_id);
            json.insert("sis_account_id".into(), opt(account.row.sis_source_id.clone()));
            json.insert("sis_course_id".into(), opt(course.row.sis_source_id.clone()));
            json.insert("course_integration_id".into(), opt(course.row.integration_id.clone()));
            json.insert("sis_section_id".into(), opt(section.sis_source_id.clone()));
            json.insert("section_integration_id".into(), opt(section.integration_id.clone()));
            let pseudonym = opts.sis_pseudonym.or_else(|| self.trusted_sis(e));
            json.insert("sis_user_id".into(), opt(pseudonym.and_then(|p| p.sis_user_id.clone())));
        }
        json.insert("html_url".into(), self.url(&format!("/courses/{}/users/{}", e.course_id, e.user_id)));
        let user_includes: Vec<String> = includes
            .iter()
            .filter(|i| ["avatar_url", "group_ids", "uuid", "email"].contains(&i.as_str()))
            .cloned()
            .collect();
        let by_sis = e.sis_batch_id.is_some();
        if has(includes, "locked") {
            let account = course.row.account_id;
            let locked = by_sis
                && !(self.account_can(account, "manage_account_settings") || self.account_can(account, "manage_sis"));
            json.insert("locked".into(), locked.into());
        }
        if has(includes, "observed_users") && e.kind == "ObserverEnrollment" {
            if let Some(observed) = e.associated_user_id.filter(|u| self.user(*u).workflow_state != "deleted") {
                let list = self.rows.observed.get(&observed).map_or(&[][..], Vec::as_slice);
                let args = UserArgs {
                    user: observed,
                    includes: &user_includes,
                    course: context,
                    enrollments: Some(list),
                    excludes: &[],
                };
                json.insert("observed_user".into(), Value::Object(self.user_json(&args)?));
            }
        }
        if has(includes, "can_be_removed") {
            let ctx = context.ok_or(ProjectionError::Missing("can_be_removed without a context"))?;
            let sis_ok = !by_sis || self.course_can(ctx, "manage_account_settings") || self.course_can(ctx, "manage_sis");
            json.insert("can_be_removed".into(), (sis_ok && self.can_be_deleted_by(e, me, ctx)).into());
        }
        if e.temporary_enrollment_source_user_id.is_some() && temp {
            match temp_display_state {
                Some(state) => {
                    json.insert("temporary_enrollment_display_state".into(), state.into());
                }
                None => return Err(ProjectionError::Missing("temporary_enrollment_display_state")),
            }
        }
        Ok(json)
    }

    /// `Enrollment#can_be_deleted_by(@current_user, @context, session)`.
    fn can_be_deleted_by(&self, e: &Enrollment, me: i64, course: i64) -> bool {
        if e.kind == "StudentViewEnrollment" {
            return self.course_can(course, "use_student_view");
        }
        let right = match e.kind.as_str() {
            "TeacherEnrollment" => "remove_teacher_from_course",
            "TaEnrollment" => "remove_ta_from_course",
            "DesignerEnrollment" => "remove_designer_from_course",
            "ObserverEnrollment" => "remove_observer_from_course",
            "StudentEnrollment" => "remove_student_from_course",
            _ => return false,
        };
        self.course_can(course, right)
            && (e.user_id != me || self.account_can(self.course(course).row.account_id, "allow_course_admin_actions"))
            && course == e.course_id
    }

    /// `grades_hash(enrollment, @current_user, includes, opts)`.
    fn grades_hash(
        &self,
        e: &Enrollment,
        me: i64,
        includes: &[String],
        final_grade_override_enabled: Option<bool>,
        current_period_scores: bool,
    ) -> Json {
        let mut grades = Map::new();
        grades.insert("html_url".into(), self.url(&format!("/courses/{}/grades/{}", e.course_id, e.user_id)));
        if !self.grade_permissions(e, me)? {
            return Ok(grades);
        }
        // `grading_period(course, opts)`: `GradingPeriod.current_period_for(course)`
        let period = if current_period_scores { self.current_grading_period_id(e.course_id)? } else { None };
        if current_period_scores {
            grades.insert("grading_period_id".into(), opt(period));
        }
        let course = self.course(e.course_id);
        let fgo_setting = course
            .settings
            .get("allow_final_grade_override")
            .and_then(|v| v.as_str())
            == Some("true");
        let allow_override = match final_grade_override_enabled {
            Some(flag_on) => flag_on && fgo_setting,
            None => match (fgo_setting, self.rows.final_grades_override.get(&e.course_id)) {
                (false, _) => false,
                (true, Some(&on)) => on,
                (true, None) => return Err(ProjectionError::Missing("final grade override")),
            },
        };
        let score = match period {
            Some(gp) => self.rows.period_scores.get(&(e.id, gp)),
            None => self.rows.scores.get(&e.id),
        };
        let ov_score = if allow_override { score.and_then(|s| s.override_score) } else { None };
        let grade = |s: Option<f64>| self.course_score_to_grade(e.course_id, s);
        let num = |f: fn(&canvas_db::serializer_rows::Score) -> Option<f64>| opt(score.and_then(f));
        let current_points = has(includes, "current_points");
        if current_points {
            grades.insert("current_points".into(), num(|s| s.current_points));
        }
        let (current, fin) = (score.and_then(|s| s.current_score), score.and_then(|s| s.final_score));
        if self.course_can(e.course_id, "manage_grades") || self.course_can(e.course_id, "view_all_grades") {
            let (ucur, ufin) = (score.and_then(|s| s.unposted_current_score), score.and_then(|s| s.unposted_final_score));
            let ov_grade = match ov_score {
                Some(s) => match self.course_score_to_grade(e.course_id, Some(s))? {
                    Value::String(g) if !g.is_empty() => Some(g),
                    _ => None,
                },
                None => None,
            };
            grades.insert("current_grade".into(), grade(current)?);
            grades.insert("current_score".into(), opt(current));
            grades.insert("final_grade".into(), grade(fin)?);
            grades.insert("final_score".into(), opt(fin));
            if let Some(og) = ov_grade {
                grades.insert("override_grade".into(), og.into());
            }
            if let Some(os) = ov_score {
                grades.insert("override_score".into(), os.into());
            }
            grades.insert("unposted_current_score".into(), opt(ucur));
            grades.insert("unposted_current_grade".into(), grade(ucur)?);
            grades.insert("unposted_final_score".into(), opt(ufin));
            grades.insert("unposted_final_grade".into(), grade(ufin)?);
            if current_points {
                grades.insert("unposted_current_points".into(), num(|s| s.unposted_current_points));
            }
        } else {
            let eff_cur = ov_score.or(current);
            let eff_fin = ov_score.or(fin);
            grades.insert("current_grade".into(), grade(eff_cur)?);
            grades.insert("current_score".into(), opt(eff_cur));
            grades.insert("final_grade".into(), grade(eff_fin)?);
            grades.insert("final_score".into(), opt(eff_fin));
        }
        Ok(grades)
    }

    /// `grade_permissions?(user, enrollment)`.
    fn grade_permissions(&self, e: &Enrollment, me: i64) -> Result<bool, ProjectionError> {
        let hidden = self.course(e.course_id).settings.truthy("hide_final_grade");
        let p = self.p;
        let viewer = Some(UserId(me));
        Ok((me == e.user_id && !hidden)
            || self.course_can(e.course_id, "manage_grades")
            || self.course_can(e.course_id, "view_all_grades")
            || p.grants(&p.facts.users[&UserId(e.user_id)], viewer, "read_as_parent")
            || (!hidden && p.grants(&p.facts.group_facts.enrollments[&e.id], viewer, "read_grades")))
    }
}
