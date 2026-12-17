//! `AbstractAssignment#set_policy` (app/models/abstract_assignment.rb).

use crate::coursework_facts::{Assignment, OverrideTarget};
use crate::facts::EnrollmentType;
use crate::ids::UserId;
use crate::rules::{Model, ObjKey, Rule};
use crate::Policy;

impl Model for Assignment {
    fn rules() -> &'static [Rule<Assignment>] {
        RULES
    }
    fn key(&self) -> ObjKey {
        ObjKey::Assignment(self.id)
    }
    crate::model_rights!();
}

static RULES: &[Rule<Assignment>] = &[
    Rule::Given {
        when: |p, a, u| a.published() && p.grants(p.course(a.course_id), u, "read"),
        can: &["read", "read_own_submission"],
    },
    Rule::Given {
        when: |p, a, u| {
            (a.submittable_type() || a.submission_types.as_deref() == Some("discussion_topic"))
                && p.grants(p.course(a.course_id), u, "participate_as_student")
                && !p.assignment_locked_for(a, u, false)
                && p.assignment_visible_to_user(a, u)
                && !p.assignment_excused_for(a, u)
                && p.enrollment_active_for_assignment(a, u)
        },
        can: &["submit"],
    },
    Rule::Given {
        when: |p, a, u| {
            (a.submittable_type()
                || matches!(
                    a.submission_types.as_deref(),
                    Some("discussion_topic" | "online_quiz" | "none" | "not_graded")
                ))
                && p.grants(p.course(a.course_id), u, "participate_as_student")
                && p.assignment_visible_to_user(a, u)
                && !p.limited_access_for_user(p.course(a.course_id).account, u)
        },
        can: &["attach_submission_comment_files"],
    },
    Rule::Given {
        when: |p, a, u| p.can_read_assignment(a, u),
        can: &["read"],
    },
    Rule::Given {
        when: |p, a, u| p.grants(p.course(a.course_id), u, "manage_grades"),
        can: &[
            "grade",
            "attach_submission_comment_files",
            "manage_files_add",
            "manage_files_edit",
            "manage_files_delete",
        ],
    },
    Rule::Given {
        when: |p, a, u| p.grants(p.course(a.course_id), u, "set_grading_scheme"),
        can: &["set_grading_scheme"],
    },
    Rule::Given {
        when: |p, a, u| p.grants(p.course(a.course_id), u, "manage_assignments_add"),
        can: &["create", "read"],
    },
    Rule::Given {
        when: |p, a, u| p.assignment_user_can_update(a, u),
        can: &["update"],
    },
    Rule::Given {
        when: |p, a, u| {
            let c = p.course(a.course_id);
            p.grants(c, u, "manage_assignments_delete")
                && (p.cw_account_membership_allows(c, u, None)
                    || !p.assignment_in_closed_grading_period(a))
        },
        can: &["delete"],
    },
    Rule::Given {
        when: |p, a, u| {
            if u.is_none() {
                return false;
            }
            let c = p.course(a.course_id);
            if a.submission_types.as_deref() == Some("discussion_topic")
                && !p.grants(c, u, "moderate_forum")
            {
                return false;
            }
            p.grants(c, u, "manage_assignments_edit")
        },
        can: &["manage_assign_to"],
    },
];

impl<'a> Policy<'a> {
    /// `AbstractAssignment#can_read_assignment?(user)`
    fn can_read_assignment(&self, a: &Assignment, user: Option<UserId>) -> bool {
        let c = self.course(a.course_id);
        let read_assignment = self.grants(c, user, "read");
        let read_course_content = self.grants(c, user, "read_course_content") || read_assignment;
        if a.unpublished()
            && self.grants(c, user, "view_unpublished_items")
            && read_course_content
        {
            return true;
        }
        a.published() && read_assignment
    }

    /// `AbstractAssignment#user_can_update?(user)`
    fn assignment_user_can_update(&self, a: &Assignment, user: Option<UserId>) -> bool {
        let c = self.course(a.course_id);
        if !self.grants(c, user, "manage_assignments_edit") {
            return false;
        }
        if !a.moderated_grading {
            return true;
        }
        a.final_grader_id.is_none() || self.grants(c, user, "select_final_grade")
    }

    /// `AbstractAssignment#user_can_read_grades?(user)`
    pub(crate) fn assignment_user_can_read_grades(&self, a: &Assignment, user: Option<UserId>) -> bool {
        let c = self.course(a.course_id);
        self.grants(c, user, "view_all_grades")
            || (a.published() && self.grants(c, user, "manage_grades"))
    }

    /// `AbstractAssignment#post_manually?`
    pub(crate) fn assignment_post_manually(&self, a: &Assignment) -> bool {
        if let Some(pp) = self
            .facts
            .coursework
            .post_policies
            .iter()
            .find(|pp| pp.assignment_id == Some(a.id))
        {
            return pp.post_manually;
        }
        self.facts
            .coursework
            .post_policies
            .iter()
            .find(|pp| pp.assignment_id.is_none() && pp.course_id == Some(a.course_id))
            .is_some_and(|pp| pp.post_manually)
    }

    /// `AbstractAssignment#submitted?(user:)`
    pub(crate) fn assignment_submitted_by(&self, a: &Assignment, user: Option<UserId>) -> bool {
        let Some(u) = user else {
            return false;
        };
        let Some(summary) = self
            .facts
            .coursework
            .submissions_by_assignment_user
            .get(&(a.id, u))
        else {
            return false;
        };
        a.non_digital_submission() || summary.has_submission
    }

    /// `AbstractAssignment#excused_for?(user)`
    fn assignment_excused_for(&self, a: &Assignment, user: Option<UserId>) -> bool {
        let Some(u) = user else {
            return false;
        };
        self.facts
            .coursework
            .submissions_by_assignment_user
            .get(&(a.id, u))
            .is_some_and(|s| s.excused)
    }

    /// `AbstractAssignment#in_closed_grading_period?`
    pub fn assignment_in_closed_grading_period(&self, a: &Assignment) -> bool {
        if !self
            .facts
            .coursework
            .courses_with_grading_periods
            .contains(&a.course_id)
        {
            return false;
        }
        let Some(subs) = self
            .facts
            .coursework
            .active_submissions_by_assignment
            .get(&a.id)
        else {
            return false;
        };
        let now = self.now();
        subs.iter().any(|&(u, gp_id)| {
            let gp_closed = gp_id
                .and_then(|id| self.facts.coursework.grading_periods.get(&id))
                .is_some_and(|gp| gp.workflow_state_active && gp.closed(now));
            if !gp_closed {
                return false;
            }
            self.facts.coursework.cw_enrollments.iter().any(|e| {
                e.course_id == a.course_id
                    && e.user_id == u
                    && e.kind == EnrollmentType::Student
                    && !matches!(
                        e.workflow_state.as_str(),
                        "rejected" | "completed" | "deleted" | "inactive"
                    )
            })
        })
    }

    /// `AbstractAssignment#low_level_locked_for?(user, check_policies:)`
    pub fn assignment_locked_for(
        &self,
        a: &Assignment,
        user: Option<UserId>,
        check_policies: bool,
    ) -> bool {
        let c = self.course(a.course_id);
        if check_policies && self.grants(c, user, "read_as_admin") {
            return false;
        }
        let (unlock_at, lock_at, _) = self.overridden_dates(
            OverrideTarget::Assignment(a.id),
            c,
            user,
            a.unlock_at,
            a.lock_at,
            a.due_at,
            a.only_visible_to_overrides,
            a.group_category_id,
        );
        let paces = self.course_enable_paces(c);
        if !paces && unlock_at.is_some_and(|t| t > self.now().into()) {
            return true;
        }
        if !paces && lock_at.is_some_and(|t| t < self.now().into()) {
            return true;
        }
        if a.submission_types.as_deref() == Some("discussion_topic") {
            if let Some(&dt_id) = self.facts.coursework.topic_by_assignment.get(&a.id) {
                let dt = self.cw_topic(dt_id);
                if self.topic_locked_for(dt, user, check_policies) {
                    return true;
                }
            }
        }
        false
    }

    /// `DatesOverridable#visible_to_everyone` for an Assignment.
    pub fn assignment_visible_to_everyone(&self, a: &Assignment) -> bool {
        let all_ovs = self.all_active_overrides_for(OverrideTarget::Assignment(a.id));
        if all_ovs.iter().any(|o| o.set_type == "Course") {
            return true;
        }
        if a.only_visible_to_overrides {
            return false;
        }
        let mod_ids = self
            .facts
            .coursework
            .assignment_modules
            .get(&a.id)
            .map(Vec::as_slice)
            .unwrap_or(&[]);
        if mod_ids.is_empty() {
            return true;
        }
        mod_ids.iter().any(|m| {
            !all_ovs
                .iter()
                .any(|o| o.context_module_id == Some(*m))
        })
    }

    /// `AssignmentOverrideApplicator.assignment_overridden_for(a, user)` dates `(unlock_at, lock_at, due_at)`.
    pub fn assignment_overridden_dates(
        &self,
        a: &Assignment,
        user: Option<UserId>,
    ) -> (
        Option<canvas_db::civil_date::WideTime>,
        Option<canvas_db::civil_date::WideTime>,
        Option<canvas_db::civil_date::WideTime>,
    ) {
        self.overridden_dates(
            OverrideTarget::Assignment(a.id),
            self.course(a.course_id),
            user,
            a.unlock_at,
            a.lock_at,
            a.due_at,
            a.only_visible_to_overrides,
            a.group_category_id,
        )
    }

    /// `DifferentiableAssignment#visible_to_user?(user)` for an Assignment.
    pub fn assignment_visible_to_user(&self, a: &Assignment, user: Option<UserId>) -> bool {
        if self.assignment_visible_to_everyone(a) {
            return true;
        }
        let Some(u) = user else {
            return false;
        };
        let c = self.course(a.course_id);
        if self.teacher_or_public_user(u, c) {
            return true;
        }
        let user_ids: Vec<UserId> = if !self.course_user_has_been_observer(c, u) {
            vec![u]
        } else {
            let obs = self.observed_student_ids(c.id, u);
            if obs.is_empty() {
                return true;
            }
            let mut v = vec![u];
            v.extend(obs);
            v
        };

        if matches!(a.workflow_state.as_str(), "deleted" | "unpublished") {
            return false;
        }

        let all_ovs = self.all_active_overrides_for(OverrideTarget::Assignment(a.id));
        let mod_ids = self
            .facts
            .coursework
            .assignment_modules
            .get(&a.id)
            .map(Vec::as_slice)
            .unwrap_or(&[]);
        let dt_id = self.facts.coursework.topic_by_assignment.get(&a.id).copied();
        let dt_section_ovs: Vec<i64> = dt_id
            .filter(|id| {
                self.facts
                    .coursework
                    .discussion_topics
                    .get(id)
                    .is_some_and(|dt| !matches!(dt.workflow_state.as_str(), "deleted" | "unpublished"))
            })
            .map(|id| {
                self.facts
                    .coursework
                    .overrides
                    .iter()
                    .filter(|o| o.discussion_topic_id == Some(id) && o.set_type == "CourseSection")
                    .filter_map(|o| o.set_id)
                    .collect()
            })
            .unwrap_or_default();

        // Check per candidate user_id (matching AssignmentVisibleToStudentRepository UNION/EXCEPT order)
        for uid in user_ids {
            let student_enrs: Vec<_> = self
                .facts
                .coursework
                .cw_enrollments
                .iter()
                .filter(|e| {
                    e.course_id == a.course_id
                        && e.user_id == uid
                        && matches!(
                            e.kind,
                            EnrollmentType::Student | EnrollmentType::StudentView
                        )
                        && !matches!(
                            e.workflow_state.as_str(),
                            "deleted" | "rejected" | "inactive"
                        )
                })
                .collect();
            if student_enrs.is_empty() {
                continue;
            }
            let student_secs: Vec<i64> = student_enrs.iter().map(|e| e.course_section_id).collect();

            // Branch 1: everyone (only_visible_to_overrides == false and a module without overrides or no modules)
            let mut visible = !a.only_visible_to_overrides
                && (mod_ids.is_empty()
                    || mod_ids
                        .iter()
                        .any(|m| !all_ovs.iter().any(|o| o.context_module_id == Some(*m))));

            // Branch 2: Group overrides (collaborative or non-collaborative)
            if !visible {
                visible = all_ovs.iter().any(|o| {
                    o.set_type == "Group"
                        && !o.unassign_item
                        && o.set_id.is_some_and(|gid| {
                            self.facts
                                .coursework
                                .groups
                                .get(&gid)
                                .is_some_and(|g| !g.deleted())
                                && self.group_has_member(gid, uid)
                        })
                });
            }

            // Branch 3: Section overrides (assignment, module, or linked discussion_topic)
            if !visible {
                let by_assign_or_mod = all_ovs.iter().any(|o| {
                    o.set_type == "CourseSection"
                        && !o.unassign_item
                        && o.set_id.is_some_and(|s| student_secs.contains(&s))
                });
                let by_dt = dt_section_ovs.iter().any(|s| student_secs.contains(s));
                visible = by_assign_or_mod || by_dt;
            }

            // EXCEPT unassigned section overrides on this assignment
            if visible {
                let unassigned_sec = all_ovs.iter().any(|o| {
                    o.assignment_id == Some(a.id)
                        && o.set_type == "CourseSection"
                        && o.unassign_item
                        && o.set_id.is_some_and(|s| student_secs.contains(&s))
                });
                if unassigned_sec {
                    visible = false;
                }
            }

            // Branch 4: ADHOC overrides
            if !visible {
                visible = all_ovs.iter().any(|o| {
                    o.set_type == "ADHOC"
                        && !o.unassign_item
                        && self
                            .facts
                            .coursework
                            .override_students
                            .iter()
                            .any(|aos| aos.assignment_override_id == o.id && aos.user_id == uid)
                });
            }

            // EXCEPT unassigned ADHOC overrides on this assignment
            if visible {
                let unassigned_adhoc = all_ovs.iter().any(|o| {
                    o.assignment_id == Some(a.id)
                        && o.set_type == "ADHOC"
                        && o.unassign_item
                        && self
                            .facts
                            .coursework
                            .override_students
                            .iter()
                            .any(|aos| aos.assignment_override_id == o.id && aos.user_id == uid)
                });
                if unassigned_adhoc {
                    visible = false;
                }
            }

            // Branch 5: Course override
            if !visible {
                visible = all_ovs.iter().any(|o| {
                    o.assignment_id == Some(a.id)
                        && o.set_type == "Course"
                        && o.set_id == Some(a.course_id.0)
                });
            }

            if visible {
                return true;
            }
        }
        false
    }

    /// `AbstractAssignment#enrollment_active_for_assignment?(user)`
    fn enrollment_active_for_assignment(&self, a: &Assignment, user: Option<UserId>) -> bool {
        let Some(u) = user else {
            return false;
        };
        // Rails `AbstractAssignment#enrollment_active_for_assignment?` queries
        // `Enrollment.where(user_id:, course_id: context_id)` on `Shard.default`
        // without `.shard(self)`, so enrollments on remote shards are not seen.
        if a.course_id.0 >= 10_000_000_000_000 {
            return false;
        }
        let active_secs: Vec<i64> = self
            .facts
            .coursework
            .cw_enrollments
            .iter()
            .filter(|e| {
                e.user_id == u
                    && e.course_id == a.course_id
                    && matches!(
                        e.kind,
                        EnrollmentType::Student | EnrollmentType::StudentView
                    )
                    && e.workflow_state == "active"
            })
            .map(|e| e.course_section_id)
            .collect();
        if active_secs.is_empty() {
            return false;
        }
        let all_ovs = self.all_active_overrides_for(OverrideTarget::Assignment(a.id));
        if all_ovs.is_empty() {
            return true;
        }
        if all_ovs.iter().any(|o| o.set_type == "Course") || !a.only_visible_to_overrides {
            return true;
        }
        for kind in ["ADHOC", "Group", "CourseSection"] {
            for ov in all_ovs.iter().filter(|o| o.set_type == kind) {
                match kind {
                    "ADHOC" => {
                        if self
                            .facts
                            .coursework
                            .override_students
                            .iter()
                            .any(|aos| aos.assignment_override_id == ov.id && aos.user_id == u)
                        {
                            return true;
                        }
                    }
                    "Group" => {
                        if ov.set_id.is_some_and(|gid| self.group_has_member(gid, u)) {
                            return true;
                        }
                    }
                    "CourseSection" => {
                        if ov.set_id.is_some_and(|s| active_secs.contains(&s)) {
                            return true;
                        }
                    }
                    _ => {}
                }
            }
        }
        false
    }
}
