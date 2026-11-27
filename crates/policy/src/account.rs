//! `Account#set_policy` (app/models/account.rb).

use crate::facts::{Account, AccountUser, CourseState, EnrollmentType};
use crate::ids::{AccountId, UserId};
use crate::registry::{self, PermissionDef};
use crate::rules::{Model, ObjKey, Rule, every_permission};
use crate::{PermContext, Policy};

impl Model for Account {
    fn rules() -> &'static [Rule<Account>] {
        RULES
    }
    fn key(&self) -> ObjKey {
        ObjKey::Account(self.id)
    }
    crate::model_rights!();
}

static RULES: &[Rule<Account>] = &[
    Rule::EachPermission {
        only: every_permission,
        when: |p, a, u, perm| admin_allows(p, a.id, u, perm),
    },
    Rule::Given {
        when: |p, a, u| u.is_some_and(|u| admin_allows(p, a.id, u, perm("manage_courses_add"))),
        can: &["create_courses"],
    },
    Rule::Given {
        when: |p, a, u| u.is_some_and(|u| !p.account_users_for(a.id, u).is_empty()),
        can: &[
            "read",
            "read_as_admin",
            "manage",
            "update",
            "delete",
            "read_outcomes",
            "read_terms",
            "read_files",
            "launch_external_tool",
        ],
    },
    Rule::Given {
        when: |p, a, u| {
            a.root.is_none() && u.is_some_and(|u| !p.all_account_users_for(a.id, u).is_empty())
        },
        can: &["read_terms"],
    },
    Rule::Given {
        when: |p, a, u| u.is_some_and(|u| p.can_create_courses(a.id, u)),
        can: &["create_courses"],
    },
    // allow teachers to view term dates
    Rule::Given {
        when: |p, a, u| {
            a.root.is_none()
                && a.id != p.site_admin()
                && u.is_some_and(|u| {
                    p.enrollments_of(u).any(|e| {
                        e.root_account == a.id
                            && !e.deleted()
                            && e.kind != EnrollmentType::StudentView
                            && e.kind.instructor()
                    })
                })
        },
        can: &["read_terms"],
    },
    Rule::Given {
        when: |p, a, u| a.id == p.site_admin() && u.is_some(),
        can: &["read_global_outcomes"],
    },
    Rule::Given {
        when: |p, a, u| u.is_some_and(|u| p.associated_with(u, a.id)),
        can: &["read_outcomes", "launch_external_tool"],
    },
    // an admin enrollment in one of the account's courses
    Rule::Given {
        when: |p, a, u| {
            a.id != p.site_admin()
                && u.is_some_and(|u| {
                    p.enrollments_of(u).any(|e| {
                        let c = &p.facts.courses[&e.course];
                        c.account == a.id && e.kind.admin() && !e.deleted() && {
                            matches!(c.state, CourseState::Created | CourseState::Claimed)
                                || (e.workflow_state == "active"
                                    && c.state == CourseState::Available)
                        }
                    })
                })
        },
        can: &["read", "read_files"],
    },
    Rule::Given {
        when: |p, a, u| {
            a.root.is_none()
                && p.grants(a, u, "read_roster")
                && (p.grants(a, u, "view_notifications")
                    || p.grants(p.account(p.site_admin()), u, "read_messages"))
        },
        can: &["view_bounced_emails"],
    },
    Rule::Given {
        when: |p, a, u| {
            u.is_some_and(|u| p.associated_with(u, a.id) || p.grants(a, Some(u), "read"))
                && (a.calendar_visible || p.grants(a, u, "manage_account_calendar_visibility"))
        },
        can: &["view_account_calendar_details"],
    },
    Rule::Given {
        when: |p, a, u| p.limited_access_for(a, u),
        can: &["make_submission_comments"],
    },
    Rule::Given {
        when: |p, a, u| p.grants(a, u, "manage_grades"),
        can: &["manage_grading_schemes"],
    },
];

pub(crate) fn perm(name: &str) -> &'static PermissionDef {
    registry::get(name).unwrap_or_else(|| panic!("{name} is not in the permission registry"))
}

fn admin_allows(
    p: &Policy<'_>,
    account: AccountId,
    user: UserId,
    perm: &'static PermissionDef,
) -> bool {
    p.account_users_for(account, user).iter().any(|au| {
        p.role_allows(
            PermContext::Account(account),
            perm,
            au.role,
            Some(au.account),
        )
    })
}

impl<'a> Policy<'a> {
    /// `Account#account_users_for`: the user's active admin rows on the
    /// account's active chain, site admin included.
    pub fn account_users_for(&self, account: AccountId, user: UserId) -> Vec<&'a AccountUser> {
        let chain: Vec<AccountId> = self
            .chain_with_site_admin(account)
            .into_iter()
            .filter(|a| self.account(*a).active)
            .collect();
        self.facts
            .account_users
            .iter()
            .filter(|au| au.active && au.user == user && chain.contains(&au.account))
            .collect()
    }

    /// `Account#all_account_users_for` (root accounts): active admin rows on
    /// any account under the root's chain.
    pub fn all_account_users_for(&self, root: AccountId, user: UserId) -> Vec<&'a AccountUser> {
        let chain = self.chain_with_site_admin(root);
        self.facts
            .account_users
            .iter()
            .filter(|au| {
                au.active && au.user == user && {
                    let raw_root = self.account(au.account).root.unwrap_or(AccountId(0));
                    chain.contains(&au.account) || chain.contains(&raw_root)
                }
            })
            .collect()
    }

    pub fn associated_with(&self, user: UserId, account: AccountId) -> bool {
        self.facts
            .user_accounts
            .iter()
            .any(|&(u, a, _)| u == user && a == account)
    }

    /// `User#active_k5_enrollments?`: user has a current (`active`/`completed`)
    /// `active_by_date` enrollment in a course whose account has `enable_as_k5_account`.
    pub fn active_k5_enrollments(&self, user: UserId) -> bool {
        self.enrollments_of(user).any(|e| {
            matches!(e.workflow_state.as_str(), "active" | "completed")
                && e.active_by_date()
                && self.facts.courses.get(&e.course).is_some_and(|c| {
                    self.inherited_setting(c.account, "enable_as_k5_account", false)
                        .0
                })
        })
    }

    /// `User#create_courses_right(account).present?`
    fn can_create_courses(&self, account: AccountId, user: UserId) -> bool {
        if admin_allows(self, account, user, perm("manage_courses_add")) {
            return true;
        }
        let root_id = self.root_of(account);
        if self.fake_student(user) || root_id == self.site_admin() {
            return false;
        }
        let root = &self.account(root_id).settings;
        // `manually_created_courses_account`: an active direct child of the root
        let mcc = root
            .int("manually_created_courses_account_id")
            .map(AccountId)
            .filter(|id| {
                self.facts
                    .accounts
                    .get(id)
                    .is_some_and(|a| a.active && a.parent == Some(root_id))
            });
        let in_root = |e: &&crate::facts::Enrollment| {
            e.root_account == root_id && !e.deleted() && e.kind != EnrollmentType::StudentView
        };
        let scope: Vec<_> = self.enrollments_of(user).filter(in_root).collect();
        let here =
            |e: &&&crate::facts::Enrollment| self.facts.courses[&e.course].account == account;
        let at_mcc = Some(account) == mcc;
        let has_active_k5 = self.active_k5_enrollments(user);
        let check = |setting: &str, anywhere: &str, kinds: &[EnrollmentType]| {
            let of_kind: Vec<_> = scope.iter().filter(|e| kinds.contains(&e.kind)).collect();
            root.truthy(setting)
                && ((of_kind.iter().any(here) && (root.not_false(anywhere) || has_active_k5))
                    || (!of_kind.is_empty() && at_mcc))
        };
        check(
            "teachers_can_create_courses",
            "teachers_can_create_courses_anywhere",
            &[EnrollmentType::Teacher, EnrollmentType::Designer],
        ) || check(
            "students_can_create_courses",
            "students_can_create_courses_anywhere",
            &[EnrollmentType::Student, EnrollmentType::Observer],
        ) || (root.truthy("no_enrollments_can_create_courses") && scope.is_empty() && at_mcc)
    }

    /// `Account#limited_access_for_user?`
    fn limited_access_for(&self, account: &Account, user: Option<UserId>) -> bool {
        self.feature_enabled(
            self.root_of(account.id),
            "allow_limited_access_for_students",
        ) && account
            .settings
            .truthy("enable_limited_access_for_students")
            && user.is_some_and(|u| {
                account.active
                    && self.enrollments_of(u).any(|e| {
                        e.kind == EnrollmentType::Student
                            && !e.deleted()
                            && self.facts.courses[&e.course].account == account.id
                    })
            })
    }
}
