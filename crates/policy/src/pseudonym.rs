//! `Pseudonym#set_policy` (app/models/pseudonym.rb), only the rule that
//! grants `create` and `update`, which `User#set_policy` reads.

use crate::facts::Pseudonym;
use crate::rules::{Model, ObjKey, Rule};

impl Model for Pseudonym {
    fn rules() -> &'static [Rule<Pseudonym>] {
        RULES
    }
    fn key(&self) -> ObjKey {
        ObjKey::Pseudonym(self.id)
    }
    crate::model_rights!();
}

static RULES: &[Rule<Pseudonym>] = &[Rule::Given {
    when: |p, ps, u| {
        p.grants(p.account(ps.account), u, "manage_user_logins")
            && p.has_subset_of_account_permissions(ps.user, u, ps.account)
            && p.grants(&p.facts.users[&ps.user], u, "read")
    },
    can: &["create", "update"],
}];
