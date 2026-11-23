//! `ContentTag#set_policy` (app/models/content_tag.rb).

use crate::Policy;
use crate::modules_facts::{ContentTag, ContentTagContext};
use crate::rules::{Model, ObjKey, Rule};

impl Model for ContentTag {
    fn rules() -> &'static [Rule<ContentTag>] {
        RULES
    }

    fn key(&self) -> ObjKey {
        ObjKey::ContentTag(self.id)
    }

    crate::model_rights!();
}

static RULES: &[Rule<ContentTag>] = &[Rule::Given {
    when: |p, ct, u| {
        if u.is_none() {
            return false;
        }
        match ct.context {
            ContentTagContext::Course(cid) => {
                p.grants(&p.facts.courses[&cid], u, "manage_course_content_delete")
            }
            ContentTagContext::Account(aid) => {
                p.grants(p.account(aid), u, "manage_course_content_delete")
            }
            ContentTagContext::Other => false,
        }
    },
    can: &["delete"],
}];

impl<'a> Policy<'a> {
    pub fn content_tag(&self, id: i64) -> &'a ContentTag {
        self.facts
            .modules
            .content_tags
            .get(&id)
            .unwrap_or_else(|| panic!("content_tag {id} not loaded"))
    }
}
