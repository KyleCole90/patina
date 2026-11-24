//! `Api::V1::DiscussionTopics` (`lib/api/v1/discussion_topics.rb`) and
//! `Api::V1::ExternalFeeds` (`lib/api/v1/external_feeds.rb`) serializers as
//! pure functions over batch-loaded [`DiscussionRows`] and one request's
//! [`Policy`].

use std::collections::{BTreeSet, HashMap, HashSet};

use canvas_db::discussions_store::{
    self as ddb, CourseExtraRow, EntryParticipantRow, EntryRow, ExternalFeedRow, GroupRow,
    RootTopicFieldsRow, SubAssignmentCheckpointRow, TopicParticipantRow, TopicRow,
};
use canvas_policy::coursework_facts::CourseworkScope;
use canvas_policy::enrollment_facts::GroupScope;
use canvas_policy::facts::Settings;
use canvas_policy::files_facts::FilesScope;
use canvas_policy::ids::{AccountId, CourseId, UserId};
use chrono::NaiveDateTime;
use serde_json::{Map, Value, json};

use crate::assignment::{
    AssignmentArgs, AssignmentNeed, AssignmentRows, AssignmentView, api_user_content,
};
use crate::attachment::{
    AttachmentNeed, AttachmentOpts, AttachmentRows, AttachmentUrlOpts, attachment_json,
};
use crate::locked_for::{LockInfo, lock_explanation, locked_json};
use crate::{Json, Need, Rows, Unported, View, opt, time};

/// What a discussion topic / entry serializer batch needs loaded.
#[derive(Clone, Debug, Default)]
pub struct DiscussionNeed {
    pub course: Option<i64>,
    pub group: Option<i64>,
    pub topics: Vec<i64>,
    pub entries: Vec<i64>,
    pub viewer: Option<i64>,
    pub include_assignment: bool,
    pub include_sections: bool,
    pub include_sections_user_count: bool,
    pub include_subentries: bool,
    pub include_root_topic_fields: bool,
    /// `true` when called via `discussion_topics_api_json` (uses `DISTINCT user_id` for `user_count`
    /// and preloads `can_unpublish` across the batch); `false` for single `discussion_topic_api_json`.
    pub batch_mode: bool,
    pub include_context_enrollment_feed_code: bool,
}

/// Preloaded rows for discussion topic & entry serialization.
#[derive(Default)]
pub struct DiscussionRows {
    pub base: Rows,
    pub assignments: AssignmentRows,
    pub attachments: AttachmentRows,
    pub topics: HashMap<i64, TopicRow>,
    pub entries: HashMap<i64, EntryRow>,
    pub root_topic_fields: HashMap<i64, RootTopicFieldsRow>,
    /// `topic_id` -> viewer's `DiscussionTopicParticipant` row (covers both requested topics and child topics).
    pub topic_participants: HashMap<i64, TopicParticipantRow>,
    /// `entry_id` -> viewer's `DiscussionEntryParticipant` row.
    pub entry_participants: HashMap<i64, EntryParticipantRow>,
    /// `root_topic_id` -> `Vec<(child_topic_id, group_id)>` (active).
    pub child_topics: HashMap<i64, Vec<(i64, i64)>>,
    /// `topic_id` -> active entry count.
    pub subentry_counts: HashMap<i64, i64>,
    /// `topic_id` -> active `course_section_id`s.
    pub topic_sections: HashMap<i64, Vec<i64>>,
    /// `course_section_id` -> active/pending non-fake enrollment count.
    pub section_user_counts: HashMap<i64, i64>,
    /// `course_id` -> active/pending non-fake user/enrollment count.
    pub context_user_counts: HashMap<i64, i64>,
    /// Assignment IDs with real student submissions.
    pub assignment_ids_with_subs: HashSet<i64>,
    /// Topic IDs (including roots via children) with real student entries.
    pub topic_ids_with_student_entries: HashSet<i64>,
    /// `topic_id` -> user_ids who have posted active entries.
    pub topic_active_poster_ids: HashMap<i64, HashSet<i64>>,
    /// `topic_id` -> user_ids who have posted any entries (for `posters` in `subscribed?`).
    pub topic_all_poster_ids: HashMap<i64, HashSet<i64>>,
    /// `course_id` -> active admin enrollment user_ids (`Teacher`/`Ta`/`Designer`).
    pub course_admin_ids: HashMap<i64, HashSet<i64>>,
    /// Viewer's active group_ids.
    pub viewer_group_ids: HashSet<i64>,
    /// `course_id` -> viewer's active observed student_ids.
    pub viewer_observed_students: HashMap<i64, Vec<i64>>,
    /// `assignment_id` -> active sub-assignment checkpoints.
    pub sub_assignments: HashMap<i64, Vec<SubAssignmentCheckpointRow>>,
    /// `root_entry_id` -> up to 11 newest active replies.
    pub recent_replies: HashMap<i64, Vec<EntryRow>>,
    pub groups: HashMap<i64, GroupRow>,
    pub courses_extra: HashMap<i64, CourseExtraRow>,
    /// `course_id` -> viewer's enrollment UUID for `podcast_url`.
    pub context_enrollment_uuids: HashMap<i64, String>,
    /// Topics that have active ungraded `assignment_overrides`.
    pub topics_with_ungraded_overrides: HashSet<i64>,
    /// Topics that have active `context_module` `content_tags`.
    pub topics_with_module_tags: HashSet<i64>,
    pub has_brand_overrides: bool,
}

fn uniq(ids: impl IntoIterator<Item = i64>) -> Vec<i64> {
    ids.into_iter().collect::<BTreeSet<_>>().into_iter().collect()
}

impl DiscussionRows {
    pub async fn load(
        pool: &canvas_db::PgPool,
        need: &DiscussionNeed,
        domain_root: i64,
        now: NaiveDateTime,
    ) -> Result<DiscussionRows, canvas_db::Error> {
        let mut r = DiscussionRows::default();

        // 1. Load requested entries + recent replies if subentries needed.
        let entry_ids = uniq(need.entries.iter().copied());
        let mut entries = ddb::entries_by_ids(pool, &entry_ids).await?;
        if need.include_subentries {
            let root_entry_ids = uniq(
                entries
                    .iter()
                    .filter(|e| e.root_entry_id.is_none())
                    .map(|e| e.id),
            );
            let replies = ddb::recent_replies_for_root_entries(pool, &root_entry_ids).await?;
            for rep in replies {
                if let Some(reid) = rep.root_entry_id {
                    r.recent_replies.entry(reid).or_default().push(rep.clone());
                }
                entries.push(rep);
            }
        }
        let all_entry_ids = uniq(entries.iter().map(|e| e.id));

        // 2. Load requested topics + any root topics + topics referenced by entries.
        let mut topic_ids = uniq(
            need.topics
                .iter()
                .copied()
                .chain(entries.iter().filter_map(|e| e.discussion_topic_id)),
        );
        let mut topics = ddb::topics_by_ids(pool, &topic_ids).await?;
        let root_ids = uniq(topics.iter().filter_map(|t| t.root_topic_id));
        if !root_ids.is_empty() {
            let missing_roots: Vec<i64> = root_ids
                .iter()
                .copied()
                .filter(|id| !topic_ids.contains(id))
                .collect();
            if !missing_roots.is_empty() {
                let extra = ddb::topics_by_ids(pool, &missing_roots).await?;
                topics.extend(extra);
                topic_ids = uniq(topics.iter().map(|t| t.id));
            }
            if need.include_root_topic_fields {
                for rf in ddb::root_topic_fields(pool, &root_ids).await? {
                    r.root_topic_fields.insert(rf.id, rf);
                }
            }
        }

        // 3. Child topics for root topics (group discussions).
        let group_root_ids = uniq(
            topics
                .iter()
                .filter(|t| t.root_topic())
                .map(|t| t.id),
        );
        let mut child_topic_ids = Vec::new();
        for (rt, cid, gid) in ddb::child_topics_for_roots(pool, &group_root_ids).await? {
            r.child_topics.entry(rt).or_default().push((cid, gid));
            child_topic_ids.push(cid);
        }

        // 4. Discover groups & courses.
        let mut group_ids = uniq(
            need.group
                .into_iter()
                .chain(
                    topics
                        .iter()
                        .filter(|t| t.context_type == "Group")
                        .map(|t| t.context_id),
                )
                .chain(
                    r.child_topics
                        .values()
                        .flatten()
                        .map(|(_, gid)| *gid),
                ),
        );
        let groups = ddb::groups_by_ids(pool, &group_ids).await?;
        let course_ids = uniq(
            need.course
                .into_iter()
                .chain(
                    topics
                        .iter()
                        .filter(|t| t.context_type == "Course")
                        .map(|t| t.context_id),
                )
                .chain(
                    groups
                        .iter()
                        .filter(|g| g.context_type == "Course")
                        .map(|g| g.context_id),
                ),
        );
        for g in groups {
            group_ids.push(g.id);
            r.groups.insert(g.id, g);
        }
        for c in ddb::courses_extra_by_ids(pool, &course_ids).await? {
            r.courses_extra.insert(c.id, c);
        }

        // 5. Subentry counts, section visibilities, poster ids, admin ids, ungraded overrides, module tags.
        for (tid, cnt) in ddb::subentry_counts_by_topic(pool, &topic_ids).await? {
            r.subentry_counts.insert(tid, cnt);
        }
        let mut section_ids = Vec::new();
        for (tid, sid) in ddb::section_visibilities_for_topics(pool, &topic_ids).await? {
            r.topic_sections.entry(tid).or_default().push(sid);
            section_ids.push(sid);
        }
        section_ids = uniq(section_ids);

        if need.include_sections_user_count {
            if !section_ids.is_empty() {
                for (sid, cnt) in ddb::section_user_counts(pool, &section_ids).await? {
                    r.section_user_counts.insert(sid, cnt);
                }
            }
            for &cid in &course_ids {
                let cnt = ddb::course_user_count(pool, cid, need.batch_mode).await?;
                r.context_user_counts.insert(cid, cnt);
            }
        }

        for (tid, uid) in ddb::topic_poster_ids(pool, &topic_ids).await? {
            r.topic_active_poster_ids.entry(tid).or_default().insert(uid);
        }
        let all_topic_and_child_ids = uniq(
            topic_ids
                .iter()
                .copied()
                .chain(child_topic_ids.iter().copied()),
        );
        for (tid, uid) in ddb::topic_all_entry_user_ids(pool, &all_topic_and_child_ids).await? {
            r.topic_all_poster_ids.entry(tid).or_default().insert(uid);
        }
        for (cid, uid) in ddb::course_admin_user_ids(pool, &course_ids).await? {
            r.course_admin_ids.entry(cid).or_default().insert(uid);
        }

        // 6. can_unpublish / checkpoints / ungraded overrides / module tags.
        let asg_ids = uniq(
            topics
                .iter()
                .filter(|t| !t.is_announcement())
                .filter_map(|t| t.assignment_id),
        );
        r.assignment_ids_with_subs = ddb::assignment_ids_with_submissions(pool, &asg_ids)
            .await?
            .into_iter()
            .collect();
        r.topic_ids_with_student_entries =
            ddb::topic_ids_with_student_entries(pool, &topic_ids, !need.batch_mode)
                .await?
                .into_iter()
                .collect();
        for sa in ddb::sub_assignments_for_assignments(pool, &asg_ids).await? {
            r.sub_assignments
                .entry(sa.parent_assignment_id)
                .or_default()
                .push(sa);
        }
        let ungraded_topic_ids: Vec<i64> = topics
            .iter()
            .filter(|t| t.assignment_id.is_none() && !t.is_announcement() && t.context_type == "Course")
            .map(|t| t.id)
            .collect();
        r.topics_with_ungraded_overrides =
            ddb::topics_with_ungraded_overrides(pool, &ungraded_topic_ids)
                .await?
                .into_iter()
                .collect();
        let lockable_topic_ids: Vec<i64> = topics
            .iter()
            .filter(|t| t.could_be_locked)
            .map(|t| t.id)
            .collect();
        r.topics_with_module_tags = ddb::topics_with_module_tags(pool, &lockable_topic_ids)
            .await?
            .into_iter()
            .collect();

        // 7. Viewer-specific rows: topic_participants, entry_participants, groups, observers, enrollment uuid.
        if let Some(vid) = need.viewer {
            for tp in ddb::topic_participants_for_user(pool, &all_topic_and_child_ids, vid).await? {
                r.topic_participants.insert(tp.discussion_topic_id, tp);
            }
            for ep in ddb::entry_participants_for_user(pool, &all_entry_ids, vid).await? {
                r.entry_participants.insert(ep.discussion_entry_id, ep);
            }
            r.viewer_group_ids = ddb::user_active_group_ids(pool, vid)
                .await?
                .into_iter()
                .collect();
            for (cid, aid) in ddb::user_observer_associated_ids(pool, vid, &course_ids).await? {
                r.viewer_observed_students
                    .entry(cid)
                    .or_default()
                    .push(aid);
            }
            if need.include_context_enrollment_feed_code {
                for &cid in &course_ids {
                    if let Some(u) = ddb::context_enrollment_uuid(pool, cid, vid).await? {
                        r.context_enrollment_uuids.insert(cid, u);
                    }
                }
            }
        }

        // 8. Attachments (for topics & entries).
        let att_ids = uniq(
            topics
                .iter()
                .filter_map(|t| t.attachment_id)
                .chain(entries.iter().filter_map(|e| e.attachment_id)),
        );
        if !att_ids.is_empty() {
            r.attachments = AttachmentRows::load(
                pool,
                &AttachmentNeed {
                    attachments: att_ids,
                    now: Some(now),
                    ..AttachmentNeed::default()
                },
                domain_root,
            )
            .await?;
        }

        // 9. Assignments (when include_assignment is true and any topic has an assignment).
        if need.include_assignment && !asg_ids.is_empty() {
            r.assignments = AssignmentRows::load(
                pool,
                &AssignmentNeed {
                    course: need.course,
                    assignments: asg_ids.clone(),
                    viewer: need.viewer,
                    include_needs_grading: true,
                    ..AssignmentNeed::default()
                },
                domain_root,
                now,
            )
            .await?;
        }

        // 10. Base Rows (users, sections, courses, accounts for user_display_json / section_json).
        let user_ids = uniq(
            need.viewer
                .into_iter()
                .chain(topics.iter().filter_map(|t| t.user_id))
                .chain(entries.iter().filter_map(|e| e.user_id))
                .chain(entries.iter().filter_map(|e| e.editor_id)),
        );
        let base_need = Need {
            course: need.course.or_else(|| course_ids.first().copied()),
            users: user_ids,
            sections: if need.include_sections {
                section_ids
            } else {
                vec![]
            },
            section_counts: false,
            viewer: need.viewer,
            ..Need::default()
        };
        r.base = Rows::load(pool, &base_need, domain_root).await?;
        // Ensure all referenced courses & accounts are present in r.base for section_json / user_display_json.
        let missing_courses: Vec<i64> = course_ids
            .iter()
            .copied()
            .filter(|cid| !r.base.courses.contains_key(cid))
            .collect();
        if !missing_courses.is_empty() {
            for c in canvas_db::serializer_rows::courses(pool, &missing_courses).await? {
                let settings = Settings::parse(c.settings.as_deref());
                r.base.courses.insert(c.id, crate::Course { row: c, settings });
            }
        }
        r.has_brand_overrides = ddb::has_brand_overrides(pool).await?;

        for t in topics {
            r.topics.insert(t.id, t);
        }
        for e in entries {
            r.entries.insert(e.id, e);
        }

        Ok(r)
    }

    pub fn policy_scopes(
        &self,
        viewer: Option<i64>,
        domain_root: i64,
    ) -> (GroupScope, CourseworkScope, FilesScope) {
        let mut gscope = self.base.policy_scope(viewer, domain_root);
        let (asg_g, asg_cw) = self.assignments.policy_scopes(viewer, domain_root);
        let fscope = self.attachments.policy_scope(viewer, domain_root);

        let mut users: BTreeSet<i64> = gscope.users.iter().map(|u| u.0).collect();
        users.extend(asg_g.users.iter().map(|u| u.0));
        users.extend(fscope.users.iter().map(|u| u.0));
        if let Some(v) = viewer {
            users.insert(v);
        }
        for t in self.topics.values() {
            if let Some(u) = t.user_id {
                users.insert(u);
            }
        }

        let mut courses: BTreeSet<i64> = gscope.courses.iter().map(|c| c.0).collect();
        courses.extend(asg_g.courses.iter().map(|c| c.0));
        courses.extend(fscope.courses.iter().map(|c| c.0));
        courses.extend(self.courses_extra.keys().copied());

        let mut accounts: BTreeSet<i64> = gscope.accounts.iter().map(|a| a.0).collect();
        accounts.extend(asg_g.accounts.iter().map(|a| a.0));
        accounts.extend(fscope.accounts.iter().map(|a| a.0));
        accounts.insert(domain_root);
        for c in self.courses_extra.values() {
            accounts.insert(c.account_id);
            accounts.insert(c.root_account_id);
        }
        for g in self.groups.values() {
            accounts.insert(g.account_id);
            accounts.insert(g.root_account_id);
        }

        let mut groups: BTreeSet<i64> = gscope.groups.into_iter().collect();
        groups.extend(asg_g.groups);
        groups.extend(fscope.groups.iter().copied());
        groups.extend(self.groups.keys().copied());

        let mut course_sections: BTreeSet<i64> = gscope.course_sections.into_iter().collect();
        course_sections.extend(asg_g.course_sections);
        for sids in self.topic_sections.values() {
            course_sections.extend(sids.iter().copied());
        }

        gscope.users = users.into_iter().map(UserId).collect();
        gscope.courses = courses.into_iter().map(CourseId).collect();
        gscope.accounts = accounts.into_iter().map(AccountId).collect();
        gscope.groups = groups.into_iter().collect();
        gscope.course_sections = course_sections.into_iter().collect();

        let mut cw_asgs: BTreeSet<i64> = asg_cw.assignments.into_iter().collect();
        for t in self.topics.values() {
            if let Some(aid) = t.assignment_id {
                cw_asgs.insert(aid);
            }
        }
        let mut cw_topics: BTreeSet<i64> = asg_cw.discussion_topics.into_iter().collect();
        cw_topics.extend(self.topics.keys().copied());
        for kids in self.child_topics.values() {
            for (cid, _) in kids {
                cw_topics.insert(*cid);
            }
        }
        let cw_entries: Vec<i64> = self.entries.keys().copied().collect();

        let cw = CourseworkScope {
            assignments: cw_asgs.into_iter().collect(),
            submissions: asg_cw.submissions,
            discussion_topics: cw_topics.into_iter().collect(),
            discussion_entries: cw_entries,
        };

        (gscope, cw, fscope)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ContextKind {
    Course(i64),
    Group(i64),
}

#[derive(Clone, Debug)]
pub struct TopicArgs {
    /// `@context` if specified (e.g. `Course(id)` or `Group(id)`), or `None` to use `topic.context`.
    pub context: Option<ContextKind>,
    pub user_can_moderate: Option<bool>,
    pub skip_permissions: bool,
    pub include_assignment: bool,
    pub exclude_assignment_description: bool,
    pub include_all_dates: bool,
    pub override_dates: bool,
    pub include_overrides: bool,
    pub include_sections: bool,
    pub include_sections_user_count: bool,
    pub include_context_code: bool,
    pub include_usage_rights: bool,
    pub exclude_messages: bool,
    pub plain_messages: bool,
    pub text_only: bool,
    pub include_root_topic_fields: bool,
    pub batch_mode: bool,
    pub no_avatar_fallback: bool,
}

impl Default for TopicArgs {
    fn default() -> Self {
        Self {
            context: None,
            user_can_moderate: None,
            skip_permissions: false,
            include_assignment: true,
            exclude_assignment_description: false,
            include_all_dates: false,
            override_dates: true,
            include_overrides: false,
            include_sections: false,
            include_sections_user_count: false,
            include_context_code: false,
            include_usage_rights: false,
            exclude_messages: false,
            plain_messages: false,
            text_only: false,
            include_root_topic_fields: false,
            batch_mode: false,
            no_avatar_fallback: false,
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub struct EntryArgs {
    pub context: ContextKind,
    pub include_user_name: bool,
    pub include_subentries: bool,
    pub include_display_user: bool,
    pub include_read_state: bool,
    pub placeholder_host: bool,
    pub no_avatar_fallback: bool,
}

impl EntryArgs {
    pub fn default_for(context: ContextKind) -> Self {
        Self {
            context,
            include_user_name: true,
            include_subentries: true,
            include_display_user: true,
            include_read_state: true,
            placeholder_host: false,
            no_avatar_fallback: false,
        }
    }
}

pub struct DiscussionView<'a> {
    pub view: &'a View<'a>,
    pub rows: &'a DiscussionRows,
    pub encryption_key: &'a str,
    pub jwt_key: &'a str,
}

impl<'a> DiscussionView<'a> {
    fn me(&self) -> Option<UserId> {
        self.view.viewer.map(UserId)
    }

    fn now(&self) -> NaiveDateTime {
        self.view.p.now()
    }

    fn topic_row(&self, id: i64) -> &TopicRow {
        self.rows
            .topics
            .get(&id)
            .unwrap_or_else(|| panic!("discussion_topic {id} not loaded"))
    }

    fn entry_row(&self, id: i64) -> &EntryRow {
        self.rows
            .entries
            .get(&id)
            .unwrap_or_else(|| panic!("discussion_entry {id} not loaded"))
    }

    fn topic_context(&self, t: &TopicRow) -> Result<ContextKind, Unported> {
        match t.context_type.as_str() {
            "Course" => Ok(ContextKind::Course(t.context_id)),
            "Group" => Ok(ContextKind::Group(t.context_id)),
            _ => Err(Unported("discussion topic non-course/group context")),
        }
    }

    fn context_grants(&self, ctx: ContextKind, right: &str) -> bool {
        match ctx {
            ContextKind::Course(cid) => self.view.course_can(cid, right),
            ContextKind::Group(gid) => {
                if let Some(g) = self.view.p.facts.group_facts.groups.get(&gid) {
                    self.view.p.grants(g, self.me(), right)
                } else {
                    false
                }
            }
        }
    }

    fn topic_grants(&self, topic_id: i64, right: &str) -> bool {
        let dt = &self.view.p.facts.coursework.discussion_topics[&topic_id];
        self.view.p.grants(dt, self.me(), right)
    }

    fn topic_course_id(&self, t: &TopicRow) -> Option<i64> {
        match t.context_type.as_str() {
            "Course" => Some(t.context_id),
            "Group" => self
                .rows
                .groups
                .get(&t.context_id)
                .filter(|g| g.context_type == "Course")
                .map(|g| g.context_id),
            _ => None,
        }
    }

    fn inherited_bool_setting(&self, account_id: i64, key: &str, default: bool) -> bool {
        let mut chain = Vec::new();
        let mut cur = Some(account_id);
        while let Some(aid) = cur {
            chain.push(aid);
            cur = self
                .view
                .rows
                .accounts
                .get(&aid)
                .and_then(|a| a.row.parent_account_id);
        }
        let mut val = default;
        for aid in chain.into_iter().rev() {
            let Some(acc) = self.view.rows.accounts.get(&aid) else {
                continue;
            };
            if let Some((v, locked)) = acc.settings.inheritable(key) {
                val = v;
                if locked {
                    return val;
                }
            }
        }
        val
    }

    fn course_lock_all_announcements(&self, course_id: i64) -> bool {
        let Some(c) = self.rows.courses_extra.get(&course_id) else {
            return false;
        };
        if self.inherited_bool_setting(c.account_id, "lock_all_announcements", false) {
            return true;
        }
        let cs = Settings::parse(c.settings.as_deref());
        if cs.get("lock_all_announcements").is_some() {
            return cs.truthy("lock_all_announcements");
        }
        false
    }

    fn topic_comments_disabled(&self, t: &TopicRow) -> bool {
        if !t.is_announcement() {
            return false;
        }
        match t.context_type.as_str() {
            "Course" => self.course_lock_all_announcements(t.context_id),
            "Group" => {
                let Some(g) = self.rows.groups.get(&t.context_id) else {
                    return false;
                };
                match g.context_type.as_str() {
                    "Course" => self.course_lock_all_announcements(g.context_id),
                    "Account" => self.inherited_bool_setting(g.context_id, "lock_all_announcements", false),
                    _ => false,
                }
            }
            _ => false,
        }
    }

    pub fn require_initial_post(&self, t: &TopicRow) -> bool {
        if t.require_initial_post {
            return true;
        }
        if let Some(rt) = t.root_topic_id {
            if let Some(root) = self.rows.topics.get(&rt) {
                return root.require_initial_post;
            }
        }
        false
    }

    pub fn user_can_see_posts(&self, t: &TopicRow, associated_user_ids: &[i64]) -> bool {
        let Some(vid) = self.view.viewer else {
            return false;
        };
        if !self.require_initial_post(t) || self.topic_grants(t.id, "read_as_admin") {
            return true;
        }
        let posters = self.rows.topic_active_poster_ids.get(&t.id);
        let admins = self
            .topic_course_id(t)
            .and_then(|cid| self.rows.course_admin_ids.get(&cid));
        let check = |uid: i64| {
            posters.is_some_and(|s| s.contains(&uid)) || admins.is_some_and(|s| s.contains(&uid))
        };
        check(vid) || associated_user_ids.iter().copied().any(check)
    }

    pub fn initial_post_required(&self, t: &TopicRow) -> bool {
        if !self.require_initial_post(t) {
            return false;
        }
        let assoc = self
            .topic_course_id(t)
            .and_then(|cid| self.rows.viewer_observed_students.get(&cid))
            .map(Vec::as_slice)
            .unwrap_or(&[]);
        !self.user_can_see_posts(t, assoc)
    }

    fn child_topic_for_viewer(&self, t: &TopicRow) -> Option<i64> {
        if t.context_type != "Course" {
            return None;
        }
        let children = self.rows.child_topics.get(&t.id)?;
        children
            .iter()
            .find(|(_, gid)| self.rows.viewer_group_ids.contains(gid))
            .map(|(cid, _)| *cid)
    }

    pub fn subscription_hold(&self, t: &TopicRow) -> Option<&'static str> {
        if t.is_announcement() {
            return Some("topic_is_announcement");
        }
        let _vid = self.view.viewer?;
        if self.initial_post_required(t) {
            return Some("initial_post_required");
        }
        if t.root_topic() && self.child_topic_for_viewer(t).is_none() {
            return Some("not_in_group_set");
        }
        if t.context_type == "Group" && !self.rows.viewer_group_ids.contains(&t.context_id) {
            return Some("not_in_group");
        }
        None
    }

    fn subscribed(&self, t: &TopicRow) -> bool {
        let Some(vid) = self.view.viewer else {
            return false;
        };
        let mut participant: Option<&TopicParticipantRow> = None;
        if t.root_topic() {
            if let Some(children) = self.rows.child_topics.get(&t.id) {
                for (cid, _) in children {
                    if let Some(tp) = self.rows.topic_participants.get(cid) {
                        participant = Some(tp);
                        break;
                    }
                }
            }
        }
        if participant.is_none() {
            participant = self.rows.topic_participants.get(&t.id);
        }
        if let Some(tp) = participant {
            match tp.subscribed {
                Some(b) => b,
                None => {
                    let pt = self.rows.topics.get(&tp.discussion_topic_id).unwrap_or(t);
                    let is_author = pt.user_id == Some(vid);
                    let is_poster = self
                        .rows
                        .topic_all_poster_ids
                        .get(&pt.id)
                        .is_some_and(|s| s.contains(&vid));
                    (is_author || is_poster) && self.subscription_hold(pt).is_none()
                }
            }
        } else {
            t.user_id == Some(vid) && self.subscription_hold(t).is_none()
        }
    }

    fn can_unpublish(&self, t: &TopicRow) -> bool {
        if t.is_announcement() {
            return false;
        }
        if let Some(aid) = t.assignment_id {
            !self.rows.assignment_ids_with_subs.contains(&aid)
        } else {
            !self.rows.topic_ids_with_student_entries.contains(&t.id)
        }
    }

    fn checkpoints(&self, t: &TopicRow) -> bool {
        if t.is_announcement() {
            return false;
        }
        t.assignment_id
            .and_then(|aid| self.rows.sub_assignments.get(&aid))
            .is_some_and(|v| !v.is_empty())
    }

    fn can_lock(&self, t: &TopicRow) -> bool {
        let now = self.now();
        if !t.is_announcement() {
            if let Some(aid) = t.assignment_id {
                if let Some(a) = self.rows.assignments.assignments.get(&aid) {
                    if a.due_at.is_some_and(|d| d > now) {
                        return false;
                    }
                } else if let Some(a) = self.view.p.facts.coursework.assignments.get(&aid) {
                    if a.due_at.is_some_and(|d| d > now) {
                        return false;
                    }
                }
                if let Some(subs) = self.rows.sub_assignments.get(&aid) {
                    for sa in subs {
                        if matches!(
                            sa.sub_assignment_tag.as_deref(),
                            Some("reply_to_topic" | "reply_to_entry")
                        ) && sa.due_at.is_some_and(|d| d > now)
                        {
                            return false;
                        }
                    }
                }
            }
        }
        true
    }

    fn user_name(&self, t: &TopicRow) -> Option<String> {
        let uid = t.user_id?;
        if t.anonymous() {
            // `return nil if anonymous? && !context.user_is_instructor?(user)`
            let is_instructor = self
                .topic_course_id(t)
                .and_then(|cid| self.rows.course_admin_ids.get(&cid))
                .is_some_and(|s| s.contains(&uid));
            if !is_instructor {
                return None;
            }
        }
        self.view
            .rows
            .users
            .get(&uid)
            .and_then(|u| u.name.clone())
    }

    fn course_paces_enabled(&self, course_id: i64) -> bool {
        self.rows
            .courses_extra
            .get(&course_id)
            .map(|c| Settings::parse(c.settings.as_deref()).truthy("enable_course_paces"))
            .unwrap_or(false)
    }

    /// `DiscussionTopic#low_level_locked_for?(user, check_policies:, deep_check_if_needed:)`
    pub fn topic_lock_info(
        &self,
        topic_id: i64,
        check_policies: bool,
    ) -> Result<Option<LockInfo>, Unported> {
        if check_policies && self.topic_grants(topic_id, "read_as_admin") {
            return Ok(None);
        }
        let t = self.topic_row(topic_id);
        let now = self.now();
        let paced = if t.context_type == "Course" {
            self.course_paces_enabled(t.context_id)
        } else {
            false
        };

        // Determine overridden unlock_at / lock_at
        let (unlock_at, lock_at) = if !t.is_announcement() && t.assignment_id.is_some() {
            let aid = t.assignment_id.unwrap();
            let has_ov = self
                .view
                .p
                .facts
                .coursework
                .overrides
                .iter()
                .any(|o| o.assignment_id == Some(aid));
            if has_ov {
                if check_policies {
                    if let Some(asg) = self.rows.assignments.assignments.get(&aid) {
                        let asg_view = AssignmentView {
                            view: self.view,
                            rows: &self.rows.assignments,
                            encryption_key: self.encryption_key,
                            jwt_key: self.jwt_key,
                        };
                        if let Some(mut li) = asg_view.assignment_lock_info(asg)? {
                            li.asset_string = t.asset_string();
                            return Ok(Some(li));
                        }
                        if t.locked {
                            return Ok(Some(LockInfo {
                                asset_string: t.asset_string(),
                                unlock_at: None,
                                lock_at: None,
                                can_view: Some(true),
                                context_module: None,
                                manually_locked: None,
                                missing_permission: None,
                            }));
                        }
                        if let Some(rt) = t.root_topic_id {
                            return self.topic_lock_info(rt, check_policies);
                        }
                        return Ok(None);
                    }
                }
                // Delegate date resolution to policy's exact override logic when overrides exist
                return Err(Unported("discussion_topic lock_info with assignment overrides"));
            }
            if let Some(a) = self.view.p.facts.coursework.assignments.get(&aid) {
                (a.unlock_at, a.lock_at)
            } else {
                (t.effective_delayed_post_at(), t.lock_at)
            }
        } else {
            if self.rows.topics_with_ungraded_overrides.contains(&t.id) {
                return Err(Unported("discussion_topic lock_info with ungraded overrides"));
            }
            (t.effective_delayed_post_at(), t.lock_at)
        };

        let asset_string = t.asset_string();
        if !paced && unlock_at.is_some_and(|u| u > now) {
            return Ok(Some(LockInfo {
                asset_string,
                unlock_at,
                lock_at: None,
                can_view: None,
                context_module: None,
                manually_locked: None,
                missing_permission: None,
            }));
        }
        if !paced && lock_at.is_some_and(|l| l < now) {
            return Ok(Some(LockInfo {
                asset_string,
                unlock_at: None,
                lock_at,
                can_view: Some(true),
                context_module: None,
                manually_locked: None,
                missing_permission: None,
            }));
        }
        if t.could_be_locked && self.rows.topics_with_module_tags.contains(&t.id) {
            return Err(Unported("discussion_topic locked_by_module_item"));
        }
        if t.locked {
            return Ok(Some(LockInfo {
                asset_string,
                unlock_at: None,
                lock_at: None,
                can_view: Some(true),
                context_module: None,
                manually_locked: None,
                missing_permission: None,
            }));
        }
        if let Some(rt) = t.root_topic_id {
            return self.topic_lock_info(rt, check_policies);
        }
        Ok(None)
    }

    fn user_display_for_context(
        &self,
        user_id: Option<i64>,
        ctx: ContextKind,
        no_avatar_fallback: bool,
    ) -> Result<Value, Unported> {
        let Some(uid) = user_id else {
            return Ok(Value::Object(Map::new()));
        };
        let Some(u) = self.view.rows.users.get(&uid) else {
            return Ok(Value::Object(Map::new()));
        };
        let mut m = match ctx {
            ContextKind::Course(cid) => self.view.user_display_json(uid, Some(cid), &[])?,
            ContextKind::Group(gid) => {
                let mut m = self.view.user_display_json(uid, None, &[])?;
                m.insert(
                    "html_url".into(),
                    format!("{}/groups/{gid}/users/{uid}", self.view.origin).into(),
                );
                m
            }
        };
        if no_avatar_fallback && u.avatar_image_url.is_none() {
            m.insert("avatar_image_url".into(), Value::Null);
        }
        Ok(Value::Object(m))
    }

    fn podcast_url(&self, t: &TopicRow, ctx: ContextKind) -> Result<Value, Unported> {
        if !t.podcast_enabled {
            return Ok(Value::Null);
        }
        let code = match ctx {
            ContextKind::Course(cid) => {
                if let Some(euuid) = self.rows.context_enrollment_uuids.get(&cid) {
                    format!("enrollment_{euuid}")
                } else if let Some(cuuid) = self
                    .rows
                    .courses_extra
                    .get(&cid)
                    .and_then(|c| c.uuid.as_deref())
                {
                    format!("course_{cuuid}")
                } else {
                    return Err(Unported("podcast_url missing course uuid"));
                }
            }
            ContextKind::Group(gid) => {
                if let Some(g) = self.rows.groups.get(&gid) {
                    format!("group_{}", g.uuid)
                } else {
                    return Err(Unported("podcast_url missing group uuid"));
                }
            }
        };
        Ok(Value::String(format!("/feeds/topics/{}/{code}.rss", t.id)))
    }

    /// `Api::V1::DiscussionTopics#discussion_topic_api_json`.
    pub fn discussion_topic_api_json(&self, topic_id: i64, args: &TopicArgs) -> Json {
        let t = self.topic_row(topic_id);
        let topic_ctx = self.topic_context(t)?;
        let ctx = args.context.unwrap_or(topic_ctx);

        // If course/user has non-UTC time zone and topic is locked with date explanation, bail.
        if let ContextKind::Course(cid) = ctx {
            if self
                .rows
                .courses_extra
                .get(&cid)
                .and_then(|c| c.time_zone.as_deref())
                .is_some_and(|tz| tz != "UTC")
            {
                // Timezone only affects lock_explanation formatting; checked below if locked.
            }
        }

        let user_can_moderate = args
            .user_can_moderate
            .unwrap_or_else(|| self.context_grants(ctx, "moderate_forum"));

        let mut json = Map::new();

        // 1. ALLOWED_TOPIC_FIELDS in Ruby's array order (ActiveRecord#serializable_hash)
        let mut delayed_post_at = t.effective_delayed_post_at();
        let mut lock_at = t.lock_at;
        if args.include_root_topic_fields {
            if let Some(rt_id) = t.root_topic_id {
                if let Some(rf) = self.rows.root_topic_fields.get(&rt_id) {
                    delayed_post_at = delayed_post_at.or(rf.delayed_post_at);
                    lock_at = lock_at.or(rf.lock_at);
                }
            }
        }

        json.insert("id".into(), t.id.into());
        json.insert("title".into(), opt(t.title.clone()));
        json.insert(
            "assignment_id".into(),
            if t.is_announcement() {
                Value::Null
            } else {
                opt(t.assignment_id)
            },
        );
        json.insert("delayed_post_at".into(), time(delayed_post_at));
        json.insert("lock_at".into(), time(lock_at));
        json.insert("created_at".into(), time(Some(t.created_at)));
        json.insert("last_reply_at".into(), time(t.last_reply_at));
        json.insert("posted_at".into(), time(t.posted_at));
        json.insert("root_topic_id".into(), opt(t.root_topic_id));
        json.insert("podcast_has_student_posts".into(), t.podcast_has_student_posts.into());
        json.insert("discussion_type".into(), t.effective_discussion_type().into());
        json.insert("position".into(), opt(t.position));
        json.insert("allow_rating".into(), t.allow_rating.into());
        json.insert("only_graders_can_rate".into(), t.only_graders_can_rate.into());
        json.insert("sort_by_rating".into(), t.sort_by_rating.into());
        json.insert("is_section_specific".into(), t.is_section_specific.into());
        json.insert("anonymous_state".into(), opt(t.anonymous_state.clone()));
        json.insert("summary_enabled".into(), t.summary_enabled.into());

        // 2. ALLOWED_TOPIC_METHODS
        json.insert("user_name".into(), opt(self.user_name(t)));
        let subentry_count = self.rows.subentry_counts.get(&t.id).copied().unwrap_or(0);
        json.insert("discussion_subentry_count".into(), subentry_count.into());

        // 3. permissions
        if !args.skip_permissions {
            let mut perms = Map::new();
            for right in ["attach", "update", "reply", "delete", "manage_assign_to"] {
                perms.insert(right.into(), self.topic_grants(t.id, right).into());
            }
            json.insert("permissions".into(), Value::Object(perms));
        }

        // 4. serialize_additional_topic_fields
        let attachments = if let Some(att_id) = t.attachment_id {
            let inc = if args.include_usage_rights {
                vec!["usage_rights".to_string()]
            } else {
                vec![]
            };
            let att_json = attachment_json(
                self.view.p,
                &self.rows.attachments,
                self.view.viewer,
                self.view.domain_root,
                self.view.origin,
                att_id,
                &AttachmentUrlOpts::default(),
                &AttachmentOpts {
                    includes: &inc,
                    ..AttachmentOpts::default()
                },
            )?;
            vec![Value::Object(att_json)]
        } else {
            vec![]
        };

        let html_url = match ctx {
            ContextKind::Course(cid) => {
                format!("{}/courses/{cid}/discussion_topics/{}", self.view.origin, t.id)
            }
            ContextKind::Group(gid) => {
                format!("{}/groups/{gid}/discussion_topics/{}", self.view.origin, t.id)
            }
        };

        let read_state = match self.view.viewer {
            None => "read",
            Some(_) => self
                .rows
                .topic_participants
                .get(&t.id)
                .map(|tp| tp.workflow_state.as_str())
                .unwrap_or("unread"),
        };

        let unread_count: i64 = match self.view.viewer {
            None => 0,
            Some(_) => self
                .rows
                .topic_participants
                .get(&t.id)
                .map(|tp| tp.unread_entry_count as i64)
                .unwrap_or(subentry_count),
        };

        let can_unpub = if user_can_moderate {
            self.can_unpublish(t)
        } else {
            false
        };
        let can_grp = self.can_unpublish(t);

        let author = if t.anonymous() {
            Value::Null
        } else {
            self.user_display_for_context(t.user_id, topic_ctx, args.no_avatar_fallback)?
        };

        let child_data = if t.root_topic() {
            self.rows
                .child_topics
                .get(&t.id)
                .map(Vec::as_slice)
                .unwrap_or(&[])
        } else {
            &[]
        };
        let topic_children: Vec<Value> = child_data.iter().map(|(id, _)| (*id).into()).collect();
        let group_topic_children: Vec<Value> = child_data
            .iter()
            .map(|(id, gid)| json!({ "id": *id, "group_id": *gid }))
            .collect();

        let req_init_val = if t.require_initial_post {
            Value::Bool(true)
        } else if let Some(rt) = t.root_topic_id {
            self.rows
                .topics
                .get(&rt)
                .map(|r| Value::Bool(r.require_initial_post))
                .unwrap_or(Value::Null)
        } else {
            Value::Null
        };
        json.insert("require_initial_post".into(), req_init_val);
        json.insert("user_can_see_posts".into(), self.user_can_see_posts(t, &[]).into());
        json.insert("podcast_url".into(), self.podcast_url(t, ctx)?);
        json.insert("read_state".into(), read_state.into());
        json.insert("unread_count".into(), unread_count.into());
        json.insert("subscribed".into(), self.subscribed(t).into());
        json.insert("attachments".into(), Value::Array(attachments));
        json.insert("published".into(), t.published().into());
        json.insert("can_unpublish".into(), can_unpub.into());
        json.insert("locked".into(), t.locked.into());
        json.insert("can_lock".into(), self.can_lock(t).into());
        json.insert("comments_disabled".into(), self.topic_comments_disabled(t).into());
        json.insert("author".into(), author);
        json.insert("html_url".into(), Value::String(html_url.clone()));
        json.insert("url".into(), Value::String(html_url));
        json.insert("pinned".into(), t.pinned.into());
        json.insert("group_category_id".into(), opt(t.group_category_id));
        json.insert("can_group".into(), can_grp.into());
        json.insert("topic_children".into(), Value::Array(topic_children));
        json.insert("group_topic_children".into(), Value::Array(group_topic_children));

        if args.include_context_code {
            json.insert("context_code".into(), t.effective_context_code().into());
        }

        if t.assignment_id.is_none() {
            let udo = self.ungraded_discussion_overrides_json(t)?;
            json.insert("ungraded_discussion_overrides".into(), udo);
        }

        if let Some(cid) = self.topic_course_id(t) {
            if self.course_paces_enabled(cid) {
                json.insert("in_paced_course".into(), Value::Bool(true));
            }
        }

        // locked_json(fields, topic, user, "topic", check_policies: true, deep_check_if_needed: true)
        let lock_info = self.topic_lock_info(t.id, true)?;
        let course_id_for_lock = match ctx {
            ContextKind::Course(cid) => Some(cid),
            ContextKind::Group(_) => None,
        };
        locked_json(
            &mut json,
            lock_info.as_ref(),
            "topic",
            course_id_for_lock,
            self.view.origin,
            self.now(),
        )?;

        let can_view = match &lock_info {
            None => true,
            Some(li) => li.can_view.unwrap_or(false),
        };
        if !args.exclude_messages {
            let msg = if !can_view {
                let info = lock_info.as_ref().unwrap();
                Some(lock_explanation(
                    info,
                    "topic",
                    course_id_for_lock,
                    self.view.origin,
                    self.now(),
                )?)
            } else if args.plain_messages {
                t.message.clone()
            } else if args.text_only {
                safe_html_to_text(t.message.as_deref())?
            } else {
                disc_api_user_content(t.message.as_deref(), self.rows.has_brand_overrides)?
            };
            json.insert("message".into(), opt(msg));
        }

        // 5. Post-additional fields in Ruby's exact order
        if let Some(hold) = self.subscription_hold(t) {
            json.insert("subscription_hold".into(), hold.into());
        }
        if self.checkpoints(t) {
            json.insert(
                "reply_to_entry_required_count".into(),
                t.reply_to_entry_required_count.into(),
            );
            json.insert("is_checkpointed".into(), Value::Bool(true));
        }

        if args.include_assignment && !t.is_announcement() {
            if let Some(aid) = t.assignment_id {
                let excludes: Vec<String> = if args.exclude_assignment_description {
                    vec!["description".to_string()]
                } else {
                    vec![]
                };
                let asg_view = AssignmentView {
                    view: self.view,
                    rows: &self.rows.assignments,
                    encryption_key: self.encryption_key,
                    jwt_key: self.jwt_key,
                };
                let ajson = asg_view.assignment_json(&AssignmentArgs {
                    assignment: aid,
                    include_discussion_topic: false,
                    override_dates: args.override_dates,
                    include_all_dates: args.include_all_dates,
                    exclude_response_fields: &excludes,
                    include_overrides: args.include_overrides,
                    include_checkpoints: true,
                    ..AssignmentArgs::default()
                })?;
                json.insert("assignment".into(), Value::Object(ajson));
            }
        }

        if args.include_sections_user_count && !t.is_section_specific {
            if let ContextKind::Course(cid) = ctx {
                let cnt = self.rows.context_user_counts.get(&cid).copied().unwrap_or(0);
                json.insert("user_count".into(), cnt.into());
            }
        }

        if args.include_sections && t.is_section_specific {
            let sids = self
                .rows
                .topic_sections
                .get(&t.id)
                .map(Vec::as_slice)
                .unwrap_or(&[]);
            let mut sec_arr = Vec::with_capacity(sids.len());
            for &sid in sids {
                let mut sm = self.view.section_json(sid, &[])?;
                if args.include_sections_user_count {
                    let cnt = self.rows.section_user_counts.get(&sid).copied().unwrap_or(0);
                    sm.insert("user_count".into(), cnt.into());
                }
                sec_arr.push(Value::Object(sm));
            }
            json.insert("sections".into(), Value::Array(sec_arr));
        }

        json.insert("todo_date".into(), time(t.todo_date));

        if let Some(vid) = self.view.viewer {
            if let Some(u) = self.view.rows.users.get(&vid) {
                if self
                    .view
                    .rows
                    .accounts
                    .get(&self.view.domain_root)
                    .is_some_and(|a| a.settings.truthy("can_add_pronouns"))
                {
                    if let Some(p) = u.pronouns.as_deref() {
                        let rendered = match p {
                            "she_her" => "She/Her",
                            "he_him" => "He/Him",
                            "they_them" => "They/Them",
                            other => other,
                        };
                        json.insert("user_pronouns".into(), rendered.into());
                    }
                }
            }
        }

        json.insert("is_announcement".into(), t.is_announcement().into());
        json.insert("sort_order".into(), t.sort_order.clone().into());
        json.insert("sort_order_locked".into(), t.sort_order_locked.into());
        json.insert("expanded".into(), t.expanded.into());
        json.insert("expanded_locked".into(), t.expanded_locked.into());

        Ok(json)
    }

    fn ungraded_discussion_overrides_json(&self, t: &TopicRow) -> Result<Value, Unported> {
        if self.view.viewer.is_none() || t.context_type == "Group" || t.is_announcement() {
            return Ok(Value::Null);
        }
        if self.rows.topics_with_ungraded_overrides.contains(&t.id)
            || (t.is_section_specific
                && self
                    .rows
                    .topic_sections
                    .get(&t.id)
                    .is_some_and(|v| !v.is_empty()))
        {
            return Err(Unported("ungraded_discussion_overrides non-empty"));
        }
        Ok(Value::Array(vec![]))
    }

    /// `Api::V1::DiscussionTopics#serialize_entry`.
    pub fn discussion_entry_api_json(&self, entry_id: i64, args: &EntryArgs) -> Json {
        let e = self.entry_row(entry_id);
        self.serialize_entry_row(e, args)
    }

    fn serialize_entry_row(&self, e: &EntryRow, args: &EntryArgs) -> Json {
        let mut json = Map::new();
        let deleted = e.deleted();

        // allowed_fields in Ruby's array order:
        // id, created_at, updated_at, parent_id, rating_count, rating_sum, [editor_id], [user_id]
        json.insert("id".into(), e.id.into());
        json.insert("created_at".into(), time(Some(e.created_at)));
        json.insert("updated_at".into(), time(Some(e.updated_at)));
        json.insert("parent_id".into(), opt(e.parent_id));
        json.insert("rating_count".into(), opt(e.rating_count));
        json.insert("rating_sum".into(), opt(e.rating_sum));
        if deleted || e.editor_id.is_some() {
            json.insert("editor_id".into(), opt(e.editor_id));
        }
        if !deleted {
            json.insert("user_id".into(), opt(e.user_id));
        }

        if !deleted && args.include_user_name {
            let uname = e
                .user_id
                .and_then(|uid| self.view.rows.users.get(&uid))
                .and_then(|u| u.name.clone())
                .unwrap_or_else(|| "User Name".to_string());
            json.insert("user_name".into(), uname.into());
        }

        if deleted {
            json.insert("deleted".into(), Value::Bool(true));
        } else {
            let msg = disc_api_user_content(e.message.as_deref(), self.rows.has_brand_overrides)?;
            json.insert("message".into(), opt(msg));
        }

        if args.include_display_user {
            let ujson = self.user_display_for_context(e.user_id, args.context, args.no_avatar_fallback)?;
            json.insert("user".into(), ujson);
        }

        if let Some(att_id) = e.attachment_id {
            let origin = if args.placeholder_host {
                "https://placeholder.invalid"
            } else {
                self.view.origin
            };
            let att_json = attachment_json(
                self.view.p,
                &self.rows.attachments,
                self.view.viewer,
                self.view.domain_root,
                origin,
                att_id,
                &AttachmentUrlOpts::default(),
                &AttachmentOpts::default(),
            )?;
            json.insert("attachment".into(), Value::Object(att_json.clone()));
            json.insert("attachments".into(), Value::Array(vec![Value::Object(att_json)]));
        }

        if args.include_read_state && self.view.viewer.is_some() {
            let (read_state, forced) = match self.rows.entry_participants.get(&e.id) {
                Some(ep) => (ep.workflow_state.as_str(), ep.forced_read_state.unwrap_or(false)),
                None => ("unread", false),
            };
            json.insert("read_state".into(), read_state.into());
            json.insert("forced_read_state".into(), forced.into());
        }

        if args.include_subentries && e.root_entry_id.is_none() {
            if let Some(replies) = self.rows.recent_replies.get(&e.id) {
                if !replies.is_empty() {
                    let has_more = replies.len() > 10;
                    let mut out = Vec::with_capacity(replies.len().min(10));
                    for rep in replies.iter().take(10) {
                        out.push(Value::Object(self.serialize_entry_row(rep, args)?));
                    }
                    json.insert("recent_replies".into(), Value::Array(out));
                    json.insert("has_more_replies".into(), has_more.into());
                }
            }
        }

        Ok(json)
    }
}

/// Safe subset of `Api#api_user_content` for discussion topics/entries: also
/// falls back when the message contains `/files/` (which `file_association_access`
/// rewrites with `?location=discussion_topic_<id>` and file verifiers).
fn disc_api_user_content(
    html: Option<&str>,
    has_brand_overrides: bool,
) -> Result<Option<String>, Unported> {
    if let Some(s) = html {
        if s.contains("/files/") {
            return Err(Unported("api_user_content file link"));
        }
    }
    api_user_content(html, has_brand_overrides)
}

/// Safe subset of `HtmlTextHelper#html_to_text(html, preserve_links: true)`.
fn safe_html_to_text(html: Option<&str>) -> Result<Option<String>, Unported> {
    let Some(s) = html else {
        return Ok(Some(String::new()));
    };
    if s.is_empty() {
        return Ok(Some(String::new()));
    }
    if !s.contains(['<', '>', '&', '\r', '\n', '\0']) {
        return Ok(Some(s.trim().to_string()));
    }
    if let Some(inner) = s.strip_prefix("<p>").and_then(|r| r.strip_suffix("</p>")) {
        if !inner.contains(['<', '>', '&', '\r', '\n', '\0']) {
            return Ok(Some(inner.trim().to_string()));
        }
    }
    Err(Unported("html_to_text"))
}

/// `Api::V1::ExternalFeeds#external_feed_api_json`.
pub fn external_feed_api_json(feed: &ExternalFeedRow, entries_count: i64) -> Map<String, Value> {
    let display_name = match &feed.title {
        Some(t) => t.clone(),
        None => {
            let short_url: String = feed.url.split('/').take(3).collect::<Vec<_>>().join("/");
            format!("{short_url} feed")
        }
    };
    let mut m = Map::new();
    // ActiveRecord column order for API_EXPOSED_EXTERNAL_FEED_PARAMS:
    // id, url, header_match, created_at, verbosity + method display_name + external_feed_entries_count
    m.insert("id".into(), feed.id.into());
    m.insert("url".into(), feed.url.clone().into());
    m.insert("header_match".into(), opt(feed.header_match.clone()));
    m.insert("created_at".into(), time(Some(feed.created_at)));
    m.insert("verbosity".into(), opt(feed.verbosity.clone()));
    m.insert("display_name".into(), display_name.into());
    m.insert("external_feed_entries_count".into(), entries_count.into());
    m
}
