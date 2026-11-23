//! `Rubric#set_policy` (app/models/rubric.rb).

use crate::outcomes_rubrics_facts::{Rubric, context_grants};
use crate::rules::{Model, ObjKey, Rule};

impl Model for Rubric {
    fn rules() -> &'static [Rule<Rubric>] {
        RULES
    }
    fn key(&self) -> ObjKey {
        ObjKey::Rubric(self.id)
    }
    crate::model_rights!();
}

static RULES: &[Rule<Rubric>] = &[
    Rule::Given {
        when: |p, r, u| context_grants(p, r.context, u, "manage_rubrics"),
        can: &["read", "create", "delete_associations"],
    },
    Rule::Given {
        when: |p, r, u| context_grants(p, r.context, u, "manage_assignments_edit"),
        can: &["read", "create", "delete_associations"],
    },
    Rule::Given {
        when: |p, r, u| context_grants(p, r.context, u, "manage"),
        can: &["read", "create", "delete_associations"],
    },
    Rule::Given {
        when: |p, r, u| context_grants(p, r.context, u, "read_rubrics"),
        can: &["read"],
    },
    // read_only means "associated with > 1 object for grading purposes"
    Rule::Given {
        when: |p, r, u| {
            !r.read_only
                && r.grading_association_count < 2
                && context_grants(p, r.context, u, "manage_assignments_edit")
        },
        can: &["update", "delete"],
    },
    Rule::Given {
        when: |p, r, u| {
            !r.read_only
                && r.grading_association_count < 2
                && context_grants(p, r.context, u, "manage_rubrics")
        },
        can: &["update", "delete"],
    },
    Rule::Given {
        when: |p, r, u| context_grants(p, r.context, u, "manage_assignments_edit"),
        can: &["delete"],
    },
    Rule::Given {
        when: |p, r, u| context_grants(p, r.context, u, "manage_rubrics"),
        can: &["delete"],
    },
    Rule::Given {
        when: |p, r, u| context_grants(p, r.context, u, "read"),
        can: &["read"],
    },
    Rule::Given {
        when: |p, r, u| context_grants(p, r.context, u, "manage_rubrics"),
        can: &["archive"],
    },
    Rule::Given {
        when: |p, r, u| context_grants(p, r.context, u, "manage_rubrics"),
        can: &["unarchive"],
    },
];
