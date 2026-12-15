//! The part of `routes::modules::assignment_info` other areas use; the rest is in
//! rust/crates/web-modules/src/routes/modules/assignment_info.rs.

use std::collections::{HashMap, HashSet};
use canvas_db::modules_rows as mdb;
use canvas_db::modules_rows::OverrideDetailRow;
use chrono::NaiveDateTime;
use crate::api::Fallback;

pub struct OverrideEvalCtx {
    pub uid: i64,
    pub user_is_admin: bool,
    pub deprioritize_nonactive: bool,
    pub ov_students: HashMap<i64, Vec<i64>>,
    pub current_invited_users: HashSet<i64>,
    pub enrollments: Vec<mdb::CourseEnrollmentInfo>,
    pub groups_by_user: HashMap<i64, HashSet<i64>>,
    pub active_sections_count: i64,
    pub user_tz: crate::routes::calendar::tz::CalTz,
}

pub struct LoTarget {
    pub id: i64,
    pub selector_prefix: &'static str,
    pub due_at: Option<NaiveDateTime>,
    pub unlock_at: Option<NaiveDateTime>,
    pub lock_at: Option<NaiveDateTime>,
    pub only_visible_to_overrides: bool,
    pub has_sub_assignments: bool,
    pub include_availability_dates: bool,
}

impl OverrideEvalCtx {
    pub fn user_has_been_student(&self, uid: i64) -> bool {
        self.enrollments.iter().any(|e| {
            e.user_id == uid
                && matches!(
                    e.enrollment_type.as_str(),
                    "StudentEnrollment" | "StudentViewEnrollment"
                )
        })
    }

    pub fn user_has_been_admin(&self, uid: i64) -> bool {
        self.enrollments.iter().any(|e| {
            e.user_id == uid
                && matches!(
                    e.enrollment_type.as_str(),
                    "TeacherEnrollment" | "TaEnrollment" | "DesignerEnrollment"
                )
        })
    }

    pub fn user_has_been_observer(&self, uid: i64) -> bool {
        self.enrollments
            .iter()
            .any(|e| e.user_id == uid && e.enrollment_type == "ObserverEnrollment")
    }

    pub fn user_has_no_enrollments(&self, uid: i64) -> bool {
        !self.enrollments.iter().any(|e| e.user_id == uid)
    }

    pub fn observed_student_ids(&self, uid: i64) -> Vec<i64> {
        let mut out = Vec::new();
        for e in &self.enrollments {
            if e.user_id == uid
                && e.enrollment_type == "ObserverEnrollment"
                && matches!(e.workflow_state.as_str(), "active" | "invited" | "creation_pending")
            {
                if let Some(sid) = e.associated_user_id {
                    let student_ok = self.enrollments.iter().any(|se| {
                        se.user_id == sid
                            && matches!(
                                se.enrollment_type.as_str(),
                                "StudentEnrollment" | "StudentViewEnrollment"
                            )
                            && !matches!(
                                se.workflow_state.as_str(),
                                "rejected" | "completed" | "deleted" | "inactive"
                            )
                    });
                    if student_ok && !out.contains(&sid) {
                        out.push(sid);
                    }
                }
            }
        }
        out
    }

    pub fn overrides_for_user_direct<'a>(
        &self,
        uid: i64,
        all_ovs: &[&'a OverrideDetailRow],
    ) -> Vec<&'a OverrideDetailRow> {
        if self.user_has_been_admin(uid) || self.user_has_no_enrollments(uid) {
            return all_ovs.to_vec();
        }
        let user_sections: HashSet<i64> = self
            .enrollments
            .iter()
            .filter(|e| e.user_id == uid)
            .map(|e| e.course_section_id)
            .collect();
        let user_groups = self.groups_by_user.get(&uid);
        all_ovs
            .iter()
            .copied()
            .filter(|o| match o.set_type.as_str() {
                "Course" => true,
                "CourseSection" => o.set_id.is_some_and(|sid| user_sections.contains(&sid)),
                "Group" => o
                    .set_id
                    .is_some_and(|gid| user_groups.is_some_and(|gs| gs.contains(&gid))),
                "ADHOC" => self
                    .ov_students
                    .get(&o.id)
                    .is_some_and(|sids| sids.contains(&uid)),
                _ => false,
            })
            .collect()
    }

    pub fn overrides_for_user<'a>(
        &self,
        uid: i64,
        all_ovs: &[&'a OverrideDetailRow],
    ) -> Vec<&'a OverrideDetailRow> {
        if self.user_has_been_admin(uid) || self.user_has_no_enrollments(uid) {
            return all_ovs.to_vec();
        }
        let observed = self.observed_student_ids(uid);
        if !observed.is_empty() {
            let mut seen = HashSet::new();
            let mut out = Vec::new();
            for o in all_ovs {
                if o.set_type == "ADHOC"
                    && self
                        .ov_students
                        .get(&o.id)
                        .is_some_and(|sids| sids.contains(&uid))
                    && seen.insert(o.id)
                {
                    out.push(*o);
                }
            }
            for sid in observed {
                for o in self.overrides_for_user_direct(sid, all_ovs) {
                    if seen.insert(o.id) {
                        out.push(o);
                    }
                }
            }
            return out;
        }
        self.overrides_for_user_direct(uid, all_ovs)
    }

    pub fn select_date_pool<'a>(
        &self,
        uid: i64,
        lo: &LoTarget,
        date_ovs: Vec<&'a OverrideDetailRow>,
    ) -> Option<Vec<&'a OverrideDetailRow>> {
        if date_ovs.is_empty() {
            return None;
        }
        let is_nonactive = |o: &OverrideDetailRow| -> bool {
            if !self.deprioritize_nonactive || o.set_type != "CourseSection" {
                return false;
            }
            let Some(sec_id) = o.set_id else { return false };
            self.enrollments
                .iter()
                .filter(|e| e.user_id == uid && e.course_section_id == sec_id)
                .last()
                .map(|e| e.workflow_state.as_str())
                .is_some_and(|s| s != "active")
        };
        let (nonactive, active): (Vec<_>, Vec<_>) =
            date_ovs.into_iter().partition(|o| is_nonactive(o));
        if !active.is_empty() {
            Some(active)
        } else if lo.only_visible_to_overrides && !nonactive.is_empty() {
            Some(nonactive)
        } else {
            None
        }
    }

    pub fn overridden_due_at(
        &self,
        uid: i64,
        lo: &LoTarget,
        all_ovs: &[&OverrideDetailRow],
    ) -> Option<NaiveDateTime> {
        if all_ovs.is_empty() {
            return lo.due_at;
        }
        let ovs: Vec<&OverrideDetailRow> = self
            .overrides_for_user(uid, all_ovs)
            .into_iter()
            .take_while(|o| !o.unassign_item)
            .collect();
        let date_ovs: Vec<&OverrideDetailRow> = ovs
            .into_iter()
            .filter(|o| o.context_module_id.is_none() && o.due_at_overridden)
            .collect();
        let Some(pool) = self.select_date_pool(uid, lo, date_ovs) else {
            return lo.due_at;
        };
        if let Some(adhoc) = pool.iter().find(|o| o.set_type == "ADHOC") {
            return adhoc.due_at;
        }
        if pool.iter().any(|o| o.due_at.is_none()) {
            return None;
        }
        pool.iter().filter_map(|o| o.due_at).max()
    }

    pub fn overridden_unlock_at(
        &self,
        uid: i64,
        lo: &LoTarget,
        all_ovs: &[&OverrideDetailRow],
        now: NaiveDateTime,
    ) -> Option<NaiveDateTime> {
        if all_ovs.is_empty() {
            return lo.unlock_at;
        }
        let ovs: Vec<&OverrideDetailRow> = self
            .overrides_for_user(uid, all_ovs)
            .into_iter()
            .take_while(|o| !o.unassign_item)
            .collect();
        let date_ovs: Vec<&OverrideDetailRow> = ovs
            .into_iter()
            .filter(|o| {
                o.context_module_id.is_none()
                    && o.unlock_at_overridden
                    && !o.lock_at.is_some_and(|l| l < now)
            })
            .collect();
        let Some(pool) = self.select_date_pool(uid, lo, date_ovs) else {
            return lo.unlock_at;
        };
        if let Some(adhoc) = pool.iter().find(|o| o.set_type == "ADHOC") {
            return adhoc.unlock_at;
        }
        if pool.iter().any(|o| o.unlock_at.is_none()) {
            return None;
        }
        pool.iter().filter_map(|o| o.unlock_at).min()
    }

    pub fn overridden_lock_at(
        &self,
        uid: i64,
        lo: &LoTarget,
        all_ovs: &[&OverrideDetailRow],
    ) -> Option<NaiveDateTime> {
        if all_ovs.is_empty() {
            return lo.lock_at;
        }
        let ovs: Vec<&OverrideDetailRow> = self
            .overrides_for_user(uid, all_ovs)
            .into_iter()
            .take_while(|o| !o.unassign_item)
            .collect();
        let date_ovs: Vec<&OverrideDetailRow> = ovs
            .into_iter()
            .filter(|o| o.context_module_id.is_none() && o.lock_at_overridden)
            .collect();
        let Some(pool) = self.select_date_pool(uid, lo, date_ovs) else {
            return lo.lock_at;
        };
        if let Some(adhoc) = pool.iter().find(|o| o.set_type == "ADHOC") {
            return adhoc.lock_at;
        }
        if pool.iter().any(|o| o.lock_at.is_none()) {
            return None;
        }
        pool.iter().filter_map(|o| o.lock_at).max()
    }
}

pub async fn overridden_due_ats_for_student(
    pool: &canvas_db::PgPool,
    course_id: i64,
    uid: i64,
    deprioritize_nonactive: bool,
    cps: &[&canvas_db::modules_html_rows::SubAssignmentRow],
) -> Result<HashMap<i64, Option<NaiveDateTime>>, Fallback> {
    let cp_ids: Vec<i64> = cps.iter().map(|c| c.id).collect();
    let active_ovs = mdb::active_overrides_for_tag_info(pool, &cp_ids, &[], &[]).await?;
    if active_ovs.is_empty() {
        return Ok(HashMap::new());
    }
    let ov_ids: Vec<i64> = active_ovs.iter().map(|o| o.id).collect();
    let ov_students = mdb::active_override_students_map(pool, &ov_ids).await?;
    let enrollments = mdb::course_enrollments_for_users(pool, course_id, &[uid]).await?;
    let groups_by_user = mdb::user_accepted_group_ids(pool, &[uid]).await?;
    let ctx = OverrideEvalCtx {
        uid,
        user_is_admin: false,
        deprioritize_nonactive,
        ov_students,
        current_invited_users: HashSet::new(),
        enrollments,
        groups_by_user,
        active_sections_count: 0,
        user_tz: crate::routes::calendar::tz::CalTz::utc(),
    };
    let mut ov_by_asg: HashMap<i64, Vec<&OverrideDetailRow>> = HashMap::new();
    for o in &active_ovs {
        if let Some(aid) = o.assignment_id {
            ov_by_asg.entry(aid).or_default().push(o);
        }
    }
    let mut out = HashMap::with_capacity(cps.len());
    for cp in cps {
        let direct = ov_by_asg.get(&cp.id).map(Vec::as_slice).unwrap_or(&[]);
        let lo = LoTarget {
            id: cp.id,
            selector_prefix: "subassignment",
            due_at: cp.due_at,
            unlock_at: None,
            lock_at: None,
            only_visible_to_overrides: cp.only_visible_to_overrides,
            has_sub_assignments: false,
            include_availability_dates: false,
        };
        out.insert(cp.id, ctx.overridden_due_at(uid, &lo, direct));
    }
    Ok(out)
}
