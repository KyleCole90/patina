//! `Course#set_policy` (app/models/course.rb).

use yaml_rust2::Yaml;

use crate::account::perm;
use crate::facts::{Course, CourseState, Enrollment, EnrollmentType};
use crate::ids::UserId;
use crate::registry::{Concluded, PermissionDef};
use crate::rules::{Model, ObjKey, Rule, every_permission};
use crate::{PermContext, Policy};

use CourseState::*;

impl Model for Course {
    fn rules() -> &'static [Rule<Course>] {
        RULES
    }
    fn key(&self) -> ObjKey {
        ObjKey::Course(self.id)
    }
    crate::model_rights!();
}

const ADMIN_RIGHTS: &[&str] = &[
    "read_as_admin",
    "read",
    "read_as_member",
    "manage",
    "update",
    "read_outcomes",
    "view_unpublished_items",
    "view_feature_flags",
    "read_rubrics",
    "use_student_view",
];

// The `session[:enrollment_uuid]` rule is left out: Policy has no session.
static RULES: &[Rule<Course>] = &[
    Rule::Given {
        when: |_, c, u| c.unenrolled_can_read(u, &c.course_visibility()),
        can: &["read", "read_outcomes", "read_syllabus"],
    },
    Rule::Given {
        when: |p, c, u| {
            p.grants(c, u, "read_as_member") || c.unenrolled_can_read(u, &c.syllabus_visibility())
        },
        can: &["read_syllabus"],
    },
    Rule::Given {
        when: |p, c, u| {
            p.grants(c, u, "read_as_member") || c.unenrolled_can_read(u, &c.files_visibility())
        },
        can: &["read_files"],
    },
    Rule::EachPermission {
        only: every_permission,
        when: |p, c, u, perm| {
            p.active_enrollment_allows(c, u, perm, !perm.restrict_future_enrollments)
                || p.membership_allows(c, u, perm)
        },
    },
    Rule::Given {
        when: |p, c, u| {
            matches!(c.state, Available | Completed)
                && p.has_enrollment(c, u, Enrollment::not_inactive_by_date)
        },
        can: &["read", "read_outcomes", "read_as_member"],
    },
    // active students
    Rule::Given {
        when: |p, c, u| {
            c.state == Available
                && p.has_enrollment(c, u, |e| {
                    e.active_by_date() && e.kind == EnrollmentType::Student
                })
        },
        can: &[
            "read",
            "participate_as_student",
            "read_grades",
            "read_outcomes",
            "read_as_member",
            "reset_what_if_grades",
        ],
    },
    Rule::Given {
        when: |p, c, u| {
            matches!(c.state, Available | Completed)
                && p.has_enrollment(c, u, |e| {
                    e.active_by_date()
                        && e.kind == EnrollmentType::Observer
                        && e.associated_user.is_some()
                })
        },
        can: &["read_grades"],
    },
    // active admins (Teacher/TA/Designer)
    Rule::Given {
        when: |p, c, u| {
            matches!(c.state, Available | Created | Claimed)
                && p.has_enrollment(c, u, |e| e.kind.admin() && e.active_by_date())
        },
        can: ADMIN_RIGHTS,
    },
    Rule::Given {
        when: |p, c, u| p.grants(c, u, "manage") && !p.restricts_grading_schemes(c),
        can: &["set_grading_scheme"],
    },
    Rule::Given {
        when: |p, c, u| p.grants(c, u, "manage_grades") && !p.restricts_grading_schemes(c),
        can: &["manage_grading_schemes"],
    },
    // Teachers and Designers can reset content, but not TAs
    Rule::Given {
        when: |p, c, u| {
            c.state != Deleted
                && !c.template
                && p.content_admin_allows(c, u, Enrollment::active_by_date, "manage_courses_reset")
        },
        can: &["reset_content"],
    },
    Rule::Given {
        when: |p, c, u| {
            !c.template
                && c.state != Deleted
                && !c.has_sis_source_id
                && p.content_admin_allows(c, u, Enrollment::active_by_date, "manage_courses_delete")
        },
        can: &["delete"],
    },
    // student view student
    Rule::Given {
        when: |p, c, u| {
            u.is_some_and(|u| p.fake_student(u))
                && p.has_enrollment(c, u, |e| {
                    !["rejected", "completed", "deleted", "inactive"]
                        .contains(&e.workflow_state.as_str())
                })
        },
        can: &[
            "read",
            "participate_as_student",
            "read_grades",
            "read_outcomes",
            "read_as_member",
        ],
    },
    // prior users
    Rule::Given {
        when: |p, c, u| {
            matches!(c.state, Available | Completed)
                && p.has_enrollment(c, u, Enrollment::completed_by_date)
        },
        can: &["read", "read_outcomes", "read_as_member"],
    },
    // admin of a concluded course
    Rule::Given {
        when: |p, c, u| {
            c.state != Deleted
                && p.has_enrollment(c, u, |e| e.kind.admin() && e.completed_by_date())
        },
        can: &[
            "read",
            "read_as_admin",
            "use_student_view",
            "read_outcomes",
            "view_unpublished_items",
            "read_rubrics",
            "read_as_member",
        ],
    },
    // overridable permissions for concluded users
    Rule::EachPermission {
        only: |perm| perm.applies_to_concluded != Concluded::No,
        when: |p, c, u, perm| {
            c.state != Deleted
                && p.course_enrollments(c, Some(u)).any(|e| {
                    e.completed_by_date()
                        && p.enrollment_allows(c, e, perm)
                        && match perm.applies_to_concluded {
                            Concluded::Only(roles) => {
                                e.kind.base_role().is_some_and(|r| roles.contains(r))
                            }
                            _ => true,
                        }
                })
        },
    },
    // Teacher or Designer of a concluded course
    Rule::Given {
        when: |p, c, u| {
            !c.has_sis_source_id
                && c.state != Deleted
                && !c.template
                && p.content_admin_allows(
                    c,
                    u,
                    Enrollment::completed_by_date,
                    "manage_courses_delete",
                )
        },
        can: &["delete"],
    },
    // student of a concluded course
    Rule::Given {
        when: |p, c, u| {
            matches!(c.state, Available | Completed)
                && p.has_enrollment(c, u, |e| {
                    e.completed_by_date()
                        && (e.kind == EnrollmentType::Student
                            || (e.kind == EnrollmentType::Observer && e.associated_user.is_some()))
                })
        },
        can: &["read", "read_grades", "read_outcomes", "read_as_member"],
    },
    // admins
    Rule::Given {
        when: |p, c, u| u.is_some_and(|u| !p.course_account_users(c, u).is_empty()),
        can: &["read_as_admin", "view_unpublished_items"],
    },
    Rule::Given {
        when: |p, c, u| p.membership_allows(c, u, perm("manage_courses_admin")),
        can: &[
            "manage",
            "update",
            "use_student_view",
            "view_feature_flags",
            "set_grading_scheme",
            "manage_grading_schemes",
        ],
    },
    Rule::Given {
        when: |p, c, u| !c.template && p.membership_allows(c, u, perm("manage_courses_reset")),
        can: &["reset_content"],
    },
    Rule::Given {
        when: |p, c, u| !c.template && p.membership_allows(c, u, perm("manage_courses_delete")),
        can: &["delete"],
    },
    Rule::Given {
        when: |p, c, u| p.membership_allows(c, u, perm("read_course_content")),
        can: &["read", "read_outcomes", "read_as_member"],
    },
    Rule::Given {
        when: |p, c, u| p.grants(c, u, "read_roster") && p.grants(c, u, "read_as_admin"),
        can: &["read_prior_roster"],
    },
    Rule::Given {
        when: |p, c, u| {
            p.grants(c, u, "manage_course_content_add")
                || (p.concluded(c) && p.grants(c, u, "read_as_admin"))
        },
        can: &["direct_share"],
    },
    Rule::Given {
        when: |p, c, u| {
            p.grants(p.account(c.account), u, "manage_courses_admin")
                || (p.grants(c, u, "manage")
                    && !p
                        .account(c.root_account)
                        .settings
                        .truthy("prevent_course_availability_editing_by_teachers"))
        },
        can: &["edit_course_availability"],
    },
    Rule::Given {
        when: |p, c, u| {
            p.grants(c, u, "manage")
                && (!p.nav_and_feature_permissions(c)
                    || p.grants(c, u, "manage_course_feature_options"))
        },
        can: &["manage_feature_flags"],
    },
    Rule::Given {
        when: |p, c, u| {
            p.grants(c, u, "update")
                && (!p.nav_and_feature_permissions(c) || p.grants(c, u, "manage_course_navigation"))
        },
        can: &["update_nav"],
    },
    Rule::Given {
        when: |p, c, u| {
            if p.nav_and_feature_permissions(c) {
                p.grants(c, u, "manage_course_details")
            } else {
                p.grants(c, u, "manage_course_content_edit")
            }
        },
        can: &["update_course_details"],
    },
];

impl Course {
    /// `unenrolled_user_can_read?`
    fn unenrolled_can_read(&self, user: Option<UserId>, setting: &str) -> bool {
        self.state == Available
            && (setting == "public" || (setting == "institution" && user.is_some()))
    }

    fn setting_bool(&self, key: &str, default: bool) -> bool {
        match self.settings.get(key) {
            Some(v) => !matches!(v, Yaml::Boolean(false)),
            None => default,
        }
    }

    fn course_visibility(&self) -> String {
        if let Some(v) = self
            .settings
            .word("overridden_course_visibility")
            .filter(|v| !v.is_empty())
        {
            v.to_string()
        } else if self.is_public {
            "public".into()
        } else if self.setting_bool("is_public_to_auth_users", false) {
            "institution".into()
        } else {
            "course".into()
        }
    }

    fn syllabus_visibility(&self) -> String {
        let to_auth_default = self.setting_bool("is_public_to_auth_users", false);
        if self.setting_bool("public_syllabus", self.is_public) {
            "public".into()
        } else if self.setting_bool("public_syllabus_to_auth", to_auth_default) {
            "institution".into()
        } else {
            "course".into()
        }
    }

    fn files_visibility(&self) -> String {
        match self.settings.word("files_visibility") {
            Some(v) => v.to_string(),
            None => self.course_visibility(),
        }
    }
}

impl<'a> Policy<'a> {
    /// `course.enrollments.for_user(user)`: the user's non-deleted enrollments.
    pub fn course_enrollments(
        &self,
        course: &Course,
        user: Option<UserId>,
    ) -> impl Iterator<Item = &'a Enrollment> {
        let course = course.id;
        self.facts
            .enrollments
            .iter()
            .filter(move |e| Some(e.user) == user && e.course == course && !e.deleted())
    }

    fn has_enrollment(
        &self,
        course: &Course,
        user: Option<UserId>,
        test: impl Fn(&Enrollment) -> bool,
    ) -> bool {
        self.course_enrollments(course, user).any(test)
    }

    /// `Enrollment#has_permission_to?`
    fn enrollment_allows(
        &self,
        course: &Course,
        e: &Enrollment,
        perm: &'static PermissionDef,
    ) -> bool {
        self.role_allows(PermContext::Course(course.id), perm, e.role, None)
    }

    fn content_admin_allows(
        &self,
        c: &Course,
        u: Option<UserId>,
        by_date: fn(&Enrollment) -> bool,
        perm_name: &str,
    ) -> bool {
        let perm = perm(perm_name);
        self.course_enrollments(c, u)
            .any(|e| e.kind.content_admin() && by_date(e) && self.enrollment_allows(c, e, perm))
    }

    /// `Course#active_enrollment_allows`
    fn active_enrollment_allows(
        &self,
        c: &Course,
        user: UserId,
        perm: &'static PermissionDef,
        allow_future: bool,
    ) -> bool {
        if c.state == Deleted {
            return false;
        }
        let unpublished = matches!(c.state, Created | Claimed);
        self.course_enrollments(c, Some(user)).any(|e| {
            e.active_or_pending_by_date()
                && (!unpublished || e.kind.admin() || e.kind == EnrollmentType::StudentView)
                && (allow_future || e.active_by_date())
                && self.enrollment_allows(c, e, perm)
        })
    }

    /// `Course#account_users_for`: active admin rows on the course's
    /// associated accounts and its root's chain.
    fn course_account_users(&self, c: &Course, user: UserId) -> Vec<&'a crate::facts::AccountUser> {
        let mut accounts: Vec<_> = self
            .facts
            .course_accounts
            .iter()
            .filter(|(id, _)| *id == c.id)
            .map(|(_, a)| *a)
            .collect();
        accounts.extend(self.chain_with_site_admin(c.root_account));
        accounts.retain(|a| self.account(*a).active);
        self.facts
            .account_users
            .iter()
            .filter(|au| au.active && au.user == user && accounts.contains(&au.account))
            .collect()
    }

    /// `Course#account_membership_allows(user, permission)`
    fn membership_allows(
        &self,
        c: &Course,
        user: impl Into<Option<UserId>>,
        perm: &'static PermissionDef,
    ) -> bool {
        let Some(user) = user.into() else {
            return false;
        };
        self.course_account_users(c, user)
            .iter()
            .any(|au| self.role_allows(PermContext::Course(c.id), perm, au.role, Some(au.account)))
    }

    fn restricts_grading_schemes(&self, c: &Course) -> bool {
        self.account(c.root_account)
            .settings
            .truthy("restrict_grading_scheme_editing_to_admins")
    }

    fn nav_and_feature_permissions(&self, c: &Course) -> bool {
        self.feature_enabled(
            self.root_of(c.account),
            "course_navigation_and_feature_options_permissions",
        )
    }

    /// `Course#concluded?`: completed, or past its end date.
    fn concluded(&self, c: &Course) -> bool {
        if c.state == Completed {
            return true;
        }
        let end = match c.conclude_at {
            Some(at) if c.restrict_to_dates => Some(at),
            _ => c
                .term
                .and_then(|t| self.facts.terms.get(&t))
                .and_then(|t| t.end_at),
        };
        end.is_some_and(|end| end < self.now())
    }
}
