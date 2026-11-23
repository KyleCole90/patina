//! `GroupMembership#set_policy` (app/models/group_membership.rb).

use crate::enrollment_facts::{GroupCategory, GroupContext, GroupMembership};
use crate::rules::{Model, ObjKey, Rule};

impl Model for GroupMembership {
    fn rules() -> &'static [Rule<GroupMembership>] {
        RULES
    }
    fn key(&self) -> ObjKey {
        ObjKey::GroupMembership(self.id)
    }
    crate::model_rights!();
}

static RULES: &[Rule<GroupMembership>] = &[
    // for non-communities, people can be placed into groups by users who can
    // manage groups at the context level, but not moderators (hence :manage_groups_manage)
    Rule::Given {
        when: |p, gm, u| {
            let Some(u) = u else {
                return false;
            };
            let Some(g) = p.facts.group_facts.groups.get(&gm.group) else {
                return false;
            };
            !p.group_category(g).is_some_and(GroupCategory::communities)
                && !g.non_collaborative
                && ((u == gm.user && p.grants(g, Some(u), "join"))
                    || (p.group_can_join(g, gm.user)
                        && g.context != GroupContext::None
                        && p.group_context_grants(g.context, Some(u), "manage_groups_manage")))
        },
        can: &["create"],
    },
    // for communities, users must initiate in order to be added to a group
    Rule::Given {
        when: |p, gm, u| {
            let Some(u) = u else {
                return false;
            };
            let Some(g) = p.facts.group_facts.groups.get(&gm.group) else {
                return false;
            };
            u == gm.user
                && p.grants(g, Some(u), "join")
                && p.group_category(g).is_some_and(GroupCategory::communities)
                && !g.non_collaborative
        },
        can: &["create"],
    },
    // user can read group membership if they can read its group's roster
    Rule::Given {
        when: |p, gm, u| {
            u.is_some()
                && p.facts
                    .group_facts
                    .groups
                    .get(&gm.group)
                    .is_some_and(|g| !g.non_collaborative && p.grants(g, u, "read_roster"))
        },
        can: &["read"],
    },
    Rule::Given {
        when: |p, gm, u| {
            u.is_some()
                && p.facts
                    .group_facts
                    .groups
                    .get(&gm.group)
                    .is_some_and(|g| !g.non_collaborative && p.grants(g, u, "manage"))
        },
        can: &["update"],
    },
    // allow moderators to kick people out
    // hence :manage instead of :manage_groups_delete on the context
    Rule::Given {
        when: |p, gm, u| {
            let Some(u) = u else {
                return false;
            };
            let Some(g) = p.facts.group_facts.groups.get(&gm.group) else {
                return false;
            };
            !g.non_collaborative
                && ((u == gm.user && p.grants(g, Some(gm.user), "leave"))
                    || p.grants(g, Some(u), "manage"))
        },
        can: &["delete"],
    },
    // Non-collaborative group membership `use_additional_policy` block
    Rule::Given {
        when: |p, gm, u| {
            u.is_some()
                && p.facts
                    .group_facts
                    .groups
                    .get(&gm.group)
                    .is_some_and(|g| g.non_collaborative && p.grants(g, u, "create"))
        },
        can: &["create"],
    },
    Rule::Given {
        when: |p, gm, u| {
            u.is_some()
                && p.facts
                    .group_facts
                    .groups
                    .get(&gm.group)
                    .is_some_and(|g| g.non_collaborative && p.grants(g, u, "read"))
        },
        can: &["read"],
    },
    Rule::Given {
        when: |p, gm, u| {
            u.is_some()
                && p.facts
                    .group_facts
                    .groups
                    .get(&gm.group)
                    .is_some_and(|g| g.non_collaborative && p.grants(g, u, "update"))
        },
        can: &["update"],
    },
    Rule::Given {
        when: |p, gm, u| {
            u.is_some()
                && p.facts
                    .group_facts
                    .groups
                    .get(&gm.group)
                    .is_some_and(|g| g.non_collaborative && p.grants(g, u, "delete"))
        },
        can: &["delete"],
    },
];
