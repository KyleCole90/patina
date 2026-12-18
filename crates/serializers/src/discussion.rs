//! `Api::V1::DiscussionTopics` (`lib/api/v1/discussion_topics.rb`) and
//! `Api::V1::ExternalFeeds` (`lib/api/v1/external_feeds.rb`) serializers as
//! pure functions over batch-loaded [`DiscussionRows`] and one request's
//! [`Policy`].

use std::collections::{BTreeSet, HashMap, HashSet};

use canvas_db::discussions_store::{
    self as ddb, CourseExtraRow, EntryParticipantRow, EntryRow, ExternalFeedRow, GroupRow,
    RewriteAttachmentRow, RootTopicFieldsRow, SubAssignmentCheckpointRow, TopicParticipantRow,
    TopicRow, UngradedOverrideRow,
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
use crate::locked_for::{ContextModuleLock, LockInfo, lock_explanation, locked_json};
use crate::{Json, Need, Rows, ProjectionError, View, opt, time};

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
    /// `DiscussionTopic.preload_subentry_counts` (index and show): Rails
    /// plucks each topic's shard-local `id` and counts on the request
    /// shard, so a remote topic reads the login shard's topic of that id.
    pub preload_subentry_counts: bool,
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
    /// `discussion_entries.active.count` where it differs from the
    /// preloaded `subentry_counts` (a remote topic under the preload quirk).
    pub active_entry_counts: HashMap<i64, i64>,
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
    /// Active ungraded `assignment_overrides` rows grouped by `discussion_topic_id`.
    pub ungraded_overrides: HashMap<i64, Vec<UngradedOverrideRow>>,
    /// Topics that have active `context_module` `content_tags`.
    pub topics_with_module_tags: HashSet<i64>,
    /// Deep progression results for a topic embedded in assignment JSON.
    pub evaluated_locks: HashMap<(i64, i64), canvas_policy::module_lock::ModuleLockOutcome>,
    /// Attachments referenced by `/files/<id>` links in topic/entry messages.
    pub rewrite_attachments: HashMap<i64, RewriteAttachmentRow>,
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
        if need.preload_subentry_counts {
            let local = |id: i64| canvas_core::id::GlobalId(id).local();
            let local_ids: Vec<i64> = topic_ids.iter().map(|&id| local(id)).collect();
            let counts: HashMap<i64, i64> = ddb::subentry_counts_by_topic(pool, &local_ids).await?.into_iter().collect();
            for &tid in &topic_ids {
                if let Some(&cnt) = counts.get(&local(tid)) {
                    r.subentry_counts.insert(tid, cnt);
                }
            }
            let remote: Vec<i64> = topic_ids.iter().copied().filter(|&id| local(id) != id).collect();
            if !remote.is_empty() {
                for (tid, cnt) in ddb::subentry_counts_by_topic(pool, &remote).await? {
                    r.active_entry_counts.insert(tid, cnt);
                }
                for tid in remote {
                    r.active_entry_counts.entry(tid).or_insert(0);
                }
            }
        } else {
            for (tid, cnt) in ddb::subentry_counts_by_topic(pool, &topic_ids).await? {
                r.subentry_counts.insert(tid, cnt);
            }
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
        // `preload_can_unpublish` queries the request (login) shard with the
        // ids as Rails holds them, so it finds nothing for a remote topic.
        let on_login = |id: &i64| !need.batch_mode || canvas_core::id::GlobalId(*id).shard() == 0;
        let unpublish_asg_ids: Vec<i64> = asg_ids.iter().copied().filter(on_login).collect();
        let unpublish_topic_ids: Vec<i64> = topic_ids.iter().copied().filter(on_login).collect();
        r.assignment_ids_with_subs = ddb::assignment_ids_with_submissions(pool, &unpublish_asg_ids)
            .await?
            .into_iter()
            .collect();
        r.topic_ids_with_student_entries =
            ddb::topic_ids_with_student_entries(pool, &unpublish_topic_ids, !need.batch_mode)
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
        for ov in ddb::active_ungraded_overrides_for_topics(pool, &ungraded_topic_ids).await? {
            if let Some(tid) = ov.discussion_topic_id {
                r.topics_with_ungraded_overrides.insert(tid);
                r.ungraded_overrides.entry(tid).or_default().push(ov);
            }
        }
        let lockable_topic_ids: Vec<i64> = topics
            .iter()
            .filter(|t| t.could_be_locked)
            .map(|t| t.id)
            .collect();
        r.topics_with_module_tags = ddb::topics_with_module_tags(pool, &lockable_topic_ids)
            .await?
            .into_iter()
            .collect();

        let mut msg_att_ids: Vec<i64> = Vec::new();
        for t in &topics {
            if let Some(m) = t.message.as_deref() {
                extract_file_link_ids(m, &mut msg_att_ids);
            }
        }
        for e in &entries {
            if let Some(m) = e.message.as_deref() {
                extract_file_link_ids(m, &mut msg_att_ids);
            }
        }
        let msg_att_ids = uniq(msg_att_ids);
        if !msg_att_ids.is_empty() {
            r.rewrite_attachments = ddb::find_attachments_for_rewrite(pool, &msg_att_ids).await?;
        }

        // 7. Viewer-specific rows: topic_participants, entry_participants, groups, observers, enrollment uuid.
        if let Some(vid) = need.viewer {
            if need.batch_mode {
                // `discussion_topics_api_json` preloads the viewer's participants
                // by each topic's shard-local `id` on the request (login) shard,
                // so a remote topic takes the login topic of that id's row.
                let local = |id: i64| canvas_core::id::GlobalId(id).local();
                let mut ids: Vec<i64> = topic_ids.iter().map(|&id| local(id)).collect();
                ids.extend(child_topic_ids.iter().copied());
                let found: HashMap<i64, TopicParticipantRow> = ddb::topic_participants_for_user(pool, &uniq(ids), vid)
                    .await?
                    .into_iter()
                    .map(|tp| (tp.discussion_topic_id, tp))
                    .collect();
                for &tid in &topic_ids {
                    if let Some(tp) = found.get(&local(tid)) {
                        r.topic_participants.insert(tid, tp.clone());
                    }
                }
                for &cid in &child_topic_ids {
                    if let Some(tp) = found.get(&cid) {
                        r.topic_participants.entry(cid).or_insert_with(|| tp.clone());
                    }
                }
            } else {
                for tp in ddb::topic_participants_for_user(pool, &all_topic_and_child_ids, vid).await? {
                    r.topic_participants.insert(tp.discussion_topic_id, tp);
                }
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
        let mut fscope = self.attachments.policy_scope(viewer, domain_root);
        if let Some(nested) = self.assignments.discussion_files_scope(viewer, domain_root) {
            fscope.users.extend(nested.users);
            fscope.accounts.extend(nested.accounts);
            fscope.courses.extend(nested.courses);
            fscope.groups.extend(nested.groups);
            fscope.folders.extend(nested.folders);
            for a in nested.attachments {
                if !fscope.attachments.contains(&a) {
                    fscope.attachments.push(a);
                }
            }
        }
        for att in self.rewrite_attachments.values() {
            if !fscope.attachments.contains(&att.id) {
                fscope.attachments.push(att.id);
            }
        }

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
    pub no_verifiers: bool,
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
            no_verifiers: false,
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
    pub jwt_key: Option<&'a str>,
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

    fn topic_context(&self, t: &TopicRow) -> Result<ContextKind, ProjectionError> {
        match t.context_type.as_str() {
            "Course" => Ok(ContextKind::Course(t.context_id)),
            "Group" => Ok(ContextKind::Group(t.context_id)),
            _ => Err(ProjectionError::Missing("discussion topic non-course/group context")),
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
                    if a.due_at.is_some_and(|d| d > now.into()) {
                        return false;
                    }
                } else if let Some(a) = self.view.p.facts.coursework.assignments.get(&aid) {
                    if a.due_at.is_some_and(|d| d > now.into()) {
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
    ) -> Result<Option<LockInfo>, ProjectionError> {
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
                // `assignment.overridden_for(user)` dates
                let facts = self.view.p.facts;
                let dt = facts.coursework.discussion_topics.get(&t.id);
                let loaded = facts
                    .coursework
                    .assignments
                    .get(&aid)
                    .is_some_and(|a| facts.courses.contains_key(&a.course_id));
                match dt {
                    Some(dt) if loaded => self.view.p.topic_overridden_dates(dt, self.me()),
                    _ => return Err(ProjectionError::Missing("discussion_topic lock_info with assignment overrides")),
                }
            } else if let Some(a) = self.view.p.facts.coursework.assignments.get(&aid) {
                (a.unlock_at, a.lock_at)
            } else {
                (t.effective_delayed_post_at(), t.lock_at)
            }
        } else {
            if self.rows.topics_with_ungraded_overrides.contains(&t.id) {
                // `overridden_for(user)` on the topic itself
                let Some(dt) = self.view.p.facts.coursework.discussion_topics.get(&t.id) else {
                    return Err(ProjectionError::Missing("discussion_topic lock_info with ungraded overrides"));
                };
                self.view.p.topic_overridden_dates(dt, self.me())
            } else {
                (t.effective_delayed_post_at(), t.lock_at)
            }
        };

        let asset_string = t.asset_string();
        if !paced && unlock_at.is_some_and(|u| u > now.into()) {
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
        if !paced && lock_at.is_some_and(|l| l < now.into()) {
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
            let user = self.me();
            let evaluated = user.and_then(|u| self.rows.evaluated_locks.get(&(t.id, u.0)));
            match evaluated.cloned().unwrap_or_else(|| self.view.p.item_locked_by_module(
                &self.view.p.facts.wiki.module_locks, "DiscussionTopic", t.id, user, true,
            )) {
                canvas_policy::module_lock::ModuleLockOutcome::Unlocked => {}
                canvas_policy::module_lock::ModuleLockOutcome::Locked(m) => {
                    return Ok(Some(LockInfo {
                        asset_string,
                        unlock_at: None,
                        lock_at: None,
                        can_view: None,
                        context_module: Some(ContextModuleLock {
                            id: m.id,
                            name: m.name,
                            context_type: m.context_type,
                            context_id: m.context_id,
                            workflow_state: m.workflow_state,
                            unlock_at: m.unlock_at.map(Into::into),
                        }),
                        manually_locked: None,
                        missing_permission: None,
                    }));
                }
                canvas_policy::module_lock::ModuleLockOutcome::NeedsEvaluation => {
                    let uid = user.expect("only a signed-in user has a progression");
                    return Err(ProjectionError::DiscussionLock { topic: t.id, user: uid.0 });
                }
            }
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
    ) -> Result<Value, ProjectionError> {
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

    fn podcast_url(&self, t: &TopicRow, ctx: ContextKind) -> Result<Value, ProjectionError> {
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
                    return Err(ProjectionError::Missing("podcast_url missing course uuid"));
                }
            }
            ContextKind::Group(gid) => {
                if let Some(g) = self.rows.groups.get(&gid) {
                    format!("group_{}", g.uuid)
                } else {
                    return Err(ProjectionError::Missing("podcast_url missing group uuid"));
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
                    delayed_post_at = delayed_post_at.or(rf.delayed_post_at.map(Into::into));
                    lock_at = lock_at.or(rf.lock_at.map(Into::into));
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
        // Precompute lock_info so `permissions.reply` reflects module locks too.
        let lock_info = self.topic_lock_info(t.id, true)?;
        if !args.skip_permissions {
            let mut perms = Map::new();
            for right in ["attach", "update", "reply", "delete", "manage_assign_to"] {
                let allowed = if right == "reply" {
                    self.topic_grants(t.id, right) && lock_info.is_none()
                } else {
                    self.topic_grants(t.id, right)
                };
                perms.insert(right.into(), allowed.into());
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

        let tid_param = canvas_core::id::GlobalId(t.id).to_param();
        let html_url = match ctx {
            ContextKind::Course(cid) => {
                format!("{}/courses/{}/discussion_topics/{tid_param}", self.view.origin, canvas_core::id::GlobalId(cid).to_param())
            }
            ContextKind::Group(gid) => {
                format!("{}/groups/{}/discussion_topics/{tid_param}", self.view.origin, canvas_core::id::GlobalId(gid).to_param())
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
                .unwrap_or_else(|| self.rows.active_entry_counts.get(&t.id).copied().unwrap_or(subentry_count)),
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
                self.disc_api_user_content(
                    t.message.as_deref(),
                    ctx,
                    &t.asset_string(),
                    args.no_verifiers,
                    false,
                )?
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

    fn ungraded_discussion_overrides_json(&self, t: &TopicRow) -> Result<Value, ProjectionError> {
        if self.view.viewer.is_none() || t.context_type == "Group" || t.is_announcement() {
            return Ok(Value::Null);
        }
        let mut out: Vec<Value> = Vec::new();
        let mut covered_sections: HashSet<i64> = HashSet::new();

        if let Some(ovs) = self.rows.ungraded_overrides.get(&t.id) {
            if !ovs.is_empty() {
                let is_admin = t.context_type == "Course"
                    && self.view.course_can(t.context_id, "read_as_admin");
                // `Noop` overrides stay unless conditional release is off; ADHOC visibility
                // for section-limited admins goes through `enrollments_visible_to`.
                let viewer = self.me().ok_or(ProjectionError::Missing("ungraded_discussion_overrides non-empty"))?;
                let limited = self.view.p.facts.coursework.cw_enrollments.iter().any(|e| {
                    e.user_id == viewer
                        && e.course_id == canvas_policy::ids::CourseId(t.context_id)
                        && e.limit_privileges_to_course_section
                });
                if ovs.iter().any(|o| o.set_type.as_deref() == Some("Noop"))
                    || (is_admin && limited && ovs.iter().any(|o| o.set_type.as_deref() == Some("ADHOC")))
                {
                    return Err(ProjectionError::Missing("ungraded_discussion_overrides non-empty"));
                }
                let ids = self
                    .view
                    .p
                    .topic_overrides_for_user(t.id, canvas_policy::ids::CourseId(t.context_id), viewer)
                    .ok_or(ProjectionError::Missing("ungraded_discussion_overrides non-empty"))?;
                let chosen = ids
                    .iter()
                    .map(|id| ovs.iter().find(|o| o.id == *id))
                    .collect::<Option<Vec<_>>>()
                    .ok_or(ProjectionError::Missing("ungraded_discussion_overrides non-empty"))?;
                // the synthetic section overrides skip every active section override
                for ov in ovs {
                    if ov.set_type.as_deref() == Some("CourseSection") {
                        covered_sections.extend(ov.set_id);
                    }
                }
                for ov in chosen {
                    out.push(serialize_ar_assignment_override(ov));
                }
            }
        }

        if t.is_section_specific {
            if let Some(sids) = self.rows.topic_sections.get(&t.id) {
                for &sid in sids {
                    if covered_sections.contains(&sid) {
                        continue;
                    }
                    out.push(serialize_synthetic_section_override(t, sid));
                }
            }
        }

        Ok(Value::Array(out))
    }

    /// `Api::V1::DiscussionTopics#serialize_entry`.
    pub fn discussion_entry_api_json(&self, entry_id: i64, args: &EntryArgs) -> Json {
        let e = self.entry_row(entry_id);
        self.serialize_entry_row(e, args)
    }

    /// `Api::V1::DiscussionTopics#serialize_entry` with a pre-resolved `api_user_content` message.
    pub fn discussion_entry_api_json_with_message(
        &self,
        entry_id: i64,
        args: &EntryArgs,
        rewritten_message: Option<Option<String>>,
    ) -> Json {
        let e = self.entry_row(entry_id);
        self.serialize_entry_row_inner(e, args, rewritten_message)
    }

    fn serialize_entry_row(&self, e: &EntryRow, args: &EntryArgs) -> Json {
        self.serialize_entry_row_inner(e, args, None)
    }

    fn serialize_entry_row_inner(
        &self,
        e: &EntryRow,
        args: &EntryArgs,
        rewritten_message: Option<Option<String>>,
    ) -> Json {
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
            let msg = match rewritten_message {
                Some(m) => m,
                None => {
                    let loc = format!("discussion_entry_{}", e.id);
                    self.disc_api_user_content(
                        e.message.as_deref(),
                        args.context,
                        &loc,
                        false,
                        args.placeholder_host,
                    )?
                }
            };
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

fn serialize_ar_assignment_override(ov: &UngradedOverrideRow) -> Value {
    let mut m = Map::new();
    m.insert("id".into(), ov.id.into());
    m.insert("created_at".into(), time(ov.created_at));
    m.insert("updated_at".into(), time(ov.updated_at));
    m.insert("assignment_id".into(), opt(ov.assignment_id));
    m.insert("assignment_version".into(), opt(ov.assignment_version));
    m.insert("set_type".into(), opt(ov.set_type.clone()));
    m.insert("set_id".into(), opt(ov.set_id));
    m.insert("title".into(), opt(ov.title.clone()));
    m.insert("workflow_state".into(), opt(ov.workflow_state.clone()));
    m.insert("due_at_overridden".into(), opt(ov.due_at_overridden));
    m.insert("due_at".into(), time(ov.due_at));
    m.insert("all_day".into(), opt(ov.all_day));
    m.insert(
        "all_day_date".into(),
        match ov.all_day_date {
            Some(d) => Value::String(d.format("%Y-%m-%d").to_string()),
            None => Value::Null,
        },
    );
    m.insert("unlock_at_overridden".into(), opt(ov.unlock_at_overridden));
    m.insert("unlock_at".into(), time(ov.unlock_at));
    m.insert("lock_at_overridden".into(), opt(ov.lock_at_overridden));
    m.insert("lock_at".into(), time(ov.lock_at));
    m.insert("quiz_id".into(), opt(ov.quiz_id));
    m.insert("quiz_version".into(), opt(ov.quiz_version));
    m.insert("root_account_id".into(), opt(ov.root_account_id));
    m.insert("context_module_id".into(), opt(ov.context_module_id));
    m.insert("unassign_item".into(), opt(ov.unassign_item));
    m.insert("wiki_page_id".into(), opt(ov.wiki_page_id));
    m.insert("discussion_topic_id".into(), opt(ov.discussion_topic_id));
    m.insert("attachment_id".into(), opt(ov.attachment_id));
    m.insert("parent_override_id".into(), opt(ov.parent_override_id));
    json!({ "assignment_override": Value::Object(m) })
}

fn serialize_synthetic_section_override(t: &TopicRow, section_id: i64) -> Value {
    let mut m = Map::new();
    m.insert("id".into(), Value::Null);
    m.insert("created_at".into(), Value::Null);
    m.insert("updated_at".into(), Value::Null);
    m.insert("assignment_id".into(), Value::Null);
    m.insert("assignment_version".into(), Value::Null);
    m.insert("set_type".into(), Value::String("CourseSection".into()));
    m.insert("set_id".into(), section_id.into());
    m.insert("title".into(), Value::Null);
    m.insert("workflow_state".into(), Value::Null);
    m.insert("due_at_overridden".into(), Value::Bool(false));
    m.insert("due_at".into(), Value::Null);
    m.insert("all_day".into(), Value::Null);
    m.insert("all_day_date".into(), Value::Null);
    m.insert("unlock_at_overridden".into(), Value::Bool(false));
    m.insert("unlock_at".into(), time(t.effective_delayed_post_at()));
    m.insert("lock_at_overridden".into(), Value::Bool(false));
    m.insert("lock_at".into(), time(t.lock_at));
    m.insert("quiz_id".into(), Value::Null);
    m.insert("quiz_version".into(), Value::Null);
    m.insert("root_account_id".into(), t.root_account_id.into());
    m.insert("context_module_id".into(), Value::Null);
    m.insert("unassign_item".into(), Value::Bool(false));
    m.insert("wiki_page_id".into(), Value::Null);
    m.insert("discussion_topic_id".into(), t.id.into());
    m.insert("attachment_id".into(), Value::Null);
    m.insert("parent_override_id".into(), Value::Null);
    json!({ "assignment_override": Value::Object(m) })
}

impl<'a> DiscussionView<'a> {
    fn disc_api_user_content(
        &self,
        html: Option<&str>,
        ctx: ContextKind,
        location: &str,
        no_verifiers: bool,
        placeholder_host: bool,
    ) -> Result<Option<String>, ProjectionError> {
        let Some(s) = html else {
            return Ok(None);
        };
        // The pre-render read `params[:no_verifiers]` itself.
        if !placeholder_host || self.view.origin == "https://placeholder.invalid" {
            if let Some(r) = crate::pre_rendered(&self.rows.base.user_content, location, Some(s)) {
                return r;
            }
        }
        if !s.contains("/files/") {
            return api_user_content(Some(s), self.rows.has_brand_overrides);
        }
        if self.rows.has_brand_overrides {
            return Err(ProjectionError::Missing("api_user_content brand overrides"));
        }
        let origin = if placeholder_host {
            "https://placeholder.invalid"
        } else {
            self.view.origin
        };
        let file_assoc_flag = self
            .view
            .p
            .feature_enabled(AccountId(self.view.domain_root), "file_association_access");
        let disable_verifiers = self
            .view
            .p
            .feature_enabled(AccountId(self.view.domain_root), "disable_adding_uuid_verifier_in_api");
        let loc_opt = file_assoc_flag.then_some(location);

        // Pattern A: plain single Canvas file URL (no HTML tags/entities/whitespace)
        if !s.contains(['<', '>', '&', ' ', '\t', '\n', '\r', '"', '\'']) {
            if let Some(rewritten) = self.rewrite_single_file_url(
                s,
                ctx,
                loc_opt,
                no_verifiers || disable_verifiers,
                false,
                origin,
            ) {
                return Ok(Some(rewritten));
            }
        }

        // Pattern B: single `<img ... src=".../files/..." ...>` (optionally wrapped in `<p>...</p>`)
        if let Some(rewritten) = self.rewrite_single_img_file_html(
            s,
            ctx,
            loc_opt,
            no_verifiers || disable_verifiers,
            origin,
        ) {
            return Ok(Some(rewritten));
        }

        Err(ProjectionError::Missing("api_user_content file link"))
    }

    fn rewrite_single_file_url(
        &self,
        raw_url: &str,
        ctx: ContextKind,
        location: Option<&str>,
        skip_verifier: bool,
        prepend_origin: bool,
        origin: &str,
    ) -> Option<String> {
        self.rewrite_single_file_url_with_endpoint(
            raw_url,
            ctx,
            location,
            skip_verifier,
            prepend_origin,
            origin,
        )
        .map(|(u, _)| u)
    }

    fn rewrite_single_file_url_with_endpoint(
        &self,
        raw_url: &str,
        ctx: ContextKind,
        location: Option<&str>,
        skip_verifier: bool,
        prepend_origin: bool,
        origin: &str,
    ) -> Option<(String, String)> {
        // Optional absolute host prefix
        let (has_host, path_and_query) = if let Some(rest) = raw_url.strip_prefix(origin) {
            (true, rest)
        } else if raw_url.starts_with('/') {
            (false, raw_url)
        } else {
            return None;
        };
        let (path, raw_query) = match path_and_query.split_once('?') {
            Some((p, q)) => (p, Some(q)),
            None => (path_and_query, None),
        };
        let expected_prefix = match ctx {
            ContextKind::Course(cid) => format!("/courses/{cid}"),
            ContextKind::Group(gid) => format!("/groups/{gid}"),
        };
        let (prefix, rest) = if let Some(r) = path.strip_prefix(&expected_prefix) {
            (expected_prefix.as_str(), r)
        } else if path.starts_with("/users/") {
            let segs: Vec<&str> = path.split('/').collect();
            if segs.len() >= 5 && segs[3] == "files" {
                let p_end = "/users/".len() + segs[2].len();
                (&path[..p_end], &path[p_end..])
            } else {
                return None;
            }
        } else {
            return None;
        };
        let after_files = rest.strip_prefix("/files/")?;
        let (raw_id, tail) = match after_files.find('/') {
            Some(idx) => (&after_files[..idx], &after_files[idx..]),
            None => (after_files, ""),
        };
        let att_id: i64 = raw_id.parse().ok()?;
        let att = self.rows.rewrite_attachments.get(&att_id)?;
        if att.file_state == "deleted" {
            return None;
        }
        // Rails finds the file in the URL's context
        // (`file_context.attachments.find_by(id:)`), so a file from another
        // context gets no rewrite and no verifier; let Rails handle it.
        let url_ctx: (&str, i64) = match ctx {
            ContextKind::Course(cid) if prefix == expected_prefix => ("Course", cid),
            ContextKind::Group(gid) if prefix == expected_prefix => ("Group", gid),
            _ => ("User", prefix.strip_prefix("/users/")?.parse().ok()?),
        };
        if (att.context_type.as_str(), att.context_id) != url_ctx {
            return None;
        }
        // overwritten files swap to the replacement, and the verifier flag is
        // read on the file's root account; neither is modeled
        if att.replacement_attachment_id.is_some() || att.root_account_id != self.view.domain_root {
            return None;
        }
        let is_file_admin = match ctx {
            ContextKind::Course(cid) => [
                "read_as_admin",
                "manage_files_add",
                "manage_files_edit",
                "manage_files_delete",
            ]
            .iter()
            .any(|r| self.view.course_can(cid, r)),
            ContextKind::Group(_) => false,
        };
        let is_own_user_file =
            att.context_type == "User" && self.view.viewer == Some(att.context_id);
        let can_download_policy = self
            .view
            .p
            .facts
            .files
            .attachments
            .get(&att.id)
            .is_some_and(|fa| self.view.p.grants(fa, self.me(), "download"));
        if !(is_file_admin || is_own_user_file || can_download_policy) {
            return None;
        }

        let mut qv: std::collections::BTreeMap<String, String> = std::collections::BTreeMap::new();
        if let Some(q) = raw_query {
            if !q.is_empty() {
                for pair in q.split('&') {
                    let (k, v) = pair.split_once('=').unwrap_or((pair, ""));
                    if !is_simple_query_token(k) || !is_simple_query_token(v) {
                        return None;
                    }
                    qv.insert(k.to_string(), v.to_string());
                }
            }
        }
        if let Some(loc) = location {
            qv.insert("location".to_string(), loc.to_string());
        } else {
            qv.remove("location");
            if !skip_verifier {
                if let Some(uuid) = att.uuid.as_deref() {
                    qv.insert("verifier".to_string(), uuid.to_string());
                }
            }
        }
        let base_prefix = if has_host || prepend_origin {
            origin
        } else {
            ""
        };
        let new_path = format!("{base_prefix}{prefix}/files/{}{tail}", att.id);
        let endpoint = format!("{origin}/api/v1{prefix}/files/{}", att.id);
        if qv.is_empty() {
            Some((new_path, endpoint))
        } else {
            let qs: Vec<String> = qv.into_iter().map(|(k, v)| format!("{k}={v}")).collect();
            Some((format!("{new_path}?{}", qs.join("&")), endpoint))
        }
    }

    fn rewrite_single_img_file_html(
        &self,
        s: &str,
        ctx: ContextKind,
        location: Option<&str>,
        skip_verifier: bool,
        origin: &str,
    ) -> Option<String> {
        let (outer_prefix, inner, outer_suffix) = if let Some(rest) = s.strip_prefix("<p>") {
            if let Some(mid) = rest.strip_suffix("</p>") {
                ("<p>", mid, "</p>")
            } else {
                ("", s, "")
            }
        } else {
            ("", s, "")
        };
        let inner = inner.trim();
        let rest = inner.strip_prefix("<img ")?;
        let attrs_raw = rest.strip_suffix('>')?;
        if attrs_raw.contains(['<', '>', '\r', '\n']) || attrs_raw.ends_with('/') {
            return None;
        }
        let mut attrs: Vec<(String, String)> = Vec::new();
        let mut cur = attrs_raw.trim();
        while !cur.is_empty() {
            let eq = cur.find('=')?;
            let name = &cur[..eq];
            if name.is_empty()
                || !name
                    .bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'-' | b'_'))
            {
                return None;
            }
            let after_eq = &cur[eq + 1..];
            let quote = after_eq.as_bytes().first().copied()?;
            if quote != b'"' && quote != b'\'' {
                return None;
            }
            let after_q = &after_eq[1..];
            let q_end = after_q.find(quote as char)?;
            let val = &after_q[..q_end];
            if val.contains(['"', '<', '>']) {
                return None;
            }
            attrs.push((name.to_string(), val.to_string()));
            cur = after_q[q_end + 1..].trim_start();
        }
        let mut found_src = false;
        let mut has_loading = false;
        let mut api_endpoint: Option<String> = None;
        for (k, v) in &mut attrs {
            if k == "loading" {
                *v = "lazy".to_string();
                has_loading = true;
            } else if k == "src" {
                let unescaped = v.replace("&amp;", "&");
                let was_relative = unescaped.starts_with('/');
                let (rewritten, ep) = self.rewrite_single_file_url_with_endpoint(
                    &unescaped,
                    ctx,
                    location,
                    skip_verifier,
                    true,
                    origin,
                )?;
                *v = rewritten.replace('&', "&amp;");
                if was_relative {
                    api_endpoint = Some(ep);
                }
                found_src = true;
            }
        }
        if !found_src {
            return None;
        }
        if !has_loading {
            attrs.push(("loading".to_string(), "lazy".to_string()));
        }
        if let Some(ep) = api_endpoint {
            set_or_push_attr(&mut attrs, "data-api-endpoint", ep);
            set_or_push_attr(&mut attrs, "data-api-returntype", "File".to_string());
        }
        let mut out = String::with_capacity(s.len() + origin.len() + 64);
        out.push_str(outer_prefix);
        out.push_str("<img");
        for (k, v) in attrs {
            out.push(' ');
            out.push_str(&k);
            out.push_str("=\"");
            out.push_str(&v);
            out.push('"');
        }
        out.push('>');
        out.push_str(outer_suffix);
        Some(out)
    }
}

fn set_or_push_attr(attrs: &mut Vec<(String, String)>, key: &str, val: String) {
    if let Some((_, v)) = attrs.iter_mut().find(|(k, _)| k == key) {
        *v = val;
    } else {
        attrs.push((key.to_string(), val));
    }
}

fn is_simple_query_token(s: &str) -> bool {
    s.bytes()
        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~'))
}

fn extract_file_link_ids(html: &str, out: &mut Vec<i64>) {
    let mut rest = html;
    while let Some(idx) = rest.find("/files/") {
        let after = &rest[idx + "/files/".len()..];
        let end = after
            .find(|c: char| !c.is_ascii_digit())
            .unwrap_or(after.len());
        if end > 0 {
            if let Ok(id) = after[..end].parse::<i64>() {
                out.push(id);
            }
        }
        rest = &after[end..];
    }
}

/// Safe subset of `HtmlTextHelper#html_to_text(html, preserve_links: true)`.
fn safe_html_to_text(html: Option<&str>) -> Result<Option<String>, ProjectionError> {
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
    Err(ProjectionError::Missing("html_to_text"))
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
