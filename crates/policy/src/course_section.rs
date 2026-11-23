//! `CourseSection#set_policy` (app/models/course_section.rb).

use crate::account::perm;
use crate::enrollment_facts::CourseSection;
use crate::rules::{Model, ObjKey, Rule};
use crate::PermContext;

impl Model for CourseSection {
    fn rules() -> &'static [Rule<CourseSection>] {
        RULES
    }
    fn key(&self) -> ObjKey {
        ObjKey::CourseSection(self.id)
    }
    crate::model_rights!();
}

static RULES: &[Rule<CourseSection>] = &[
    Rule::Given {
        when: |p, s, u| p.grants(&p.facts.courses[&s.course], u, "manage_sections_add"),
        can: &["read", "create"],
    },
    Rule::Given {
        when: |p, s, u| p.grants(&p.facts.courses[&s.course], u, "manage_sections_edit"),
        can: &["read", "update"],
    },
    Rule::Given {
        when: |p, s, u| p.grants(&p.facts.courses[&s.course], u, "manage_sections_delete"),
        can: &["read", "delete"],
    },
    Rule::Given {
        when: |p, s, u| {
            let c = &p.facts.courses[&s.course];
            p.grants(c, u, "manage_students") || p.grants(c, u, "allow_course_admin_actions")
        },
        can: &["read"],
    },
    Rule::Given {
        when: |p, s, u| {
            p.course_account_membership_allows(&p.facts.courses[&s.course], u, perm("read_roster"))
        },
        can: &["read"],
    },
    Rule::Given {
        when: |p, s, u| {
            u.is_some_and(|u| {
                let cal = perm("manage_calendar");
                p.course_enrollment_rows(s.course).any(|e| {
                    e.user == u
                        && e.active_by_date()
                        && (!e.limit_privileges_to_course_section || e.course_section == s.id)
                        && p.role_allows(PermContext::Course(s.course), cal, e.role, None)
                })
            })
        },
        can: &["manage_calendar"],
    },
    Rule::Given {
        when: |p, s, u| {
            p.course_account_membership_allows(
                &p.facts.courses[&s.course],
                u,
                perm("manage_calendar"),
            )
        },
        can: &["manage_calendar"],
    },
    Rule::Given {
        when: |p, s, u| {
            u.is_some() && p.course_section_visible_to(&p.facts.courses[&s.course], u, s)
        },
        can: &["read"],
    },
    Rule::Given {
        when: |p, s, u| p.grants(&p.facts.courses[&s.course], u, "manage_grades"),
        can: &["manage_grades"],
    },
    Rule::Given {
        when: |p, s, u| p.grants(&p.facts.courses[&s.course], u, "read_as_admin"),
        can: &["read_as_admin"],
    },
];
