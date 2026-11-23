//! `RubricAssociation#set_policy` (app/models/rubric_association.rb).

use crate::outcomes_rubrics_facts::{RubricAssociation, context_grants};
use crate::rules::{Model, ObjKey, Rule};

impl Model for RubricAssociation {
    fn rules() -> &'static [Rule<RubricAssociation>] {
        RULES
    }
    fn key(&self) -> ObjKey {
        ObjKey::RubricAssociation(self.id)
    }
    crate::model_rights!();
}

static RULES: &[Rule<RubricAssociation>] = &[
    Rule::Given {
        when: |p, ra, u| context_grants(p, ra.context, u, "manage_rubrics"),
        can: &["update", "delete", "manage"],
    },
    Rule::Given {
        when: |p, ra, u| context_grants(p, ra.context, u, "participate_as_student"),
        can: &["submit"],
    },
    Rule::Given {
        when: |p, ra, u| context_grants(p, ra.context, u, "view_all_grades"),
        can: &["view_rubric_assessments"],
    },
];
