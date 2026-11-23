//! The RoleOverride permission registry (`Permissions.retrieve`) as data.
//! `table.rs` is generated from `config/initializers/permissions_registry.rb`
//! by `rust/scripts/policy/gen-registry.sh`; this file holds its types.

use std::collections::HashMap;
use std::sync::OnceLock;

use crate::Policy;
use crate::ids::AccountId;

mod table;
pub use table::{GROUPS, PERMISSIONS};

/// `Role#base_role_type`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum BaseRole {
    AccountAdmin,
    AccountMembership,
    StudentEnrollment,
    TeacherEnrollment,
    TaEnrollment,
    DesignerEnrollment,
    ObserverEnrollment,
    NoPermissions,
}

impl BaseRole {
    pub fn parse(s: &str) -> Option<BaseRole> {
        Some(match s {
            "AccountAdmin" => BaseRole::AccountAdmin,
            "AccountMembership" => BaseRole::AccountMembership,
            "StudentEnrollment" => BaseRole::StudentEnrollment,
            "TeacherEnrollment" => BaseRole::TeacherEnrollment,
            "TaEnrollment" => BaseRole::TaEnrollment,
            "DesignerEnrollment" => BaseRole::DesignerEnrollment,
            "ObserverEnrollment" => BaseRole::ObserverEnrollment,
            "NoPermissions" => BaseRole::NoPermissions,
            _ => return None,
        })
    }

    pub fn is_account_role(self) -> bool {
        matches!(self, BaseRole::AccountAdmin | BaseRole::AccountMembership)
    }
}

/// A set of base role types, as in `true_for` and `available_to`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Roles(u8);

impl Roles {
    pub const NONE: Roles = Roles(0);
    pub const ACCOUNT_ADMIN: Roles = Roles(1 << 0);
    pub const ACCOUNT_MEMBERSHIP: Roles = Roles(1 << 1);
    pub const STUDENT_ENROLLMENT: Roles = Roles(1 << 2);
    pub const TEACHER_ENROLLMENT: Roles = Roles(1 << 3);
    pub const TA_ENROLLMENT: Roles = Roles(1 << 4);
    pub const DESIGNER_ENROLLMENT: Roles = Roles(1 << 5);
    pub const OBSERVER_ENROLLMENT: Roles = Roles(1 << 6);

    pub const fn or(self, other: Roles) -> Roles {
        Roles(self.0 | other.0)
    }

    pub fn contains(self, role: BaseRole) -> bool {
        let bit = match role {
            BaseRole::AccountAdmin => Roles::ACCOUNT_ADMIN,
            BaseRole::AccountMembership => Roles::ACCOUNT_MEMBERSHIP,
            BaseRole::StudentEnrollment => Roles::STUDENT_ENROLLMENT,
            BaseRole::TeacherEnrollment => Roles::TEACHER_ENROLLMENT,
            BaseRole::TaEnrollment => Roles::TA_ENROLLMENT,
            BaseRole::DesignerEnrollment => Roles::DESIGNER_ENROLLMENT,
            BaseRole::ObserverEnrollment => Roles::OBSERVER_ENROLLMENT,
            BaseRole::NoPermissions => return false,
        };
        self.0 & bit.0 != 0
    }
}

/// `account_only:`. `Any` (Ruby `true`) only hides the permission from course
/// role screens; it never changes an answer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AccountOnly {
    Any,
    Root,
    SiteAdmin,
}

/// `applies_to_concluded:`, the permissions concluded enrollments keep.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Concluded {
    No,
    AllRoles,
    /// Only enrollments whose type is one of these.
    Only(Roles),
}

/// `account_allows:`, called with the account (or a course's root account).
pub type Allows = fn(&Policy<'_>, AccountId) -> bool;

pub struct PermissionDef {
    pub name: &'static str,
    pub true_for: Roles,
    pub available_to: Roles,
    pub account_only: Option<AccountOnly>,
    pub account_allows: Option<Allows>,
    pub restrict_future_enrollments: bool,
    pub applies_to_concluded: Concluded,
    /// A key of `GROUPS`: the permissions one UI row toggles together.
    pub group: Option<&'static str>,
    pub enabled_for_plugin: Option<&'static str>,
    pub not_for_masquerading: bool,
}

impl std::fmt::Debug for PermissionDef {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.name)
    }
}

pub fn get(name: &str) -> Option<&'static PermissionDef> {
    static BY_NAME: OnceLock<HashMap<&'static str, &'static PermissionDef>> = OnceLock::new();
    BY_NAME
        .get_or_init(|| PERMISSIONS.iter().map(|p| (p.name, p)).collect())
        .get(name)
        .copied()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_are_unique_and_groups_known() {
        assert_eq!(
            get("become_user").unwrap().account_only,
            Some(AccountOnly::Root)
        );
        assert_eq!(
            PERMISSIONS.len(),
            PERMISSIONS
                .iter()
                .map(|p| p.name)
                .collect::<std::collections::HashSet<_>>()
                .len()
        );
        for p in PERMISSIONS {
            if let Some(g) = p.group {
                assert!(GROUPS.contains(&g), "{} names unknown group {g}", p.name);
            }
        }
    }
}
