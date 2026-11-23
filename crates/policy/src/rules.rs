//! The shape of a `set_policy` block: an ordered list of rules, each a
//! predicate plus the rights it grants. A right is granted when any rule that
//! lists it holds, as with `given`/`can`.

use std::collections::BTreeSet;

use crate::Policy;
use crate::ids::{AccountId, CourseId, UserId};
use crate::registry::{self, PERMISSIONS, PermissionDef};

/// The object half of a memo key.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ObjKey {
    Account(AccountId),
    Course(CourseId),
    User(UserId),
    Pseudonym(i64),
    Assignment(i64),
    Submission(i64),
    DiscussionTopic(i64),
    DiscussionEntry(i64),
    Enrollment(i64),
    CourseSection(i64),
    Group(i64),
    GroupMembership(i64),
    Folder(i64),
    Attachment(i64),
    LearningOutcome(i64),
    Rubric(i64),
    RubricAssociation(i64),
    LiveAssessment(i64),
    LiveAssessmentResult(i64),
    Wiki(i64),
    WikiPage(i64),
    ContextModule(i64),
    ContentTag(i64),
}

pub type When<M> = fn(&Policy<'_>, &M, Option<UserId>) -> bool;
pub type WhenPermission<M> = fn(&Policy<'_>, &M, UserId, &'static PermissionDef) -> bool;

pub enum Rule<M: 'static> {
    /// `given { |user| ... }; can *rights`
    Given {
        when: When<M>,
        can: &'static [&'static str],
    },
    /// `RoleOverride.permissions.each { |p| given { ... }; can p }`, for the
    /// registry permissions `only` keeps. Never holds without a user.
    EachPermission {
        only: fn(&PermissionDef) -> bool,
        when: WhenPermission<M>,
    },
}

impl<M: Model> Rule<M> {
    pub(crate) fn grants(
        &self,
        p: &Policy<'_>,
        obj: &M,
        user: Option<UserId>,
        right: &str,
    ) -> bool {
        match self {
            Rule::Given { when, can } => can.contains(&right) && when(p, obj, user),
            Rule::EachPermission { only, when } => match (registry::get(right), user) {
                (Some(perm), Some(user)) => only(perm) && when(p, obj, user, perm),
                _ => false,
            },
        }
    }

    fn rights(&self) -> Vec<&'static str> {
        match self {
            Rule::Given { can, .. } => can.to_vec(),
            Rule::EachPermission { only, .. } => PERMISSIONS
                .iter()
                .filter(|p| only(p))
                .map(|p| p.name)
                .collect(),
        }
    }
}

pub fn every_permission(_: &PermissionDef) -> bool {
    true
}

/// A model with a `set_policy` block. Implement it on the model's row type
/// with a static rule table; see rust/docs/policy.md.
pub trait Model: Sized + 'static {
    fn rules() -> &'static [Rule<Self>];
    fn key(&self) -> ObjKey;
    /// Every right the rules name (`policy.available_rights`), sorted. Each
    /// model caches this in a `OnceLock` via `rights_of`.
    fn rights() -> &'static [&'static str];

    /// The interned name of `right`, or `None` if no rule names it.
    fn right(right: &str) -> Option<&'static str> {
        Self::rights()
            .binary_search(&right)
            .ok()
            .map(|i| Self::rights()[i])
    }
}

pub fn rights_of<M: Model>(rules: &'static [Rule<M>]) -> Vec<&'static str> {
    let set: BTreeSet<&'static str> = rules.iter().flat_map(Rule::rights).collect();
    set.into_iter().collect()
}

/// Implements `Model::rights` with a per-model `OnceLock`.
#[macro_export]
macro_rules! model_rights {
    () => {
        fn rights() -> &'static [&'static str] {
            static RIGHTS: std::sync::OnceLock<Vec<&'static str>> = std::sync::OnceLock::new();
            RIGHTS.get_or_init(|| $crate::rules::rights_of(Self::rules()))
        }
    };
}
