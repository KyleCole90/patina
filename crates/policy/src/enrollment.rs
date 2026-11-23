//! `Enrollment#set_policy` (app/models/enrollment.rb).

use crate::enrollment_facts::Enrollment;
use crate::facts::EnrollmentType;
use crate::rules::{Model, ObjKey, Rule};

impl Model for Enrollment {
    fn rules() -> &'static [Rule<Enrollment>] {
        RULES
    }
    fn key(&self) -> ObjKey {
        ObjKey::Enrollment(self.id)
    }
    crate::model_rights!();
}

static RULES: &[Rule<Enrollment>] = &[
    Rule::Given {
        when: |p, e, u| {
            let c = &p.facts.courses[&e.course];
            ["manage_students", "allow_course_admin_actions", "read_roster"]
                .iter()
                .any(|r| p.grants(c, u, r))
        },
        can: &["read"],
    },
    Rule::Given {
        when: |_, e, u| u == Some(e.user),
        can: &["read", "read_grades"],
    },
    Rule::Given {
        when: |p, e, u| {
            let c = &p.facts.courses[&e.course];
            p.students_visible_to_priors_contains(c, u, e.user)
                && (p.grants(c, u, "manage_grades") || p.grants(c, u, "view_all_grades"))
        },
        can: &["read", "read_grades"],
    },
    Rule::Given {
        when: |p, e, u| {
            u.is_some_and(|u| {
                p.course_enrollment_rows(e.course).any(|obs| {
                    obs.kind == EnrollmentType::Observer
                        && !matches!(obs.workflow_state.as_str(), "rejected" | "deleted")
                        && obs.user == u
                        && obs.associated_user == Some(e.user)
                })
            })
        },
        can: &["read", "read_grades"],
    },
    Rule::Given {
        when: |p, e, u| {
            let c = &p.facts.courses[&e.course];
            p.grants(c, u, "participate_as_student")
                && p.facts
                    .group_facts
                    .user_show_services
                    .get(&e.user)
                    .copied()
                    .unwrap_or(false)
        },
        can: &["read_services"],
    },
    // read_services says this person has permission to see what web services
    // this enrollment has linked to their account
    Rule::Given {
        when: |p, e, u| {
            p.grants(e, u, "read")
                && p.facts
                    .group_facts
                    .user_show_services
                    .get(&e.user)
                    .copied()
                    .unwrap_or(false)
        },
        can: &["read_services"],
    },
];
