//! `Api::V1::Section#section_json`.

use serde_json::{Map, json};

use crate::{Json, ProjectionError, View, opt, time};

impl View<'_> {
    /// `section_json(section, @current_user, session, includes)`.
    pub fn section_json(&self, id: i64, includes: &[String]) -> Json {
        let has = |name: &str| includes.iter().any(|i| i == name);
        if has("students") || has("passback_status") {
            return Err(ProjectionError::Missing("section_json students or passback_status"));
        }
        let s = &self.rows.sections[&id];
        let course = self.course(s.course_id);
        let mut json = Map::new();
        json.insert("id".into(), s.id.into());
        json.insert("name".into(), s.name.clone().into());
        json.insert("course_id".into(), s.course_id.into());
        json.insert("nonxlist_course_id".into(), opt(s.nonxlist_course_id));
        json.insert("start_at".into(), time(s.start_at));
        json.insert("end_at".into(), time(s.end_at));
        json.insert("restrict_enrollments_to_section_dates".into(), opt(s.restrict_enrollments_to_section_dates));
        json.insert("created_at".into(), time(Some(s.created_at)));
        if self.course_can(s.course_id, "read_sis") || self.course_can(s.course_id, "manage_sis") {
            json.insert("sis_section_id".into(), opt(s.sis_source_id.clone()));
            json.insert("sis_course_id".into(), opt(course.row.sis_source_id.clone()));
            json.insert("integration_id".into(), opt(s.integration_id.clone()));
        }
        if self.course_can(s.course_id, "manage_sis") {
            json.insert("sis_import_id".into(), opt(s.sis_batch_id));
        }
        let counts = || self.rows.section_counts.get(&id).copied().expect("Need::section_counts");
        if has("total_students") {
            json.insert("total_students".into(), counts().0.into());
        }
        if has("user_count") {
            json.insert("user_count".into(), counts().1.into());
        }
        if has("permissions") {
            let p = self.p;
            let section = &p.facts.group_facts.course_sections[&id];
            json.insert("permissions".into(), json!({"manage_calendar": p.grants(section, self.me(), "manage_calendar")}));
        }
        Ok(json)
    }
}
