//! `LiveAssessments::Assessment#set_policy` and `LiveAssessments::Result#set_policy`
//! (app/models/live_assessments/assessment.rb, app/models/live_assessments/result.rb).

use crate::outcomes_rubrics_facts::{LiveAssessment, LiveAssessmentResult, context_grants};
use crate::rules::{Model, ObjKey, Rule};

impl Model for LiveAssessment {
    fn rules() -> &'static [Rule<LiveAssessment>] {
        ASSESSMENT_RULES
    }
    fn key(&self) -> ObjKey {
        ObjKey::LiveAssessment(self.id)
    }
    crate::model_rights!();
}

static ASSESSMENT_RULES: &[Rule<LiveAssessment>] = &[
    Rule::Given {
        when: |p, a, u| context_grants(p, a.context, u, "manage_assignments_add"),
        can: &["create"],
    },
    Rule::Given {
        when: |p, a, u| context_grants(p, a.context, u, "manage_assignments_edit"),
        can: &["update"],
    },
    Rule::Given {
        when: |p, a, u| context_grants(p, a.context, u, "view_all_grades"),
        can: &["read"],
    },
];

impl Model for LiveAssessmentResult {
    fn rules() -> &'static [Rule<LiveAssessmentResult>] {
        RESULT_RULES
    }
    fn key(&self) -> ObjKey {
        ObjKey::LiveAssessmentResult(self.id)
    }
    crate::model_rights!();
}

static RESULT_RULES: &[Rule<LiveAssessmentResult>] = &[
    Rule::Given {
        when: |p, r, u| {
            let a = &p.facts.outcomes_rubrics.live_assessments[&r.assessment_id];
            p.grants(a, u, "update")
        },
        can: &["create"],
    },
    Rule::Given {
        when: |p, r, u| {
            let a = &p.facts.outcomes_rubrics.live_assessments[&r.assessment_id];
            p.grants(a, u, "read")
        },
        can: &["read"],
    },
];
