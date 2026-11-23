//! `ContextModule#set_policy` (app/models/context_module.rb).

use crate::Policy;
use crate::modules_facts::ContextModule;
use crate::rules::{Model, ObjKey, Rule};

impl Model for ContextModule {
    fn rules() -> &'static [Rule<ContextModule>] {
        RULES
    }

    fn key(&self) -> ObjKey {
        ObjKey::ContextModule(self.id)
    }

    crate::model_rights!();
}

static RULES: &[Rule<ContextModule>] = &[
    Rule::Given {
        when: |p, cm, u| {
            u.is_some() && p.grants(&p.facts.courses[&cm.course], u, "manage_course_content_add")
        },
        can: &["read", "read_as_admin", "create"],
    },
    Rule::Given {
        when: |p, cm, u| {
            u.is_some() && p.grants(&p.facts.courses[&cm.course], u, "manage_course_content_edit")
        },
        can: &["read", "read_as_admin", "update"],
    },
    Rule::Given {
        when: |p, cm, u| {
            u.is_some() && p.grants(&p.facts.courses[&cm.course], u, "manage_course_content_delete")
        },
        can: &["read", "read_as_admin", "delete"],
    },
    Rule::Given {
        when: |p, cm, u| p.grants(&p.facts.courses[&cm.course], u, "read_as_admin"),
        can: &["read", "read_as_admin"],
    },
    Rule::Given {
        when: |p, cm, u| p.grants(&p.facts.courses[&cm.course], u, "view_unpublished_items"),
        can: &["view_unpublished_items"],
    },
    Rule::Given {
        when: |p, cm, u| cm.active() && p.grants(&p.facts.courses[&cm.course], u, "read"),
        can: &["read"],
    },
    Rule::Given {
        when: |p, cm, u| {
            u.is_some() && p.grants(&p.facts.courses[&cm.course], u, "manage_course_content_edit")
        },
        can: &["manage_assign_to"],
    },
];

impl<'a> Policy<'a> {
    pub fn context_module(&self, id: i64) -> &'a ContextModule {
        self.facts
            .modules
            .context_modules
            .get(&id)
            .unwrap_or_else(|| panic!("context_module {id} not loaded"))
    }
}
