//! `DiscussionEntry#set_policy` (app/models/discussion_entry.rb).

use crate::coursework_facts::DiscussionEntry;
use crate::rules::{Model, ObjKey, Rule};

impl Model for DiscussionEntry {
    fn rules() -> &'static [Rule<DiscussionEntry>] {
        RULES
    }
    fn key(&self) -> ObjKey {
        ObjKey::DiscussionEntry(self.id)
    }
    crate::model_rights!();
}

static RULES: &[Rule<DiscussionEntry>] = &[
    Rule::Given {
        when: |_, e, u| e.user_id.is_some() && e.user_id == u,
        can: &["read"],
    },
    Rule::Given {
        when: |p, e, u| {
            let dt = p.cw_topic(e.discussion_topic_id);
            e.user_id.is_some()
                && e.user_id == u
                && p.topic_available_for(dt, u)
                && p.topic_can_participate_in_course(dt, u)
                && !p.topic_comments_disabled(dt)
                && p.topic_threaded(dt)
        },
        can: &["reply"],
    },
    Rule::Given {
        when: |p, e, u| {
            let dt = p.cw_topic(e.discussion_topic_id);
            e.user_id.is_some()
                && e.user_id == u
                && p.topic_available_for(dt, u)
                && p.topic_context_user_can_manage_own_posts(dt, u)
                && p.topic_can_participate_in_course(dt, u)
        },
        can: &["update", "delete"],
    },
    Rule::Given {
        when: |p, e, u| {
            let dt = p.cw_topic(e.discussion_topic_id);
            dt.is_announcement
                && p.topic_context_grants(dt, u, "read_announcements")
                && p.topic_visible_for(dt, u)
        },
        can: &["read"],
    },
    Rule::Given {
        when: |p, e, u| {
            let dt = p.cw_topic(e.discussion_topic_id);
            !dt.is_announcement
                && p.topic_context_grants(dt, u, "read_forum")
                && p.topic_visible_for(dt, u)
        },
        can: &["read"],
    },
    Rule::Given {
        when: |p, e, u| {
            let dt = p.cw_topic(e.discussion_topic_id);
            dt.is_announcement
                && p.topic_context_grants(dt, u, "participate_as_student")
                && p.topic_visible_for(dt, u)
                && !p.topic_locked_for(dt, u, true)
                && !p.topic_comments_disabled(dt)
        },
        can: &["create"],
    },
    Rule::Given {
        when: |p, e, u| {
            let dt = p.cw_topic(e.discussion_topic_id);
            p.topic_context_grants(dt, u, "post_to_forum")
                && !p.topic_locked_for(dt, u, false)
                && p.topic_visible_for(dt, u)
        },
        can: &["read"],
    },
    Rule::Given {
        when: |p, e, u| {
            let dt = p.cw_topic(e.discussion_topic_id);
            p.topic_context_grants(dt, u, "post_to_forum")
                && !p.topic_locked_for(dt, u, false)
                && p.topic_visible_for(dt, u)
                && !p.topic_comments_disabled(dt)
                && p.topic_threaded(dt)
        },
        can: &["reply"],
    },
    Rule::Given {
        when: |p, e, u| {
            let dt = p.cw_topic(e.discussion_topic_id);
            p.topic_context_grants(dt, u, "post_to_forum")
                && !p.topic_locked_for(dt, u, false)
                && p.topic_visible_for(dt, u)
                && !p.topic_comments_disabled(dt)
        },
        can: &["create"],
    },
    Rule::Given {
        when: |p, e, u| {
            let dt = p.cw_topic(e.discussion_topic_id);
            p.topic_context_grants(dt, u, "post_to_forum") && p.topic_visible_for(dt, u)
        },
        can: &["read"],
    },
    Rule::Given {
        when: |p, e, u| {
            let dt = p.cw_topic(e.discussion_topic_id);
            p.topic_context_allow_student_forum_attachments(dt)
                && p.topic_context_grants(dt, u, "post_to_forum")
                && p.topic_available_for(dt, u)
        },
        can: &["attach"],
    },
    Rule::Given {
        when: |p, e, u| {
            let dt = p.cw_topic(e.discussion_topic_id);
            dt.root_topic_id.is_none()
                && p.topic_context_grants(dt, u, "moderate_forum")
                && !p.topic_locked_for(dt, u, true)
        },
        can: &["update", "delete", "read", "attach"],
    },
    Rule::Given {
        when: |p, e, u| {
            let dt = p.cw_topic(e.discussion_topic_id);
            dt.root_topic_id.is_none()
                && p.topic_context_grants(dt, u, "moderate_forum")
                && !p.topic_locked_for(dt, u, true)
                && !p.topic_comments_disabled(dt)
                && p.topic_threaded(dt)
        },
        can: &["reply"],
    },
    Rule::Given {
        when: |p, e, u| {
            let dt = p.cw_topic(e.discussion_topic_id);
            dt.root_topic_id.is_none()
                && p.topic_context_grants(dt, u, "moderate_forum")
                && !p.topic_locked_for(dt, u, true)
                && !p.topic_comments_disabled(dt)
        },
        can: &["create"],
    },
    Rule::Given {
        when: |p, e, u| {
            let dt = p.cw_topic(e.discussion_topic_id);
            dt.root_topic_id.is_none() && p.topic_context_grants(dt, u, "moderate_forum")
        },
        can: &["update", "delete", "read", "pin"],
    },
    Rule::Given {
        when: |p, e, u| {
            let dt = p.cw_topic(e.discussion_topic_id);
            dt.root_topic_id.is_some_and(|rt| {
                p.topic_context_grants(p.cw_topic(rt), u, "moderate_forum")
                    && !p.topic_locked_for(dt, u, true)
            })
        },
        can: &["update", "delete", "read", "attach"],
    },
    Rule::Given {
        when: |p, e, u| {
            let dt = p.cw_topic(e.discussion_topic_id);
            dt.root_topic_id.is_some_and(|rt| {
                p.topic_context_grants(p.cw_topic(rt), u, "moderate_forum")
                    && !p.topic_locked_for(dt, u, true)
                    && !p.topic_comments_disabled(dt)
            })
                && p.topic_threaded(dt)
        },
        can: &["reply"],
    },
    Rule::Given {
        when: |p, e, u| {
            let dt = p.cw_topic(e.discussion_topic_id);
            dt.root_topic_id.is_some_and(|rt| {
                p.topic_context_grants(p.cw_topic(rt), u, "moderate_forum")
                    && !p.topic_locked_for(dt, u, true)
                    && !p.topic_comments_disabled(dt)
            })
        },
        can: &["create"],
    },
    Rule::Given {
        when: |p, e, u| {
            let dt = p.cw_topic(e.discussion_topic_id);
            dt.root_topic_id
                .is_some_and(|rt| p.topic_context_grants(p.cw_topic(rt), u, "moderate_forum"))
        },
        can: &["update", "delete", "read", "pin"],
    },
    Rule::Given {
        when: |p, e, u| p.grants(p.cw_topic(e.discussion_topic_id), u, "rate"),
        can: &["rate"],
    },
];
