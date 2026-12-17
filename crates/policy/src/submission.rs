//! `Submission#set_policy` (app/models/submission.rb).

use crate::coursework_facts::Submission;
use crate::facts::EnrollmentType;
use crate::ids::UserId;
use crate::rules::{Model, ObjKey, Rule};
use crate::Policy;

impl Model for Submission {
    fn rules() -> &'static [Rule<Submission>] {
        RULES
    }
    fn key(&self) -> ObjKey {
        ObjKey::Submission(self.id)
    }
    crate::model_rights!();
}

static RULES: &[Rule<Submission>] = &[
    Rule::Given {
        when: |p, s, u| u == Some(s.user_id) && p.cw_assignment(s.assignment_id).published(),
        can: &[
            "read",
            "make_group_comment",
            "submit",
            "mark_item_read",
            "read_comments",
        ],
    },
    // non-deleted students in accounts with limited access setting enabled should not be able to comment on submissions
    Rule::Given {
        when: |p, s, u| {
            u == Some(s.user_id)
                && p.cw_assignment(s.assignment_id).published()
                && !p.limited_access_for_user(p.course(s.course_id).account, u)
        },
        can: &["comment"],
    },
    // see user_can_read_grade? before editing :read_grade permissions
    Rule::Given {
        when: |p, s, u| u == Some(s.user_id) && !p.hide_grade_from_student(s, false),
        can: &["read_grade"],
    },
    Rule::Given {
        when: |p, s, u| {
            let a = p.cw_assignment(s.assignment_id);
            a.published() && p.grants(p.course(a.course_id), u, "manage_grades")
        },
        can: &[
            "read",
            "comment",
            "make_group_comment",
            "read_grade",
            "read_comments",
            "download",
        ],
    },
    Rule::Given {
        when: |p, s, u| p.submission_can_grade(s, u),
        can: &["grade"],
    },
    Rule::Given {
        when: |p, s, u| p.assignment_user_can_read_grades(p.cw_assignment(s.assignment_id), u),
        can: &["read", "read_grade"],
    },
    Rule::Given {
        when: |p, s, u| p.submission_active_observer(s, u),
        can: &["read", "read_comments"],
    },
    Rule::Given {
        when: |p, s, u| s.posted() && p.submission_active_observer(s, u),
        can: &["read_grade"],
    },
    Rule::Given {
        when: |p, s, u| {
            if !p.submission_peer_reviewer(s, u) {
                return false;
            }
            let a = p.cw_assignment(s.assignment_id);
            let root = p.course(a.course_id).root_account;
            if p.feature_enabled(root, "peer_review_allocation_and_grading") {
                !a.peer_review_submission_required || p.assignment_submitted_by(a, u)
            } else {
                p.assignment_submitted_by(a, u)
            }
        },
        can: &["read", "comment", "make_group_comment"],
    },
    Rule::Given {
        when: |p, s, u| p.can_view_plagiarism_report(s, false, u),
        can: &["view_turnitin_report"],
    },
    Rule::Given {
        when: |p, s, u| p.can_view_plagiarism_report(s, true, u),
        can: &["view_vericite_report"],
    },
];

impl<'a> Policy<'a> {
    /// `Submission#hide_grade_from_student?(for_plagiarism:)`
    fn hide_grade_from_student(&self, s: &Submission, for_plagiarism: bool) -> bool {
        if for_plagiarism {
            return false;
        }
        let a = self.cw_assignment(s.assignment_id);
        if self.assignment_post_manually(a) {
            s.posted_at.is_none()
        } else {
            (s.graded() || s.resubmitted()) && !s.posted()
        }
    }

    /// `Submission#can_grade?(user)`
    fn submission_can_grade(&self, s: &Submission, user: Option<UserId>) -> bool {
        let user = user.or(s.grader_id);
        let a = self.cw_assignment(s.assignment_id);
        if !(a.grades_published() || self.permits_moderation(a, user)) {
            return false;
        }
        if s.deleted() || !a.published() {
            return false;
        }
        let c = self.course(s.course_id);
        if !self.grants(c, user, "manage_grades") {
            return false;
        }
        if self.cw_account_membership_allows(c, user, None) {
            return true;
        }
        let gp_closed = s
            .grading_period_id
            .and_then(|id| self.facts.coursework.grading_periods.get(&id))
            .is_some_and(|gp| gp.closed(self.now()));
        !gp_closed
    }

    /// Active observer enrollment for `user` observing `s.user_id` in `s`'s course.
    pub fn submission_active_observer(&self, s: &Submission, user: Option<UserId>) -> bool {
        let Some(u) = user else {
            return false;
        };
        let a = self.cw_assignment(s.assignment_id);
        self.facts.coursework.cw_enrollments.iter().any(|e| {
            e.course_id == a.course_id
                && e.user_id == u
                && e.kind == EnrollmentType::Observer
                && e.associated_user_id == Some(s.user_id)
                && e.workflow_state == "active"
        })
    }

    /// `Submission#peer_reviewer?(user)`
    pub fn submission_peer_reviewer(&self, s: &Submission, user: Option<UserId>) -> bool {
        let Some(u) = user else {
            return false;
        };
        let a = self.cw_assignment(s.assignment_id);
        if !a.published() || !a.peer_reviews {
            return false;
        }
        let student_participating = self.facts.coursework.cw_enrollments.iter().any(|e| {
            e.course_id == a.course_id
                && e.user_id == s.user_id
                && matches!(
                    e.kind,
                    EnrollmentType::Student | EnrollmentType::StudentView
                )
                && e.workflow_state == "active"
        });
        if !student_participating {
            return false;
        }
        self.facts
            .coursework
            .assessment_requests
            .iter()
            .any(|&(sub_id, assessor)| sub_id == s.id && assessor == u)
    }

    /// `Submission#user_can_read_grade?(user, for_plagiarism:)`
    pub fn submission_user_can_read_grade(
        &self,
        s: &Submission,
        user: Option<UserId>,
        for_plagiarism: bool,
    ) -> bool {
        let a = self.cw_assignment(s.assignment_id);
        if self.assignment_user_can_read_grades(a, user) {
            return true;
        }
        if self.hide_grade_from_student(s, for_plagiarism) {
            return false;
        }
        if user == Some(s.user_id) {
            return true;
        }
        self.grants(s, user, "read_grade")
    }

    /// `Submission#can_view_plagiarism_report(type, user)`
    fn can_view_plagiarism_report(
        &self,
        s: &Submission,
        is_vericite: bool,
        user: Option<UserId>,
    ) -> bool {
        let provider_is_vericite = s.turnitin_data.word("provider") == Some("vericite");
        if is_vericite {
            if !provider_is_vericite {
                return false;
            }
        } else if provider_is_vericite
            && !self
                .facts
                .coursework
                .non_vericite_tool_lookups
                .contains(&s.assignment_id)
        {
            return false;
        }

        let can_read = self.submission_user_can_read_grade(s, user, true);
        if !can_read {
            return false;
        }

        let a = self.cw_assignment(s.assignment_id);
        let c = self.course(a.course_id);
        if self.grants(c, user, "manage_grades") || self.grants(c, user, "view_all_grades") {
            return true;
        }

        let vis = a
            .turnitin_settings
            .word("originality_report_visibility")
            .unwrap_or("immediate");
        match vis {
            "immediate" => true,
            "after_grading" => s.current_submission_graded(),
            "after_due_date" => a.due_at.is_some_and(|d| d < self.now().into()),
            _ => false,
        }
    }
}
