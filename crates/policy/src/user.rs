//! `User#set_policy` (app/models/user.rb).

use crate::facts::{AccountUser, CourseState, DateState, Enrollment, EnrollmentType, Mfa, Pseudonym, User};
use crate::ids::{AccountId, UserId};
use crate::registry::{AccountOnly, PERMISSIONS};
use crate::rules::{Model, ObjKey, Rule};
use crate::{Applies, PermContext, Policy};

impl Model for User {
    fn rules() -> &'static [Rule<User>] {
        RULES
    }
    fn key(&self) -> ObjKey {
        ObjKey::User(self.id)
    }
    crate::model_rights!();
}

/// `check_courses_right?` over `enrollments.current_and_concluded`.
fn courses_right(p: &Policy<'_>, t: &User, u: Option<UserId>, right: &str) -> bool {
    p.courses_right(t, u, right, current_or_concluded)
}

fn accounts_right(p: &Policy<'_>, t: &User, u: Option<UserId>, right: &str) -> bool {
    u.is_some_and(|u| p.check_accounts(t, |a| p.grants(p.account(a), Some(u), right)))
}

// `trusted_account` is a transient attribute, nil on every loaded user, so its
// rule (`can :read`) never holds and is left out.
static RULES: &[Rule<User>] = &[
    Rule::Given {
        when: |_, t, u| u == Some(t.id),
        can: &[
            "read",
            "read_grades",
            "read_profile",
            "read_files",
            "read_as_admin",
            "manage",
            "manage_course_content_add",
            "manage_course_content_edit",
            "manage_course_content_delete",
            "manage_files_add",
            "manage_files_edit",
            "manage_files_delete",
            "manage_calendar",
            "send_messages",
            "update_avatar",
            "update_profile",
            "view_feature_flags",
            "manage_feature_flags",
            "api_show_user",
            "read_email_addresses",
            "view_user_logins",
            "view_user_generated_access_tokens",
            "generate_observer_pairing_code",
            "update_speed_grader_settings",
            "read_observer_alerts",
        ],
    },
    Rule::Given {
        when: |p, t, u| u == Some(t.id) && p.can_edit_name(t.id),
        can: &["rename"],
    },
    Rule::Given {
        when: |_, t, u| u == Some(t.id),
        can: &["change_pronoun"],
    },
    Rule::Given {
        when: |p, t, u| {
            u.is_some_and(|u| {
                p.current_courses(t.id, current).any(|c| {
                    p.course_enrollments(c, Some(u))
                        .any(|e| e.active_by_date() && e.kind.instructor())
                })
            })
        },
        can: &["read_profile"],
    },
    Rule::Given {
        when: |p, t, u| courses_right(p, t, u, "read_reports"),
        can: &["read_profile", "remove_avatar", "read_reports"],
    },
    Rule::Given {
        when: |p, t, u| courses_right(p, t, u, "read_email_addresses"),
        can: &["read_email_addresses"],
    },
    Rule::Given {
        when: |p, t, u| courses_right(p, t, u, "read_sis"),
        can: &["read_sis"],
    },
    Rule::Given {
        when: |p, t, u| courses_right(p, t, u, "manage_sis"),
        can: &["manage_sis"],
    },
    Rule::Given {
        when: |p, t, u| {
            p.courses_right(t, u, "generate_observer_pairing_code", |e, c| {
                !e.deleted() && c.state != CourseState::Deleted
            })
        },
        can: &["generate_observer_pairing_code"],
    },
    Rule::Given {
        when: |p, t, u| accounts_right(p, t, u, "view_statistics"),
        can: &["view_statistics"],
    },
    Rule::Given {
        when: |p, t, u| accounts_right(p, t, u, "manage_students"),
        can: &["read_profile", "read_reports", "read_grades"],
    },
    Rule::Given {
        when: |p, t, u| accounts_right(p, t, u, "manage_user_logins"),
        can: &[
            "read",
            "read_reports",
            "read_profile",
            "api_show_user",
            "terminate_sessions",
            "read_files",
        ],
    },
    Rule::Given {
        when: |p, t, u| accounts_right(p, t, u, "read_roster"),
        can: &["read_full_profile", "api_show_user"],
    },
    Rule::Given {
        when: |p, t, u| accounts_right(p, t, u, "view_all_grades"),
        can: &["read_grades"],
    },
    Rule::Given {
        when: |p, t, u| accounts_right(p, t, u, "view_user_logins"),
        can: &["view_user_logins"],
    },
    Rule::Given {
        when: |p, t, u| accounts_right(p, t, u, "view_user_generated_access_tokens"),
        can: &["view_user_generated_access_tokens"],
    },
    Rule::Given {
        when: |p, t, u| accounts_right(p, t, u, "read_email_addresses"),
        can: &["read_email_addresses"],
    },
    Rule::Given {
        when: |p, t, u| {
            accounts_right(p, t, u, "manage_user_logins")
                && p.adminable_roots(t.id)
                    .into_iter()
                    .all(|a| p.has_subset_of_account_permissions(t.id, u, a))
        },
        can: &[
            "manage_user_details",
            "rename",
            "update_avatar",
            "remove_avatar",
            "manage_feature_flags",
            "view_feature_flags",
            "update_profile",
        ],
    },
    Rule::Given {
        when: |p, t, u| p.default_shard_pseudonyms_of(t.id).any(|ps| p.grants(ps, u, "update")),
        can: &["merge"],
    },
    Rule::Given {
        when: |p, t, u| {
            (u == Some(t.id) && p.user_mfa(t.id) != Mfa::Required)
                || p.grants(p.account(p.site_admin()), u, "reset_any_mfa")
                || (u != Some(t.id)
                    && p.default_shard_pseudonyms_of(t.id).all(|ps| {
                        p.grants(ps, u, "update")
                            || p.mfa_settings(ps.account) == Mfa::Disabled
                            || p.grants(p.account(ps.account), u, "reset_any_mfa")
                    }))
        },
        can: &["reset_mfa"],
    },
    Rule::Given {
        when: |p, t, u| u.is_some_and(|u| p.facts.observation_links.contains(&(u, t.id))),
        can: &["read", "read_as_parent", "read_files"],
    },
    Rule::Given {
        when: |p, t, u| accounts_right(p, t, u, "moderate_user_content"),
        can: &["moderate_user_content"],
    },
];

const ADMIN_OR_VIEW: [EnrollmentType; 4] = [
    EnrollmentType::Teacher,
    EnrollmentType::Ta,
    EnrollmentType::Designer,
    EnrollmentType::StudentView,
];

/// `enrollments.current` (QueryBuilder `:active`, strict checks).
fn current(e: &Enrollment, c: &crate::facts::Course) -> bool {
    e.workflow_state == "active"
        && (c.state == CourseState::Available
            || (matches!(c.state, CourseState::Created | CourseState::Claimed)
                && ADMIN_OR_VIEW.contains(&e.kind)))
}

/// `enrollments.current_and_concluded`
fn current_or_concluded(e: &Enrollment, c: &crate::facts::Course) -> bool {
    current(e, c) || e.workflow_state == "completed"
}

impl<'a> Policy<'a> {
    /// Every enrollment of the user, deleted ones included (`all_enrollments`).
    pub fn enrollments_of(&self, user: UserId) -> impl Iterator<Item = &'a Enrollment> {
        self.facts
            .enrollments
            .iter()
            .filter(move |e| e.user == user)
    }

    /// `User#fake_student?`
    pub fn fake_student(&self, user: UserId) -> bool {
        self.facts
            .users
            .get(&user)
            .is_some_and(|u| u.fake_student_pref)
            && self
                .enrollments_of(user)
                .any(|e| e.kind == EnrollmentType::StudentView)
    }

    /// `courses_for_enrollments(scope)`: the non-deleted courses the user has
    /// an enrollment in that `scope` keeps.
    fn current_courses(
        &self,
        user: UserId,
        scope: fn(&Enrollment, &crate::facts::Course) -> bool,
    ) -> impl Iterator<Item = &'a crate::facts::Course> {
        let mut ids: Vec<_> = self
            .enrollments_of(user)
            .filter(|e| {
                let c = &self.facts.courses[&e.course];
                c.state != CourseState::Deleted && scope(e, c)
            })
            .map(|e| e.course)
            .collect();
        ids.sort();
        ids.dedup();
        ids.into_iter().map(|id| &self.facts.courses[&id])
    }

    /// `User#check_courses_right?`
    fn courses_right(
        &self,
        target: &User,
        user: Option<UserId>,
        right: &str,
        scope: fn(&Enrollment, &crate::facts::Course) -> bool,
    ) -> bool {
        user.is_some()
            && self
                .current_courses(target.id, scope)
                .any(|c| self.grants(c, user, right))
    }

    /// `User#check_accounts`: try `test` on the user's associated accounts,
    /// else the active user they were merged into, else their login
    /// accounts, else `User#account`. Whether the user has associations is
    /// read on their home shard; the search itself runs `.shard(shard)` over
    /// `associated_shards`, which is only the default shard in OSS.
    pub fn check_accounts(&self, target: &User, test: impl Fn(AccountId) -> bool) -> bool {
        if self.fake_student(target.id) {
            return test(self.home_account(target.id));
        }
        let associated = self.facts.user_accounts.iter().any(|(u, _, _)| *u == target.id);
        if !associated
            && let Some(merged) = target.active_merged_into.and_then(|m| self.facts.users.get(&m))
            && merged.id != target.id
        {
            return self.check_accounts(merged, test);
        }
        let search: Vec<AccountId> = if associated {
            self.facts
                .default_shard_user_accounts
                .iter()
                .filter(|(u, _)| *u == target.id)
                .map(|&(_, a)| a)
                .collect()
        } else {
            self.default_shard_pseudonyms_of(target.id).map(|p| p.account).collect()
        };
        if search.is_empty() {
            return !target.deleted && test(self.home_account(target.id));
        }
        search.into_iter().any(test)
    }

    /// `user.pseudonyms`: the logins on the user's home shard, deleted ones
    /// included, in position order.
    pub fn pseudonyms_of(&self, user: UserId) -> impl Iterator<Item = &'a Pseudonym> {
        let shard = user.0.div_euclid(crate::load::IDS_PER_SHARD);
        self.facts
            .pseudonyms
            .iter()
            .filter(move |p| p.user == user && p.id.div_euclid(crate::load::IDS_PER_SHARD) == shard)
    }

    /// `user.pseudonyms.shard(user)`: the logins on the default shard, the
    /// only one of `associated_shards` in OSS.
    pub fn default_shard_pseudonyms_of(&self, user: UserId) -> impl Iterator<Item = &'a Pseudonym> {
        self.facts
            .pseudonyms
            .iter()
            .filter(move |p| p.user == user && (0..crate::load::IDS_PER_SHARD).contains(&p.id))
    }

    /// `User#account`: the first active login's account, else Account.default.
    fn home_account(&self, user: UserId) -> AccountId {
        self.pseudonyms_of(user)
            .find(|p| p.active)
            .map_or(self.facts.default_account, |p| p.account)
    }

    /// `User#user_can_edit_name?`
    fn can_edit_name(&self, user: UserId) -> bool {
        let mut accounts = self
            .pseudonyms_of(user)
            .filter(|p| p.active)
            .map(|p| p.account)
            .peekable();
        accounts.peek().is_none()
            || accounts.any(|a| self.account(a).settings.not_false("users_can_edit_name"))
    }

    /// `adminable_accounts.select(&:root_account?)`
    fn adminable_roots(&self, user: UserId) -> Vec<AccountId> {
        let mut ids: Vec<_> = self
            .facts
            .account_users
            .iter()
            .filter(|au| au.active && au.user == user)
            .map(|au| au.account)
            .filter(|a| self.account(*a).active && self.is_root(*a))
            .collect();
        ids.sort();
        ids.dedup();
        ids
    }

    /// `User#has_subset_of_account_permissions?(user, account)`
    pub fn has_subset_of_account_permissions(
        &self,
        target: UserId,
        user: Option<UserId>,
        account: AccountId,
    ) -> bool {
        self.has_subset_of_account_permissions_opts(target, user, account, false)
    }

    /// `User#has_subset_of_account_permissions?(user, account, exclude_non_masquerading_permissions: true)`
    pub fn has_subset_of_account_permissions_for_masquerade(
        &self,
        target: UserId,
        user: Option<UserId>,
        account: AccountId,
    ) -> bool {
        self.has_subset_of_account_permissions_opts(target, user, account, true)
    }

    fn has_subset_of_account_permissions_opts(
        &self,
        target: UserId,
        user: Option<UserId>,
        account: AccountId,
        exclude_non_masquerading_permissions: bool,
    ) -> bool {
        if user == Some(target) {
            return true;
        }
        if !self.is_root(account) {
            return false;
        }
        self.all_account_users_for(account, target)
            .iter()
            .all(|au| self.is_subset_of(au, user, exclude_non_masquerading_permissions))
    }

    /// `User#includes_subset_of_course_admin_permissions?(user, account)`
    pub fn includes_subset_of_course_admin_permissions(
        &self,
        target: UserId,
        user: Option<UserId>,
        account: AccountId,
    ) -> bool {
        if user == Some(target) {
            return true;
        }
        if !self.is_root(account) {
            return false;
        }
        let mut seen_roles = Vec::new();
        let mut admin_enrollments: Vec<&Enrollment> = Vec::new();
        for e in self.enrollments_of(target) {
            if e.kind.admin()
                && e.date_state == DateState::Active
                && !seen_roles.contains(&e.role)
            {
                seen_roles.push(e.role);
                admin_enrollments.push(e);
            }
        }
        if admin_enrollments.is_empty() {
            return true;
        }
        let theirs: Vec<&AccountUser> =
            user.map_or_else(Vec::new, |u| self.account_users_for(account, u));
        PERMISSIONS.iter().all(|perm| {
            let sought = admin_enrollments.iter().any(|e| {
                self.enabled_for(PermContext::Course(e.course), perm, e.role, None)
                    .self_
            });
            if !sought {
                return true;
            }
            theirs.iter().any(|t| {
                self.enabled_for(PermContext::Account(account), perm, t.role, Some(t.account))
                    != Applies::NONE
            })
        })
    }

    /// `AccountUser#is_subset_of?(user)`: `user` holds every permission this
    /// admin row has on its account.
    fn is_subset_of(
        &self,
        au: &AccountUser,
        user: Option<UserId>,
        exclude_non_masquerading_permissions: bool,
    ) -> bool {
        let account = au.account;
        let theirs: Vec<&AccountUser> =
            user.map_or_else(Vec::new, |u| self.account_users_for(account, u));
        self.manageable_permissions(account)
            .filter(|perm| !exclude_non_masquerading_permissions || !perm.not_for_masquerading)
            .all(|perm| {
                let needed =
                    self.enabled_for(PermContext::Account(account), perm, au.role, Some(account));
                if needed == Applies::NONE {
                    return true;
                }
                let held = theirs.iter().fold(Applies::NONE, |acc, t| {
                    let a = self.enabled_for(
                        PermContext::Account(account),
                        perm,
                        t.role,
                        Some(t.account),
                    );
                    Applies {
                        self_: acc.self_ || a.self_,
                        descendants: acc.descendants || a.descendants,
                    }
                });
                (!needed.self_ || held.self_) && (!needed.descendants || held.descendants)
            })
    }

    /// `RoleOverride.manageable_permissions(account)`
    fn manageable_permissions(
        &self,
        account: AccountId,
    ) -> impl Iterator<Item = &'static crate::registry::PermissionDef> {
        PERMISSIONS
            .iter()
            .filter(move |perm| match perm.account_only {
                Some(AccountOnly::SiteAdmin) if account != self.site_admin() => false,
                Some(AccountOnly::Root) if !self.is_root(account) => false,
                _ => {
                    perm.account_allows.is_none_or(|f| f(self, account))
                        && perm
                            .enabled_for_plugin
                            .is_none_or(|name| self.facts.enabled_plugins.iter().any(|p| p == name))
                }
            })
    }

    /// `User#mfa_settings` with no pseudonym hint.
    fn user_mfa(&self, user: UserId) -> Mfa {
        let mut roots: Vec<AccountId> = self
            .pseudonyms_of(user)
            .filter(|p| p.active)
            .map(|p| p.account)
            .filter(|a| self.account(*a).active && self.is_root(*a))
            .collect();
        roots.sort();
        roots.dedup();
        let mut result = None;
        for root in roots {
            let level = match self.mfa_settings(root) {
                Mfa::Disabled => 0,
                Mfa::Optional => 1,
                Mfa::RequiredForAdmins if self.all_account_users_for(root, user).is_empty() => 1,
                Mfa::RequiredForAdmins | Mfa::Required => return Mfa::Required,
            };
            result = result.max(Some(level));
        }
        if result == Some(1) {
            Mfa::Optional
        } else {
            Mfa::Disabled
        }
    }
}
