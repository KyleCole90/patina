//! `LearningOutcome#set_policy` (app/models/learning_outcome.rb).

use crate::outcomes_rubrics_facts::{ContextRef, LearningOutcome, context_grants};
use crate::rules::{Model, ObjKey, Rule};

impl Model for LearningOutcome {
    fn rules() -> &'static [Rule<LearningOutcome>] {
        RULES
    }
    fn key(&self) -> ObjKey {
        ObjKey::LearningOutcome(self.id)
    }
    crate::model_rights!();
}

static RULES: &[Rule<LearningOutcome>] = &[
    // managing a contextual outcome requires manage_outcomes on the outcome's context
    Rule::Given {
        when: |p, o, u| o.context != ContextRef::None && context_grants(p, o.context, u, "manage_outcomes"),
        can: &["create", "read", "update", "delete"],
    },
    // reading a contextual outcome is also allowed by read_outcomes on the outcome's context
    Rule::Given {
        when: |p, o, u| o.context != ContextRef::None && context_grants(p, o.context, u, "read_outcomes"),
        can: &["read"],
    },
    // managing a global outcome requires manage_global_outcomes on the site_admin
    Rule::Given {
        when: |p, o, u| {
            o.context == ContextRef::None
                && p.grants(p.account(p.site_admin()), u, "manage_global_outcomes")
        },
        can: &["create", "read", "update", "delete"],
    },
    // reading a global outcome is also allowed by just being logged in
    Rule::Given {
        when: |_p, o, u| o.context == ContextRef::None && u.is_some(),
        can: &["read"],
    },
];
