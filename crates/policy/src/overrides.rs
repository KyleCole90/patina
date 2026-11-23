//! `RoleOverride.permission_for` and `enabled_for?` (app/models/role_override.rb)
//! as a fold over the account chain, from site admin down to the context.

use crate::Policy;
use crate::facts::Role;
use crate::ids::{AccountId, CourseId, RoleId};
use crate::registry::{AccountOnly, PermissionDef};

/// The context a permission is checked against.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum PermContext {
    Account(AccountId),
    Course(CourseId),
}

/// `[:self, :descendants]` subsets. `NONE` stands for Ruby's `false`, `nil`
/// and `[]` alike: every caller only asks whether `:self` is included.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Applies {
    pub self_: bool,
    pub descendants: bool,
}

impl Applies {
    pub const NONE: Applies = Applies {
        self_: false,
        descendants: false,
    };
    pub const BOTH: Applies = Applies {
        self_: true,
        descendants: true,
    };
    const SELF: Applies = Applies {
        self_: true,
        descendants: false,
    };
    const DESCENDANTS: Applies = Applies {
        self_: false,
        descendants: true,
    };

    fn any(self) -> bool {
        self.self_ || self.descendants
    }
}

struct Generated {
    enabled: Applies,
    /// The raw id of the last account with an explicit override row.
    context_id: Option<i64>,
}

pub(crate) fn enabled_for(
    p: &Policy<'_>,
    context: PermContext,
    perm: &'static PermissionDef,
    role: RoleId,
    role_context: Option<AccountId>,
) -> Applies {
    let Some(role) = p.facts.roles.get(&role) else {
        return Applies::NONE; // Role.get_role_by_id found nothing; Ruby raises on nil
    };
    let generated = permission_for(p, context, perm, role, role_context);
    if !generated.enabled.any() {
        return Applies::NONE;
    }
    // Ruby compares `context.id` with an account id even when the context is
    // a course, so a course whose id equals that account's id takes this arm.
    let context_id = match context {
        PermContext::Account(a) => a.0,
        PermContext::Course(c) => c.0,
    };
    if Some(context_id) == generated.context_id {
        generated.enabled
    } else if generated.enabled.descendants {
        Applies::BOTH
    } else {
        Applies::NONE
    }
}

fn permission_for(
    p: &Policy<'_>,
    context: PermContext,
    perm: &'static PermissionDef,
    role: &Role,
    role_context: Option<AccountId>,
) -> Generated {
    let site_admin = p.site_admin();
    let (context_account, allows_account) = match context {
        PermContext::Account(a) => (a, a),
        PermContext::Course(c) => {
            let course = &p.facts.courses[&c];
            (course.account, course.root_account)
        }
    };
    let custom_site_admin_role = context_account != site_admin
        && role.account == Some(site_admin)
        && role.belongs_to_account()
        && p.facts.custom_site_admin_roles.contains(&role.name);
    let allows = perm.account_allows.is_none_or(|f| f(p, allows_account));

    let mut enabled = if allows && (perm.true_for.contains(role.base) || custom_site_admin_role) {
        Applies::BOTH
    } else {
        Applies::NONE
    };
    let locked = !perm.available_to.contains(role.base) || !allows;
    let default = |enabled| Generated {
        enabled,
        context_id: None,
    };

    match perm.account_only {
        Some(AccountOnly::Root) if !role_context.is_some_and(|a| p.is_root(a)) => {
            return default(Applies::NONE);
        }
        Some(AccountOnly::SiteAdmin) if role_context != Some(site_admin) => {
            return default(Applies::NONE);
        }
        _ => {}
    }
    if locked {
        return default(enabled);
    }

    // Overrides load from the context's own chain, plus site admin's when the
    // role context is site admin (`preload_overrides`).
    let own_chain = p.chain(context_account);
    let include_site_admin = role_context == Some(site_admin);
    let mut context_id = None;
    let mut hit_role_context = false;
    for account in p.chain_with_site_admin(context_account).into_iter().rev() {
        let last_override = context == PermContext::Account(account);
        let row = (own_chain.contains(&account) || include_site_admin)
            .then(|| {
                p.facts
                    .overrides
                    .get(&(account, role.id, perm.name.to_string()))
            })
            .flatten();
        let row_locked = row.is_some_and(|r| r.locked);
        match row {
            None => {
                if last_override {
                    if enabled == Applies::DESCENDANTS {
                        enabled = Applies::BOTH;
                    } else if enabled == Applies::SELF {
                        enabled = Applies::NONE;
                    }
                }
            }
            Some(row) => {
                context_id = Some(account.0);
                let value = if row.enabled {
                    Applies {
                        self_: row.applies_to_self,
                        descendants: row.applies_to_descendants,
                    }
                } else {
                    Applies::NONE
                };
                if !hit_role_context || !enabled.any() {
                    enabled = value;
                }
            }
        }
        hit_role_context |= role_context == Some(account);
        if row_locked || (enabled.any() && hit_role_context) {
            break;
        }
    }
    Generated {
        enabled,
        context_id,
    }
}
