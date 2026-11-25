//! Canvas permissions as data: the RoleOverride registry and resolver
//! (`registry`, `overrides`), plus per-model `set_policy` rule tables
//! (`account`, `course`, `user`, `pseudonym`). See rust/docs/policy.md.
//!
//! One `Policy` lives for one request. It memoizes answers in itself and
//! nowhere else, so a harness reset takes effect on the next request.

use std::cell::RefCell;
use std::collections::HashMap;

use chrono::NaiveDateTime;

pub mod facts;
pub mod enrollment_facts;
pub mod files_facts;
pub mod ids;
pub mod load;
mod overrides;
pub mod registry;
mod rules;

mod account;
mod course;
mod pseudonym;
mod user;
pub mod coursework_facts;
pub mod outcomes_rubrics_facts;
mod assignment;
mod submission;
mod discussion_topic;
mod discussion_entry;
mod enrollment;
mod course_section;
mod group;
mod group_membership;
mod folder;
mod attachment;
mod learning_outcome;
mod rubric;
mod rubric_association;
mod live_assessment;
pub mod wiki_page;
pub mod module_lock;
pub mod modules_facts;
mod context_module;
mod content_tag;

pub use overrides::{Applies, PermContext};
pub use rules::{Model, ObjKey, Rule};

use facts::{Facts, Mfa};
use ids::{AccountId, RoleId, UserId};
use registry::PermissionDef;

/// Feature flag answers, supplied by the caller (crate `flags` in the server,
/// recorded Rails answers in the differential test).
pub trait Features {
    /// `account.feature_enabled?(flag)`
    fn enabled(&self, account: AccountId, flag: &str) -> bool;
    /// `account.feature_allowed?(flag)`
    fn allowed(&self, account: AccountId, flag: &str) -> bool;
    /// `Feature.exists?(flag)`
    fn exists(&self, flag: &str) -> bool;
}

type AnswerKey = (ObjKey, Option<UserId>, &'static str);
type PermKey = (PermContext, RoleId, &'static str, Option<AccountId>);

pub struct Policy<'a> {
    pub facts: &'a Facts,
    features: &'a dyn Features,
    now: NaiveDateTime,
    answers: RefCell<HashMap<AnswerKey, bool>>,
    enabled: RefCell<HashMap<PermKey, Applies>>,
}

impl<'a> Policy<'a> {
    /// `now` is UTC, compared with the naive UTC timestamps Canvas stores.
    pub fn new(facts: &'a Facts, features: &'a dyn Features, now: NaiveDateTime) -> Policy<'a> {
        Policy {
            facts,
            features,
            now,
            answers: RefCell::default(),
            enabled: RefCell::default(),
        }
    }

    /// `obj.grants_right?(user, right)`, without a session.
    pub fn grants<M: Model>(&self, obj: &M, user: Option<UserId>, right: &str) -> bool {
        let Some(right) = M::right(right) else {
            // Ruby answers false; in tests a miss is a typo in a rule table.
            debug_assert!(
                false,
                "no {} rule names {right}",
                std::any::type_name::<M>()
            );
            return false;
        };
        let key = (obj.key(), user, right);
        if let Some(&hit) = self.answers.borrow().get(&key) {
            return hit;
        }
        let granted = M::rules()
            .iter()
            .any(|rule| rule.grants(self, obj, user, right));
        self.answers.borrow_mut().insert(key, granted);
        granted
    }

    /// `obj.check_policy(user)`: every right `grants` allows, sorted.
    pub fn check_policy<M: Model>(&self, obj: &M, user: Option<UserId>) -> Vec<&'static str> {
        M::rights()
            .iter()
            .copied()
            .filter(|r| self.grants(obj, user, r))
            .collect()
    }

    /// `RoleOverride.enabled_for?(context, permission, role, role_context)`.
    pub fn enabled_for(
        &self,
        context: PermContext,
        perm: &'static PermissionDef,
        role: RoleId,
        role_context: Option<AccountId>,
    ) -> Applies {
        let key = (context, role, perm.name, role_context);
        if let Some(&hit) = self.enabled.borrow().get(&key) {
            return hit;
        }
        let applies = overrides::enabled_for(self, context, perm, role, role_context);
        self.enabled.borrow_mut().insert(key, applies);
        applies
    }

    /// `has_permission_to?` / `permission_check(...).success?`: enabled for self.
    pub fn role_allows(
        &self,
        context: PermContext,
        perm: &'static PermissionDef,
        role: RoleId,
        role_context: Option<AccountId>,
    ) -> bool {
        self.enabled_for(context, perm, role, role_context).self_
    }

    pub fn now(&self) -> NaiveDateTime {
        self.now
    }

    pub fn account(&self, id: AccountId) -> &'a facts::Account {
        self.facts
            .accounts
            .get(&id)
            .unwrap_or_else(|| panic!("account {id:?} not loaded"))
    }

    pub fn is_root(&self, id: AccountId) -> bool {
        self.account(id).root.is_none()
    }

    /// `Account.account_chain(id)`: the account, its parents, and its root.
    pub fn chain(&self, id: AccountId) -> Vec<AccountId> {
        let mut chain = vec![id];
        while let Some(parent) = self.account(*chain.last().unwrap()).parent {
            chain.push(parent);
        }
        chain
    }

    /// `account_chain(include_site_admin: true)`.
    pub fn chain_with_site_admin(&self, id: AccountId) -> Vec<AccountId> {
        let mut chain = self.chain(id);
        if *chain.last().unwrap() != self.facts.site_admin {
            chain.push(self.facts.site_admin);
        }
        chain
    }

    // The vocabulary `account_allows` procs use (see registry/table.rs).

    pub fn site_admin(&self) -> AccountId {
        self.facts.site_admin
    }

    pub fn root_of(&self, id: AccountId) -> AccountId {
        self.account(id).root.unwrap_or(id)
    }

    pub fn feature_enabled(&self, account: AccountId, flag: &str) -> bool {
        self.features.enabled(account, flag)
    }

    pub fn feature_allowed(&self, account: AccountId, flag: &str) -> bool {
        self.features.allowed(account, flag)
    }

    pub fn feature_exists(&self, flag: &str) -> bool {
        self.features.exists(flag)
    }

    /// Ruby truthiness of `account.settings[key]`.
    pub fn setting(&self, account: AccountId, key: &str) -> bool {
        self.account(account).settings.truthy(key)
    }

    /// `Account#mfa_settings`.
    pub fn mfa_settings(&self, account: AccountId) -> Mfa {
        match self.account(account).settings.word("mfa_settings") {
            Some("optional") => Mfa::Optional,
            Some("required_for_admins") => Mfa::RequiredForAdmins,
            Some("required") => Mfa::Required,
            _ => Mfa::Disabled,
        }
    }

    /// `calculate_inherited_setting`: walk from the root down; a locked
    /// value stops the walk, otherwise the nearest explicit value wins.
    pub fn inherited_setting(&self, account: AccountId, key: &str, default: bool) -> (bool, bool) {
        let mut found = (default, false);
        for id in self.chain(account).into_iter().rev() {
            if let Some((value, locked)) = self.account(id).settings.inheritable(key) {
                if locked {
                    return (value, locked);
                }
                found = (value, locked);
            }
        }
        found
    }

    /// `Account#horizon_account?`
    pub fn horizon_account(&self, account: AccountId) -> bool {
        self.inherited_setting(account, "horizon_account", false).0
            && self.feature_enabled(account, "horizon_course_setting")
    }

    /// `Account#allow_assign_to_differentiation_tags_unlocked?`
    pub fn differentiation_tags_unlocked(&self, account: AccountId) -> bool {
        let (value, locked) =
            self.inherited_setting(account, "allow_assign_to_differentiation_tags", false);
        value || !locked
    }
}
