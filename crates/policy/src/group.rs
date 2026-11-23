//! `Group#set_policy` (app/models/group.rb).

use crate::enrollment_facts::{Group, GroupCategory, GroupContext, GroupMembership};
use crate::facts::{Account, Course, EnrollmentType};
use crate::ids::UserId;
use crate::rules::{Model, ObjKey, Rule};
use crate::Policy;

impl Model for Group {
    fn rules() -> &'static [Rule<Group>] {
        RULES
    }
    fn key(&self) -> ObjKey {
        ObjKey::Group(self.id)
    }
    crate::model_rights!();
}

const PARTICIPATE_RIGHTS: &[&str] = &[
    "participate",
    "manage_calendar",
    "manage_course_content_add",
    "manage_course_content_edit",
    "manage_course_content_delete",
    "manage_files_add",
    "manage_files_edit",
    "manage_files_delete",
    "manage_wiki_create",
    "manage_wiki_delete",
    "manage_wiki_update",
    "post_to_forum",
    "create_collaborations",
    "create_forum",
];

const MANAGE_GROUPS_RIGHTS: &[&str] = &[
    "read",
    "update",
    "create_collaborations",
    "manage",
    "allow_course_admin_actions",
    "manage_calendar",
    "manage_course_content_add",
    "manage_course_content_edit",
    "manage_course_content_delete",
    "manage_files_add",
    "manage_files_edit",
    "manage_files_delete",
    "manage_students",
    "manage_wiki_create",
    "manage_wiki_delete",
    "manage_wiki_update",
    "moderate_forum",
    "post_to_forum",
    "create_forum",
    "read_forum",
    "read_announcements",
    "read_roster",
    "send_messages",
    "send_messages_all",
    "view_unpublished_items",
    "read_files",
];

static RULES: &[Rule<Group>] = &[
    // Base permissions for users who can participate in the group
    Rule::Given {
        when: |p, g, u| {
            !g.non_collaborative
                && u.is_some_and(|u| p.gf_group_can_participate(g, u) && p.gf_group_has_member(g, u))
        },
        can: PARTICIPATE_RIGHTS,
    },
    // Collaborative group `use_additional_policy` block
    Rule::Given {
        when: |p, g, u| {
            p.collab_context_ok(g, u) && u.is_some_and(|u| p.gf_group_has_member(g, u))
        },
        can: &[
            "read_forum",
            "read",
            "read_announcements",
            "read_roster",
            "view_unpublished_items",
            "read_files",
        ],
    },
    Rule::Given {
        when: |p, g, u| {
            p.collab_context_ok(g, u)
                && u.is_some_and(|u| match g.context {
                    GroupContext::None | GroupContext::Account(_) => p.gf_group_has_member(g, u),
                    GroupContext::Course(_) => {
                        p.group_context_grants_any(g.context, Some(u), &["send_messages", "send_messages_all"])
                    }
                })
        },
        can: &["send_messages", "send_messages_all"],
    },
    // member who can moderate_forum in the group's context
    Rule::Given {
        when: |p, g, u| {
            p.collab_context_ok(g, u)
                && u.is_some_and(|u| {
                    p.gf_group_has_member(g, u)
                        && (g.context == GroupContext::None
                            || p.group_context_grants(g.context, Some(u), "moderate_forum"))
                })
        },
        can: &["moderate_forum"],
    },
    Rule::Given {
        when: |p, g, u| {
            p.collab_context_ok(g, u) && u.is_some_and(|u| p.gf_group_has_moderator(g, u))
        },
        can: &[
            "delete",
            "manage",
            "allow_course_admin_actions",
            "manage_students",
            "moderate_forum",
            "update",
        ],
    },
    Rule::Given {
        when: |p, g, u| p.collab_context_ok(g, u) && u.is_some() && g.leader == u,
        can: &["update"],
    },
    Rule::Given {
        when: |p, g, u| {
            p.collab_context_ok(g, u) && p.group_category(g).is_some_and(GroupCategory::communities)
        },
        can: &["create"],
    },
    Rule::Given {
        when: |p, g, u| {
            p.collab_context_ok(g, u) && p.group_context_grants(g.context, u, "participate_as_student")
        },
        can: &["participate_as_student"],
    },
    Rule::Given {
        when: |p, g, u| {
            p.collab_context_ok(g, u)
                && p.grants(g, u, "participate_as_student")
                && match g.context {
                    GroupContext::Course(c) => p
                        .facts
                        .group_facts
                        .course_allow_student_groups
                        .get(&c)
                        .copied()
                        .unwrap_or(false),
                    _ => false,
                }
        },
        can: &["create"],
    },
    Rule::Given {
        when: |p, g, u| {
            p.collab_context_ok(g, u) && p.group_context_grants(g.context, u, "manage_groups_add")
        },
        can: &["read", "read_files", "create"],
    },
    // permissions to update a group and manage actions within the context of a group
    Rule::Given {
        when: |p, g, u| {
            p.collab_context_ok(g, u)
                && p.group_context_grants(g.context, u, "manage_groups_manage")
        },
        can: MANAGE_GROUPS_RIGHTS,
    },
    Rule::Given {
        when: |p, g, u| {
            p.collab_context_ok(g, u)
                && p.group_context_grants(g.context, u, "manage_groups_delete")
        },
        can: &["read", "read_files", "delete"],
    },
    Rule::Given {
        when: |p, g, u| {
            p.collab_context_ok(g, u)
                && p.group_context_grants(g.context, u, "read_as_admin")
                && p.group_context_grants(g.context, u, "post_to_forum")
        },
        can: &["post_to_forum"],
    },
    Rule::Given {
        when: |p, g, u| {
            p.collab_context_ok(g, u)
                && p.group_context_grants(g.context, u, "read_as_admin")
                && p.group_context_grants(g.context, u, "create_forum")
        },
        can: &["create_forum"],
    },
    Rule::Given {
        when: |p, g, u| {
            p.collab_context_ok(g, u) && p.group_context_grants(g.context, u, "view_group_pages")
        },
        can: &["read", "read_forum", "read_announcements", "read_roster", "read_files"],
    },
    // Join is participate + the group being in a state that allows joining directly
    Rule::Given {
        when: |p, g, u| {
            p.collab_context_ok(g, u)
                && u.is_some_and(|u| p.gf_group_can_participate(g, u) && p.group_free_association(g, u))
        },
        can: &["join", "read_roster"],
    },
    Rule::Given {
        when: |p, g, u| {
            p.collab_context_ok(g, u)
                && u.is_some_and(|u| {
                    p.group_category(g)
                        .is_some_and(GroupCategory::allows_multiple_memberships)
                        || p.group_allow_self_signup(g, u)
                })
        },
        can: &["leave"],
    },
    Rule::Given {
        when: |p, g, u| {
            p.collab_context_ok(g, u)
                && p.grants(g, u, "manage_course_content_add")
                && p.group_context_grants(g.context, u, "create_conferences")
        },
        can: &["create_conferences"],
    },
    Rule::Given {
        when: |p, g, u| {
            p.collab_context_ok(g, u) && p.group_context_grants(g.context, u, "read_as_admin")
        },
        can: &["read_as_admin"],
    },
    Rule::Given {
        when: |p, g, u| {
            p.collab_context_ok(g, u) && p.group_context_grants(g.context, u, "read_sis")
        },
        can: &["read_sis"],
    },
    Rule::Given {
        when: |p, g, u| {
            p.collab_context_ok(g, u) && p.group_context_grants(g.context, u, "view_user_logins")
        },
        can: &["view_user_logins"],
    },
    Rule::Given {
        when: |p, g, u| {
            p.collab_context_ok(g, u)
                && p.group_context_grants(g.context, u, "read_email_addresses")
        },
        can: &["read_email_addresses"],
    },
    // Non-collaborative group `use_additional_policy` block
    Rule::Given {
        when: |p, g, u| p.non_collab_context_ok(g, u) && u.is_some(),
        can: &["read", "read_roster"],
    },
    Rule::Given {
        when: |p, g, u| {
            p.non_collab_context_ok(g, u)
                && u.is_some()
                && p.group_context_grants(g.context, u, "send_messages")
        },
        can: &["send_messages"],
    },
    Rule::Given {
        when: |p, g, u| {
            p.non_collab_context_ok(g, u)
                && u.is_some()
                && p.group_context_grants(g.context, u, "send_messages_all")
        },
        can: &["send_messages_all"],
    },
    Rule::Given {
        when: |p, g, u| {
            p.non_collab_context_ok(g, u)
                && u.is_some()
                && p.group_context_grants(g.context, u, "manage_tags_manage")
        },
        can: &["update", "manage", "allow_course_admin_actions", "manage_students"],
    },
    Rule::Given {
        when: |p, g, u| {
            p.non_collab_context_ok(g, u)
                && u.is_some()
                && p.group_context_grants(g.context, u, "manage_tags_delete")
        },
        can: &["delete"],
    },
    Rule::Given {
        when: |p, g, u| {
            p.non_collab_context_ok(g, u)
                && u.is_some()
                && p.group_context_grants(g.context, u, "manage_tags_add")
        },
        can: &["create"],
    },
    Rule::Given {
        when: |p, g, u| {
            p.non_collab_context_ok(g, u)
                && p.group_context_grants(g.context, u, "view_group_pages")
        },
        can: &["read", "read_roster", "read_files"],
    },
    Rule::Given {
        when: |p, g, u| {
            p.non_collab_context_ok(g, u) && p.group_context_grants(g.context, u, "read_as_admin")
        },
        can: &["read_as_admin"],
    },
    Rule::Given {
        when: |p, g, u| {
            p.non_collab_context_ok(g, u) && p.group_context_grants(g.context, u, "read_sis")
        },
        can: &["read_sis"],
    },
    Rule::Given {
        when: |p, g, u| {
            p.non_collab_context_ok(g, u) && p.group_context_grants(g.context, u, "view_user_logins")
        },
        can: &["view_user_logins"],
    },
    Rule::Given {
        when: |p, g, u| {
            p.non_collab_context_ok(g, u)
                && p.group_context_grants(g.context, u, "read_email_addresses")
        },
        can: &["read_email_addresses"],
    },
];

impl<'a> Policy<'a> {
    pub(crate) fn group_category(&self, g: &Group) -> Option<&'a GroupCategory> {
        g.group_category
            .and_then(|id| self.facts.group_facts.group_categories.get(&id))
    }

    fn group_memberships(&self, g: &Group) -> impl Iterator<Item = &'a GroupMembership> {
        let ids = self
            .facts
            .group_facts
            .memberships_by_group
            .get(&g.id)
            .map(Vec::as_slice)
            .unwrap_or(&[]);
        let map = &self.facts.group_facts.group_memberships;
        ids.iter().map(move |id| &map[id])
    }

    pub(crate) fn group_context_grants(
        &self,
        ctx: GroupContext,
        user: Option<UserId>,
        right: &str,
    ) -> bool {
        match ctx {
            GroupContext::Course(c) => {
                Course::right(right).is_some() && self.grants(&self.facts.courses[&c], user, right)
            }
            GroupContext::Account(a) => {
                Account::right(right).is_some() && self.grants(self.account(a), user, right)
            }
            GroupContext::None => false,
        }
    }

    fn group_context_grants_any(
        &self,
        ctx: GroupContext,
        user: Option<UserId>,
        rights: &[&str],
    ) -> bool {
        rights
            .iter()
            .any(|r| self.group_context_grants(ctx, user, r))
    }

    fn collab_context_ok(&self, g: &Group, user: Option<UserId>) -> bool {
        !g.non_collaborative
            && (matches!(g.context, GroupContext::Account(_))
                || self.group_context_grants(g.context, user, "read"))
    }

    fn non_collab_context_ok(&self, g: &Group, user: Option<UserId>) -> bool {
        g.non_collaborative
            && self.group_context_grants(g.context, user, "read")
            && self.group_context_grants_any(
                g.context,
                user,
                &["manage_tags_add", "manage_tags_manage", "manage_tags_delete"],
            )
    }

    /// `Group#has_member?(user)`
    fn gf_group_has_member(&self, g: &Group, user: UserId) -> bool {
        self.group_memberships(g)
            .any(|gm| gm.accepted() && gm.user == user)
    }

    /// `Group#has_moderator?(user)`
    fn gf_group_has_moderator(&self, g: &Group, user: UserId) -> bool {
        self.group_memberships(g)
            .any(|gm| gm.accepted() && gm.user == user && gm.moderator)
    }

    /// `Group#can_participate?(user)`
    pub(crate) fn gf_group_can_participate(&self, g: &Group, user: UserId) -> bool {
        if g.context == GroupContext::None {
            return false;
        }
        if self.group_category(g).is_some_and(GroupCategory::communities) {
            return true;
        }
        match g.context {
            GroupContext::Course(c) => self.course_enrollment_rows(c).any(|e| {
                e.user == user
                    && !e.deleted()
                    && e.kind != EnrollmentType::StudentView
                    && e.active_by_date()
            }),
            GroupContext::Account(a) => self.associated_with(user, self.root_of(a)),
            GroupContext::None => false,
        }
    }

    /// `Group#can_join?(user)`
    pub(crate) fn group_can_join(&self, g: &Group, user: UserId) -> bool {
        match g.context {
            GroupContext::Course(c) => self
                .course_enrollment_rows(c)
                .any(|e| e.user == user && !e.deleted() && e.kind != EnrollmentType::StudentView),
            _ => self.gf_group_can_participate(g, user),
        }
    }

    /// `Group#free_association?(user)`
    fn group_free_association(&self, g: &Group, user: UserId) -> bool {
        let multi = self
            .group_category(g)
            .is_some_and(GroupCategory::allows_multiple_memberships);
        let join_level = g.join_level.as_deref();
        let auto_or_request = multi
            && matches!(
                join_level,
                Some("parent_context_auto_join" | "parent_context_request")
            );
        auto_or_request || self.group_allow_self_signup(g, user)
    }

    /// `GroupCategory#past_self_signup_end_at?`
    fn past_self_signup_end_at(&self, cat: &GroupCategory) -> bool {
        let GroupContext::Course(c) = cat.context else {
            return false;
        };
        let account = self.facts.courses[&c].account;
        if !self.feature_enabled(account, "self_signup_deadline") {
            return false;
        }
        cat.self_signup_present()
            && cat.self_signup_end_at.is_some_and(|t| t < self.now())
    }

    /// `Group#allow_self_signup?(user)`
    fn group_allow_self_signup(&self, g: &Group, user: UserId) -> bool {
        let Some(cat) = self.group_category(g) else {
            return false;
        };
        if self.past_self_signup_end_at(cat) {
            return false;
        }
        cat.unrestricted_self_signup()
            || (cat.restricted_self_signup() && self.group_has_common_section_with_user(g, user))
    }

    /// `Group#has_common_section_with_user?(user)`
    fn group_has_common_section_with_user(&self, g: &Group, user: UserId) -> bool {
        let GroupContext::Course(c) = g.context else {
            return false;
        };
        // self.users.where(id: context.enrollments.active_or_pending.select(:user_id)) + [user]
        let mut users: Vec<UserId> = self
            .group_memberships(g)
            .filter(|gm| {
                gm.not_deleted()
                    && !self.facts.users.get(&gm.user).is_some_and(|u| u.deleted)
                    && self
                        .course_enrollment_rows(c)
                        .any(|e| e.user == gm.user && e.active_or_pending())
            })
            .map(|gm| gm.user)
            .collect();
        users.push(user);

        let sec_ids = self
            .facts
            .group_facts
            .sections_by_course
            .get(&c)
            .map(Vec::as_slice)
            .unwrap_or(&[]);
        sec_ids.iter().any(|&sec_id| {
            let sec = &self.facts.group_facts.course_sections[&sec_id];
            sec.not_deleted()
                && users.iter().all(|&u| {
                    self.course_enrollment_rows(c).any(|e| {
                        e.course_section == sec_id
                            && e.user == u
                            && e.kind == EnrollmentType::Student
                            && e.active_or_pending()
                    })
                })
        })
    }
}
