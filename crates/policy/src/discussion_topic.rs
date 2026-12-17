//! `DiscussionTopic#set_policy` (app/models/discussion_topic.rb).

use crate::coursework_facts::{DiscussionTopic, GroupContext, OverrideTarget, TopicContext};
use crate::facts::EnrollmentType;
use crate::ids::UserId;
use crate::rules::{Model, ObjKey, Rule};
use crate::Policy;

impl Model for DiscussionTopic {
    fn rules() -> &'static [Rule<DiscussionTopic>] {
        RULES
    }
    fn key(&self) -> ObjKey {
        ObjKey::DiscussionTopic(self.id)
    }
    crate::model_rights!();
}

static RULES: &[Rule<DiscussionTopic>] = &[
    // --- Announcement#set_policy (app/models/announcement.rb, STI subclass) ---
    Rule::Given {
        when: |_, dt, u| dt.is_announcement && dt.user_id.is_some() && dt.user_id == u,
        can: &["update", "read"],
    },
    Rule::Given {
        when: |p, dt, u| {
            dt.is_announcement
                && dt.user_id.is_some()
                && dt.user_id == u
                && !p.topic_comments_disabled(dt)
        },
        can: &["reply"],
    },
    Rule::Given {
        when: |p, dt, u| {
            dt.is_announcement
                && dt.user_id.is_some()
                && dt.user_id == u
                && !p.facts.coursework.topic_has_active_entries.contains(&dt.id)
        },
        can: &["delete"],
    },
    Rule::Given {
        when: |p, dt, u| {
            dt.is_announcement
                && p.grants(dt, u, "read")
                && match dt.context {
                    TopicContext::Group(_) => true,
                    TopicContext::Course(cid) => {
                        let Some(uid) = u else {
                            return false;
                        };
                        let c = p.course(cid);
                        p.grants(c, Some(uid), "read_as_admin") || p.course_includes_user(c, uid)
                    }
                    TopicContext::Other => false,
                }
        },
        can: &["read_replies"],
    },
    Rule::Given {
        when: |p, dt, u| {
            dt.is_announcement
                && p.topic_context_grants(dt, u, "read_announcements")
                && p.topic_visible_for(dt, u)
        },
        can: &["read"],
    },
    Rule::Given {
        when: |p, dt, u| {
            dt.is_announcement
                && p.topic_context_grants(dt, u, "post_to_forum")
                && !dt.locked
                && !p.topic_comments_disabled(dt)
        },
        can: &["reply"],
    },
    Rule::Given {
        when: |p, dt, u| {
            dt.is_announcement
                && matches!(dt.context, TopicContext::Group(_))
                && p.topic_context_grants(dt, u, "create_forum")
        },
        can: &["create"],
    },
    Rule::Given {
        when: |p, dt, u| {
            dt.is_announcement
                && p.topic_context_grants(dt, u, "read_announcements")
                && p.topic_context_grants(dt, u, "moderate_forum")
        },
        can: &["update", "read_as_admin", "delete", "create", "read", "attach"],
    },
    Rule::Given {
        when: |p, dt, u| {
            dt.is_announcement
                && p.topic_context_grants(dt, u, "read_announcements")
                && p.topic_context_grants(dt, u, "moderate_forum")
                && !p.topic_comments_disabled(dt)
        },
        can: &["reply"],
    },
    Rule::Given {
        when: |p, dt, u| {
            dt.is_announcement
                && dt.allow_rating
                && (!dt.only_graders_can_rate || p.topic_context_grants(dt, u, "manage_grades"))
        },
        can: &["rate"],
    },
    // --- DiscussionTopic#set_policy (app/models/discussion_topic.rb) ---
    // Users may have can :read, but should not have access to all the data
    // because the topic is locked_for?(user)
    Rule::Given {
        when: |p, dt, u| !dt.is_announcement && p.topic_visible_for(dt, u),
        can: &["read"],
    },
    Rule::Given {
        when: |p, dt, u| !dt.is_announcement && p.grants(dt, u, "read"),
        can: &["read_replies"],
    },
    Rule::Given {
        when: |p, dt, u| {
            !dt.is_announcement
                && dt.user_id.is_some()
                && dt.user_id == u
                && p.topic_visible_for(dt, u)
                && !p.topic_locked_for(dt, u, true)
                && p.topic_can_participate_in_course(dt, u)
                && !p.topic_comments_disabled(dt)
        },
        can: &["reply"],
    },
    Rule::Given {
        when: |p, dt, u| {
            !dt.is_announcement
                && dt.user_id.is_some()
                && dt.user_id == u
                && p.topic_available_for(dt, u)
                && p.topic_context_user_can_manage_own_posts(dt, u)
                && p.topic_context_grants(dt, u, "participate_as_student")
        },
        can: &["update"],
    },
    Rule::Given {
        when: |p, dt, u| {
            !dt.is_announcement
                && dt.user_id.is_some()
                && dt.user_id == u
                && !p.facts.coursework.topic_has_active_entries.contains(&dt.id)
                && p.topic_available_for(dt, u)
                && dt.root_topic_id.is_none()
                && p.topic_context_user_can_manage_own_posts(dt, u)
                && p.topic_context_grants(dt, u, "participate_as_student")
        },
        can: &["delete"],
    },
    Rule::Given {
        when: |p, dt, u| {
            !dt.is_announcement
                && !p.topic_locked_for(dt, u, true)
                && p.topic_context_grants(dt, u, "post_to_forum")
                && p.topic_visible_for(dt, u)
                && p.topic_can_participate_in_course(dt, u)
                && !p.topic_comments_disabled(dt)
        },
        can: &["reply"],
    },
    Rule::Given {
        when: |p, dt, u| !dt.is_announcement && p.topic_user_can_create(dt, u),
        can: &["create"],
    },
    Rule::Given {
        when: |p, dt, u| {
            !dt.is_announcement && p.topic_user_can_create(dt, u) && p.topic_user_can_duplicate(dt, u)
        },
        can: &["duplicate"],
    },
    Rule::Given {
        when: |p, dt, u| {
            !dt.is_announcement
                && p.topic_context_allow_student_forum_attachments(dt)
                && (p.topic_context_grants(dt, u, "create_forum")
                    || p.topic_context_grants(dt, u, "post_to_forum"))
        },
        can: &["attach"],
    },
    Rule::Given {
        when: |p, dt, _| !dt.is_announcement && p.topic_course_student_reporting(dt),
        can: &["student_reporting"],
    },
    Rule::Given {
        when: |p, dt, u| {
            !dt.is_announcement
                && dt.root_topic_id.is_none()
                && p.topic_context_grants(dt, u, "read_forum")
                && p.topic_context_grants(dt, u, "moderate_forum")
                && p.topic_available_for(dt, u)
        },
        can: &["update", "read_as_admin", "delete", "create", "read", "attach"],
    },
    // Moderators can still modify content even in unavailable topics (*especially* unlocking them)
    Rule::Given {
        when: |p, dt, u| {
            !dt.is_announcement
                && dt.root_topic_id.is_none()
                && p.topic_context_grants(dt, u, "read_forum")
                && p.topic_context_grants(dt, u, "moderate_forum")
        },
        can: &["update", "read_as_admin", "delete", "read", "attach"],
    },
    Rule::Given {
        when: |p, dt, u| {
            !dt.is_announcement
                && dt.root_topic_id.is_none()
                && p.topic_context_grants(dt, u, "read_forum")
                && p.topic_context_grants(dt, u, "view_group_pages")
        },
        can: &["view_group_pages"],
    },
    Rule::Given {
        when: |p, dt, u| {
            !dt.is_announcement
                && dt
                    .root_topic_id
                    .is_some_and(|rt| p.grants(p.cw_topic(rt), u, "read_as_admin"))
        },
        can: &["read_as_admin", "view_group_pages"],
    },
    Rule::Given {
        when: |p, dt, u| {
            !dt.is_announcement
                && dt
                    .root_topic_id
                    .is_some_and(|rt| p.grants(p.cw_topic(rt), u, "delete"))
        },
        can: &["delete"],
    },
    Rule::Given {
        when: |p, dt, u| {
            !dt.is_announcement
                && dt
                    .root_topic_id
                    .is_some_and(|rt| p.grants(p.cw_topic(rt), u, "read"))
        },
        can: &["read"],
    },
    Rule::Given {
        when: |p, dt, u| {
            !dt.is_announcement
                && p.topic_context_grants(dt, u, "moderate_forum")
                && p.topic_context_grants(dt, u, "read_forum")
        },
        can: &["moderate_forum"],
    },
    Rule::Given {
        when: |p, dt, u| {
            !dt.is_announcement
                && dt.allow_rating
                && (!dt.only_graders_can_rate || p.topic_course_grants(dt, u, "manage_grades"))
        },
        can: &["rate"],
    },
    Rule::Given {
        when: |p, dt, u| {
            if dt.is_announcement {
                return false;
            }
            let TopicContext::Course(cid) = dt.context else {
                return false;
            };
            if u.is_none() {
                return false;
            }
            let c = p.course(cid);
            if !p.grants(c, u, "moderate_forum") {
                return false;
            }
            if dt.assignment_id.is_some() {
                p.grants(c, u, "manage_assignments_edit")
            } else {
                p.course_user_is_admin(c, u)
                    || p.cw_account_membership_allows(c, u, None)
                    || !p.visibility_limited_to_course_sections(cid, u)
            }
        },
        can: &["manage_assign_to"],
    },
    Rule::Given {
        when: |p, dt, u| {
            if dt.is_announcement {
                return false;
            }
            let TopicContext::Course(cid) = dt.context else {
                return false;
            };
            if u.is_none() {
                return false;
            }
            let c = p.course(cid);
            if !p.grants(c, u, "create_forum") {
                return false;
            }
            if dt.assignment_id.is_some() {
                p.grants(c, u, "manage_assignments_add")
            } else {
                p.course_user_is_admin(c, u)
                    || p.cw_account_membership_allows(c, u, None)
                    || !p.visibility_limited_to_course_sections(cid, u)
            }
        },
        can: &["create_assign_to"],
    },
];

impl<'a> Policy<'a> {
    pub(crate) fn topic_context_grants(
        &self,
        dt: &DiscussionTopic,
        user: Option<UserId>,
        right: &str,
    ) -> bool {
        match dt.context {
            TopicContext::Course(cid) => self.grants(self.course(cid), user, right),
            TopicContext::Group(gid) => self.group_grants(self.cw_group(gid), user, right),
            TopicContext::Other => false,
        }
    }

    fn topic_course_grants(
        &self,
        dt: &DiscussionTopic,
        user: Option<UserId>,
        right: &str,
    ) -> bool {
        match dt.context {
            TopicContext::Course(cid) => self.grants(self.course(cid), user, right),
            TopicContext::Group(gid) => match self.cw_group(gid).context {
                GroupContext::Course(cid) => self.grants(self.course(cid), user, right),
                GroupContext::Account(aid) => self.grants(self.account(aid), user, right),
                GroupContext::Other => false,
            },
            TopicContext::Other => false,
        }
    }

    /// `DiscussionTopic#for_assignment?`
    fn topic_for_assignment(&self, dt: &DiscussionTopic) -> bool {
        dt.assignment_id
            .and_then(|aid| self.facts.coursework.assignments.get(&aid))
            .and_then(|a| a.submission_types.as_deref())
            .is_some_and(|s| s.contains("discussion_topic"))
    }

    /// `DiscussionTopic#available_for?(user)`
    pub(crate) fn topic_available_for(&self, dt: &DiscussionTopic, user: Option<UserId>) -> bool {
        if !dt.published() {
            return false;
        }
        if dt.is_announcement && dt.locked {
            return false;
        }
        !self.topic_locked_for(dt, user, false)
    }

    /// Effective `(unlock_at, lock_at)` (UTC `NaiveDateTime`) for `user` on `dt`,
    /// applying active assignment/topic overrides.
    pub fn topic_overridden_dates(
        &self,
        dt: &DiscussionTopic,
        user: Option<UserId>,
    ) -> (Option<canvas_db::civil_date::WideTime>, Option<canvas_db::civil_date::WideTime>) {
        if let Some(aid) = dt.assignment_id {
            let a = self.cw_assignment(aid);
            let c = self.course(a.course_id);
            let (u_at, l_at, _) = self.overridden_dates(
                OverrideTarget::Assignment(a.id),
                c,
                user,
                a.unlock_at,
                a.lock_at,
                a.due_at,
                a.only_visible_to_overrides,
                a.group_category_id,
            );
            (u_at.map(Into::into), l_at.map(Into::into))
        } else {
            match dt.context {
                TopicContext::Course(cid) => {
                    let c = self.course(cid);
                    let (u_at, l_at, _) = self.overridden_dates(
                        OverrideTarget::DiscussionTopic(dt.id),
                        c,
                        user,
                        dt.unlock_at,
                        dt.lock_at,
                        None,
                        dt.only_visible_to_overrides,
                        dt.group_category_id,
                    );
                    (u_at.or(dt.delayed_post_at), l_at)
                }
                _ => (dt.unlock_at.or(dt.delayed_post_at), dt.lock_at),
            }
        }
    }

    /// `DiscussionTopic#low_level_locked_for?(user, check_policies:)`
    pub fn topic_locked_for(
        &self,
        dt: &DiscussionTopic,
        user: Option<UserId>,
        check_policies: bool,
    ) -> bool {
        if check_policies && self.grants(dt, user, "read_as_admin") {
            return false;
        }
        let (unlock_at, lock_at, paces) = if let Some(aid) = dt.assignment_id {
            let a = self.cw_assignment(aid);
            let c = self.course(a.course_id);
            let (u_at, l_at, _) = self.overridden_dates(
                OverrideTarget::Assignment(a.id),
                c,
                user,
                a.unlock_at,
                a.lock_at,
                a.due_at,
                a.only_visible_to_overrides,
                a.group_category_id,
            );
            (u_at.map(Into::into), l_at.map(Into::into), self.course_enable_paces(c))
        } else {
            match dt.context {
                TopicContext::Course(cid) => {
                    let c = self.course(cid);
                    let (u_at, l_at, _) = self.overridden_dates(
                        OverrideTarget::DiscussionTopic(dt.id),
                        c,
                        user,
                        dt.unlock_at,
                        dt.lock_at,
                        None,
                        dt.only_visible_to_overrides,
                        dt.group_category_id,
                    );
                    (u_at.or(dt.delayed_post_at), l_at, self.course_enable_paces(c))
                }
                _ => (dt.unlock_at.or(dt.delayed_post_at), dt.lock_at, false),
            }
        };

        if !paces && unlock_at.is_some_and(|t| t > self.now().into()) {
            return true;
        }
        if !paces && lock_at.is_some_and(|t| t < self.now().into()) {
            return true;
        }
        if dt.locked {
            return true;
        }
        if let Some(rt) = dt.root_topic_id {
            return self.topic_locked_for(self.cw_topic(rt), user, check_policies);
        }
        false
    }

    /// `DiscussionTopic#address_book_context_for`. None searches the whole
    /// context. An empty list means the sender sees no target sections.
    pub fn topic_address_book_sections(&self, dt: &DiscussionTopic, user: UserId) -> Option<Vec<i64>> {
        use crate::facts::CourseState;
        let TopicContext::Course(cid) = dt.context else {
            return None;
        };
        let course = self.course(cid);
        if dt.only_visible_to_overrides {
            let overrides = self.all_active_overrides_for(OverrideTarget::DiscussionTopic(dt.id));
            if overrides.iter().all(|o| o.set_type == "CourseSection") {
                let visible = self.course_section_visibility(
                    course, Some(user), &["deleted", "rejected", "inactive"],
                );
                return Some(overrides.iter().filter_map(|o| o.set_id)
                    .filter(|id| visible.as_ref().is_none_or(|ids| ids.contains(id))).collect());
            }
        }
        if !dt.is_section_specific {
            return None;
        }
        // `sections_for` uses actual section membership for everyone
        // except an active instructor with unrestricted privileges.
        let mut ids = self.facts.coursework.topic_section_visibilities
            .get(&dt.id).cloned().unwrap_or_default();
        let enrollments = self.facts.coursework.cw_enrollments.iter()
            .filter(|e| e.user_id == user && e.course_id == cid);
        if !enrollments.clone().any(|e| {
            e.kind.instructor() && e.workflow_state == "active"
                && !e.limit_privileges_to_course_section
                && matches!(course.state, CourseState::Created | CourseState::Claimed | CourseState::Available)
        }) {
            let enrolled: Vec<i64> = enrollments
                .filter(|e| !matches!(e.workflow_state.as_str(), "rejected" | "completed" | "deleted" | "inactive"))
                .map(|e| e.course_section_id).collect();
            ids.retain(|id| enrolled.contains(id));
        }
        Some(ids)
    }

    /// `DiscussionTopic#visible_for?(user)`, for callers that check it apart from `:read`.
    pub fn topic_visible(&self, dt: &DiscussionTopic, user: Option<UserId>) -> bool {
        self.topic_visible_for(dt, user)
    }

    pub(crate) fn topic_visible_for(&self, dt: &DiscussionTopic, user: Option<UserId>) -> bool {
        if dt.user_id.is_some() && dt.user_id == user {
            return true;
        }
        if matches!(dt.context, TopicContext::Other) {
            return false;
        }
        let read_right = if dt.is_announcement {
            "read_announcements"
        } else {
            "read_forum"
        };
        if !self.topic_context_grants(dt, user, read_right) {
            return false;
        }

        if let TopicContext::Course(cid) = dt.context {
            let c = self.course(cid);
            if dt.is_section_specific {
                if let Some(vis_secs) = self.course_section_visibility(
                    c,
                    user,
                    &["deleted", "rejected", "inactive"],
                ) {
                    let topic_secs = self
                        .facts
                        .coursework
                        .topic_section_visibilities
                        .get(&dt.id)
                        .map(Vec::as_slice)
                        .unwrap_or(&[]);
                    if !vis_secs.iter().any(|s| topic_secs.contains(s)) {
                        return false;
                    }
                }
            }

            if !self.topic_visible_to_everyone(dt) && self.course_user_is_instructor(c, user) {
                let sec_ovs: Vec<i64> = self
                    .facts
                    .coursework
                    .overrides
                    .iter()
                    .filter(|o| o.discussion_topic_id == Some(dt.id) && o.set_type == "CourseSection")
                    .filter_map(|o| o.set_id)
                    .collect();
                if let Some(vis_secs) = self.course_section_visibility(
                    c,
                    user,
                    &["deleted", "rejected", "inactive"],
                ) {
                    if !sec_ovs.is_empty() && !vis_secs.iter().any(|s| sec_ovs.contains(s)) {
                        return false;
                    }
                }
            }
        }

        if self.topic_context_grants(dt, user, "manage")
            || self.topic_context_grants(dt, user, "read_as_admin")
        {
            return true;
        }

        if self.topic_for_assignment(dt) {
            if let Some(aid) = dt.assignment_id {
                if !self.assignment_visible_to_user(self.cw_assignment(aid), user) {
                    return false;
                }
            }
        } else if !dt.is_announcement {
            if !self.topic_visible_to_user(dt, user) {
                return false;
            }
        }

        if !dt.published() {
            return false;
        }

        if dt.is_announcement {
            if dt.lock_at.is_some_and(|t| t < self.now().into()) {
                return false;
            }
            if dt.unlock_at.is_some_and(|t| t > self.now().into()) {
                return false;
            }
        }

        true
    }

    /// `DatesOverridable#visible_to_everyone` for DiscussionTopic.
    fn topic_visible_to_everyone(&self, dt: &DiscussionTopic) -> bool {
        let all_ovs = self.all_active_overrides_for(OverrideTarget::DiscussionTopic(dt.id));
        if all_ovs.iter().any(|o| o.set_type == "Course") {
            return true;
        }
        if dt.only_visible_to_overrides || dt.is_section_specific {
            return false;
        }
        let mod_ids = self
            .facts
            .coursework
            .topic_modules
            .get(&dt.id)
            .map(Vec::as_slice)
            .unwrap_or(&[]);
        if mod_ids.is_empty() {
            return true;
        }
        mod_ids
            .iter()
            .any(|m| !all_ovs.iter().any(|o| o.context_module_id == Some(*m)))
    }

    /// `DifferentiableAssignment#visible_to_user?(user)` for an ungraded DiscussionTopic.
    pub fn topic_visible_to_user(&self, dt: &DiscussionTopic, user: Option<UserId>) -> bool {
        if let Some(aid) = dt.assignment_id {
            return self.assignment_visible_to_user(self.cw_assignment(aid), user);
        }
        if self.topic_visible_to_everyone(dt) {
            return true;
        }
        let Some(u) = user else {
            return false;
        };
        let TopicContext::Course(cid) = dt.context else {
            // Group context: DifferentiableAssignment.filter checks group.includes_user?(user)
            return true;
        };
        let c = self.course(cid);
        if self.teacher_or_public_user(u, c) {
            return true;
        }
        let user_ids: Vec<UserId> = if !self.course_user_has_been_observer(c, u) {
            vec![u]
        } else {
            let obs = self.observed_student_ids(cid, u);
            if obs.is_empty() {
                return true;
            }
            let mut v = vec![u];
            v.extend(obs);
            v
        };
        if matches!(dt.workflow_state.as_str(), "deleted" | "unpublished") {
            return false;
        }

        let all_ovs = self.all_active_overrides_for(OverrideTarget::DiscussionTopic(dt.id));
        let mod_ids = self
            .facts
            .coursework
            .topic_modules
            .get(&dt.id)
            .map(Vec::as_slice)
            .unwrap_or(&[]);

        for uid in user_ids {
            let student_enrs: Vec<_> = self
                .facts
                .coursework
                .cw_enrollments
                .iter()
                .filter(|e| {
                    e.course_id == cid
                        && e.user_id == uid
                        && matches!(
                            e.kind,
                            EnrollmentType::Student | EnrollmentType::StudentView
                        )
                        && !matches!(
                            e.workflow_state.as_str(),
                            "deleted" | "rejected" | "inactive"
                        )
                })
                .collect();
            if student_enrs.is_empty() {
                continue;
            }
            let student_secs: Vec<i64> = student_enrs.iter().map(|e| e.course_section_id).collect();

            // Branch 1: everyone
            let mut visible = !dt.only_visible_to_overrides
                && (mod_ids.is_empty()
                    || mod_ids
                        .iter()
                        .any(|m| !all_ovs.iter().any(|o| o.context_module_id == Some(*m))));

            // Branch 2: Section overrides
            if !visible {
                visible = all_ovs.iter().any(|o| {
                    o.set_type == "CourseSection"
                        && !o.unassign_item
                        && o.set_id.is_some_and(|s| student_secs.contains(&s))
                });
            }

            // EXCEPT unassigned section overrides
            if visible {
                let unassigned_sec = all_ovs.iter().any(|o| {
                    o.discussion_topic_id == Some(dt.id)
                        && o.set_type == "CourseSection"
                        && o.unassign_item
                        && o.set_id.is_some_and(|s| student_secs.contains(&s))
                });
                if unassigned_sec {
                    visible = false;
                }
            }

            // Branch 3: Non-collaborative group overrides
            if !visible {
                visible = all_ovs.iter().any(|o| {
                    o.set_type == "Group"
                        && !o.unassign_item
                        && o.set_id.is_some_and(|gid| {
                            self.facts
                                .coursework
                                .groups
                                .get(&gid)
                                .is_some_and(|g| g.non_collaborative)
                                && self.group_has_member(gid, uid)
                        })
                });
            }

            // EXCEPT unassigned non-collaborative group overrides
            if visible {
                let unassigned_grp = all_ovs.iter().any(|o| {
                    o.discussion_topic_id == Some(dt.id)
                        && o.set_type == "Group"
                        && o.unassign_item
                        && o.set_id.is_some_and(|gid| {
                            self.facts
                                .coursework
                                .groups
                                .get(&gid)
                                .is_some_and(|g| g.non_collaborative)
                                && self.group_has_member(gid, uid)
                        })
                });
                if unassigned_grp {
                    visible = false;
                }
            }

            // Branch 4: ADHOC overrides
            if !visible {
                visible = all_ovs.iter().any(|o| {
                    o.set_type == "ADHOC"
                        && !o.unassign_item
                        && self
                            .facts
                            .coursework
                            .override_students
                            .iter()
                            .any(|aos| aos.assignment_override_id == o.id && aos.user_id == uid)
                });
            }

            // EXCEPT unassigned ADHOC overrides
            if visible {
                let unassigned_adhoc = all_ovs.iter().any(|o| {
                    o.discussion_topic_id == Some(dt.id)
                        && o.set_type == "ADHOC"
                        && o.unassign_item
                        && self
                            .facts
                            .coursework
                            .override_students
                            .iter()
                            .any(|aos| aos.assignment_override_id == o.id && aos.user_id == uid)
                });
                if unassigned_adhoc {
                    visible = false;
                }
            }

            // Branch 5: Course override
            if !visible {
                visible = all_ovs.iter().any(|o| {
                    o.discussion_topic_id == Some(dt.id)
                        && o.set_type == "Course"
                        && o.set_id == Some(cid.0)
                });
            }

            if visible {
                return true;
            }
        }
        false
    }

    /// `DiscussionTopic#can_participate_in_course?(user)`
    pub(crate) fn topic_can_participate_in_course(
        &self,
        dt: &DiscussionTopic,
        user: Option<UserId>,
    ) -> bool {
        if let TopicContext::Group(gid) = dt.context {
            let g = self.cw_group(gid);
            if g.deleted() {
                return false;
            }
            if let GroupContext::Course(cid) = g.context {
                let c = self.course(cid);
                return self
                    .course_enrollments(c, user)
                    .any(|e| e.active_by_date())
                    || self.grants(c, user, "read_as_admin");
            }
            return true;
        }
        if let TopicContext::Course(cid) = dt.context {
            let c = self.course(cid);
            return self
                .course_enrollments(c, user)
                .any(|e| e.active_by_date())
                || self.grants(c, user, "read_as_admin");
        }
        true
    }

    /// `DiscussionTopic#comments_disabled?`
    /// `DiscussionTopic#threaded?`: threaded, checkpointed where the
    /// context's account enables `discussion_checkpoints`, or replied to in
    /// threads (`has_threaded_replies?`).
    pub(crate) fn topic_threaded(&self, dt: &DiscussionTopic) -> bool {
        if dt.threaded_or_has_replies {
            return true;
        }
        if !dt.has_checkpoints {
            return false;
        }
        let course = match dt.context {
            TopicContext::Course(cid) => Some(cid),
            TopicContext::Group(gid) => match self.cw_group(gid).context {
                GroupContext::Course(cid) => Some(cid),
                // `Account#discussion_checkpoints_enabled?`
                GroupContext::Account(aid) => return self.feature_enabled(aid, "discussion_checkpoints"),
                GroupContext::Other => None,
            },
            TopicContext::Other => None,
        };
        course.is_some_and(|cid| self.feature_enabled(self.course(cid).account, "discussion_checkpoints"))
    }

    pub(crate) fn topic_comments_disabled(&self, dt: &DiscussionTopic) -> bool {
        if !dt.is_announcement {
            return false;
        }
        match dt.context {
            TopicContext::Course(cid) => self.course_lock_all_announcements(self.course(cid)),
            TopicContext::Group(gid) => match self.cw_group(gid).context {
                GroupContext::Course(cid) => self.course_lock_all_announcements(self.course(cid)),
                GroupContext::Account(aid) => {
                    self.inherited_setting(aid, "lock_all_announcements", false)
                        .0
                }
                GroupContext::Other => false,
            },
            TopicContext::Other => false,
        }
    }

    /// `context.user_can_manage_own_discussion_posts?(user)`
    pub(crate) fn topic_context_user_can_manage_own_posts(
        &self,
        dt: &DiscussionTopic,
        user: Option<UserId>,
    ) -> bool {
        match dt.context {
            TopicContext::Course(cid) => {
                self.course_user_can_manage_own_discussion_posts(self.course(cid), user)
            }
            TopicContext::Group(gid) => match self.cw_group(gid).context {
                GroupContext::Course(cid) => {
                    self.course_user_can_manage_own_discussion_posts(self.course(cid), user)
                }
                _ => true,
            },
            TopicContext::Other => false,
        }
    }

    /// `context.respond_to?(:allow_student_forum_attachments) && context.allow_student_forum_attachments`
    pub(crate) fn topic_context_allow_student_forum_attachments(
        &self,
        dt: &DiscussionTopic,
    ) -> bool {
        match dt.context {
            TopicContext::Course(cid) => self
                .course(cid)
                .settings
                .not_false("allow_student_forum_attachments"),
            TopicContext::Group(gid) => match self.cw_group(gid).context {
                GroupContext::Course(cid) => self
                    .course(cid)
                    .settings
                    .not_false("allow_student_forum_attachments"),
                _ => false,
            },
            TopicContext::Other => false,
        }
    }

    /// `DiscussionTopic#user_can_create(user)`
    fn topic_user_can_create(&self, dt: &DiscussionTopic, user: Option<UserId>) -> bool {
        if dt.is_announcement {
            return false;
        }
        if !(self.topic_context_grants(dt, user, "create_forum")
            || self.topic_context_grants(dt, user, "moderate_forum"))
        {
            return false;
        }
        // context_allows_user_to_create?(user)
        match dt.context {
            TopicContext::Course(cid) => {
                let c = self.course(cid);
                self.grants(c, user, "read_as_admin")
                    || c.settings.not_false("allow_student_discussion_topics")
            }
            _ => true,
        }
    }

    /// `DiscussionTopic#user_can_duplicate(user)`
    fn topic_user_can_duplicate(&self, dt: &DiscussionTopic, user: Option<UserId>) -> bool {
        match dt.context {
            TopicContext::Group(_) => true,
            TopicContext::Course(cid) => {
                let c = self.course(cid);
                self.course_user_is_instructor(c, user) || self.grants(c, user, "read_as_admin")
            }
            TopicContext::Other => false,
        }
    }

    /// `course.student_reporting?`
    fn topic_course_student_reporting(&self, dt: &DiscussionTopic) -> bool {
        match dt.context {
            TopicContext::Course(cid) => self
                .course(cid)
                .settings
                .not_false("allow_student_discussion_reporting"),
            TopicContext::Group(gid) => match self.cw_group(gid).context {
                GroupContext::Course(cid) => self
                    .course(cid)
                    .settings
                    .not_false("allow_student_discussion_reporting"),
                // Account#student_reporting? returns false
                _ => false,
            },
            TopicContext::Other => false,
        }
    }
}
