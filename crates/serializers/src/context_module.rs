//! `Api::V1::ContextModule#module_json`, `#module_item_json`, `#content_details`,
//! and `Api::V1::ModuleAssignmentOverride#module_assignment_overrides_json`
//! (`lib/api/v1/context_module.rb`, `lib/api/v1/module_assignment_override.rb`).

use std::collections::{BTreeSet, HashMap, HashSet};

use canvas_db::modules_rows::{
    self as mdb, AssignmentBasicMeta, AttachmentMeta, ContentTagRow,
    ContextModuleRow, DiscussionMeta, ExternalToolMeta, ProgressionRow, QuizMeta, WikiPageMeta,
    uniq_i64,
};
use canvas_policy::Policy;
use canvas_policy::ids::{CourseId, UserId};
use chrono::NaiveDateTime;
use serde_json::{Map, Value, json};

use crate::assignment::{AssignmentNeed, AssignmentRows, AssignmentView};
use crate::attachment::{AttachmentNeed, AttachmentRows};
use crate::locked_for::{ContextModuleLock, LockInfo, locked_json};
use crate::{Json, ProjectionError, opt, time};

pub const MAX_INLINE_ITEMS: usize = 100;

/// Keep stored data errors distinct from missing serializer inputs.
/// The web layer needs the offending value to reproduce a Ruby exception.
#[derive(Debug)]
pub enum ModuleError {
    Projection(ProjectionError),
    Stored(mdb::StoredYamlError),
}

impl From<ProjectionError> for ModuleError {
    fn from(e: ProjectionError) -> Self {
        Self::Projection(e)
    }
}

impl From<mdb::StoredYamlError> for ModuleError {
    fn from(e: mdb::StoredYamlError) -> Self {
        Self::Stored(e)
    }
}

/// Maps Canvas model class names to API type names (`Api::API_DATA_TYPE`).
pub fn api_data_type(content_type: &str) -> &str {
    match content_type {
        "Attachment" => "File",
        "WikiPage" => "Page",
        "DiscussionTopic" => "Discussion",
        "Assignment" => "Assignment",
        "Quizzes::Quiz" => "Quiz",
        "ContextModuleSubHeader" => "SubHeader",
        "ExternalUrl" => "ExternalUrl",
        "ContextExternalTool" => "ExternalTool",
        "ContextModule" => "Module",
        "ContentTag" => "ModuleItem",
        other => other,
    }
}

/// Inverse of `api_data_type` (case-insensitive, `Api.api_type_to_canvas_name`).
pub fn api_type_to_canvas_name(api_type: &str) -> Option<&'static str> {
    match api_type.to_ascii_lowercase().as_str() {
        "file" => Some("Attachment"),
        "page" => Some("WikiPage"),
        "discussion" => Some("DiscussionTopic"),
        "assignment" => Some("Assignment"),
        "quiz" => Some("Quizzes::Quiz"),
        "subheader" => Some("ContextModuleSubHeader"),
        "externalurl" => Some("ExternalUrl"),
        "externaltool" => Some("ContextExternalTool"),
        "module" => Some("ContextModule"),
        "moduleitem" => Some("ContentTag"),
        _ => None,
    }
}

/// Formats a non-negative integer duration in seconds as Ruby ActiveSupport::Duration#iso8601.
pub fn format_iso8601_duration(total_secs: i64) -> String {
    if total_secs == 0 {
        return "PT0S".into();
    }
    let neg = total_secs < 0;
    let mut rem = total_secs.unsigned_abs();
    let days = rem / 86_400;
    rem %= 86_400;
    let hours = rem / 3_600;
    rem %= 3_600;
    let mins = rem / 60;
    let secs = rem % 60;
    let mut s = String::new();
    if neg {
        s.push('-');
    }
    s.push('P');
    if days > 0 {
        s.push_str(&format!("{days}D"));
    }
    if hours > 0 || mins > 0 || secs > 0 {
        s.push('T');
        if hours > 0 {
            s.push_str(&format!("{hours}H"));
        }
        if mins > 0 {
            s.push_str(&format!("{mins}M"));
        }
        if secs > 0 {
            s.push_str(&format!("{secs}S"));
        }
    }
    s
}

/// What a `module_json` / `module_item_json` batch needs loaded from Postgres.
#[derive(Clone, Debug, Default)]
pub struct ModuleNeed {
    pub course_id: i64,
    pub modules: Vec<i64>,
    pub tags: Vec<i64>,
    pub viewer: Option<i64>,
    pub include_content_details: bool,
    pub include_estimated_durations: bool,
    /// Load `content_tags` belonging to `modules` automatically.
    pub load_module_tags: bool,
    pub include_unpublished_tags: bool,
    /// When `viewer` is a student/observer, compute DA-filtered tag visibility.
    pub filter_da: bool,
    /// User IDs used for DA visibility (typically `[viewer]` or `[viewer] + observed_student_ids`).
    pub da_user_ids: Vec<i64>,
}

/// Preloaded rows for `module_json` and `module_item_json`.
#[derive(Default)]
pub struct ModuleRows {
    pub course_id: i64,
    pub modules: HashMap<i64, ContextModuleRow>,
    /// All non-deleted module names in the course (for `prerequisite_module_ids` filtering).
    pub module_names: HashMap<i64, String>,
    pub tags: HashMap<i64, ContentTagRow>,
    /// `module_id` -> tag IDs in `ORDER BY position, title`.
    pub module_tag_ids: HashMap<i64, Vec<i64>>,
    pub wiki_pages: HashMap<i64, WikiPageMeta>,
    pub wiki_front_pages: HashMap<i64, String>,
    pub attachments: HashMap<i64, AttachmentMeta>,
    pub quizzes: HashMap<i64, QuizMeta>,
    pub discussions: HashMap<i64, DiscussionMeta>,
    pub external_tools: HashMap<i64, ExternalToolMeta>,
    pub assignments_basic: HashMap<i64, AssignmentBasicMeta>,
    pub assignment_ids_with_subs: HashSet<i64>,
    pub quiz_ids_with_subs: HashSet<i64>,
    pub discussion_ids_with_entries: HashSet<i64>,
    /// Durations in seconds, including the database projection of calendar units.
    pub tag_durations: HashMap<i64, i64>,
    /// Content-level durations keyed by `(content_type, content_id)`.
    pub content_durations: HashMap<(&'static str, i64), i64>,
    /// DA-filtered visible IDs when `filter_da` was requested.
    pub da_filtered: bool,
    pub da_has_selective_release: bool,
    pub visible_assignment_ids: HashSet<i64>,
    pub visible_wiki_page_ids: HashSet<i64>,
    pub visible_quiz_ids: HashSet<i64>,
    pub visible_discussion_ids: HashSet<i64>,
    /// Reused shared serializer rows for `content_details` on Assignments and Attachments.
    pub assignment_rows: Option<AssignmentRows>,
    /// `HostUrl.default_host`, for local-storage thumbnail URLs in `content_details`;
    /// Required for files with local thumbnails.
    pub thumbnail_host: Option<String>,
    /// `HostUrl.protocol`, which `authenticated_s3_url` puts before it.
    pub thumbnail_protocol: &'static str,
    pub media_thumbnails: HashMap<i64, String>,
    pub attachment_rows: Option<AttachmentRows>,
    /// Progressions for `viewer` across loaded modules (used by `locked_for?`).
    pub viewer_progressions: HashMap<i64, ProgressionRow>,
    /// `Course#user_has_been_observer?(viewer)`; required for gated contentless tags.
    pub viewer_observer: Option<bool>,
    /// The first locking module, or an accessible tag, after evaluating progressions.
    pub content_locks: HashMap<(&'static str, i64), Option<canvas_policy::module_lock::LockedModuleInfo>>,
}

impl ModuleRows {
    pub fn policy_scopes(
        &self,
        viewer: Option<i64>,
        domain_root: i64,
    ) -> (
        canvas_policy::enrollment_facts::GroupScope,
        canvas_policy::coursework_facts::CourseworkScope,
    ) {
        let (groups, mut coursework) = self.assignment_rows.as_ref()
            .map(|rows| rows.policy_scopes(viewer, domain_root))
            .unwrap_or_default();
        coursework.discussion_topics.extend(self.discussions.values()
            .filter(|d| d.assignment_id.is_none() && (d.has_active_overrides || d.root_topic_id.is_some()))
            .map(|d| d.id));
        (groups, coursework)
    }

    pub async fn load(
        pool: &canvas_db::PgPool,
        need: &ModuleNeed,
        domain_root: i64,
        now: NaiveDateTime,
    ) -> Result<ModuleRows, canvas_db::Error> {
        let mut r = ModuleRows {
            course_id: need.course_id,
            ..ModuleRows::default()
        };

        let mut mod_ids = uniq_i64(need.modules.iter().copied());
        let explicit_tags = mdb::content_tags_by_ids(pool, &uniq_i64(need.tags.iter().copied())).await?;
        for t in &explicit_tags {
            if let Some(mid) = t.context_module_id {
                mod_ids.push(mid);
            }
        }
        mod_ids = uniq_i64(mod_ids);

        let mods = mdb::context_modules_by_ids(pool, &mod_ids).await?;
        for m in mods {
            r.modules.insert(m.id, m);
        }
        r.module_names = mdb::context_module_names_not_deleted(pool, need.course_id).await?;

        let mut all_tags = explicit_tags;
        if need.load_module_tags && !mod_ids.is_empty() {
            let mod_tags =
                mdb::context_module_tags_for_modules(pool, &mod_ids, need.include_unpublished_tags)
                    .await?;
            for t in &mod_tags {
                if let Some(mid) = t.context_module_id {
                    r.module_tag_ids.entry(mid).or_default().push(t.id);
                }
            }
            all_tags.extend(mod_tags);
        }

        for t in all_tags {
            r.tags.insert(t.id, t);
        }

        // Collect content IDs by type
        let mut wp_ids = Vec::new();
        let mut att_ids = Vec::new();
        let mut quiz_ids = Vec::new();
        let mut disc_ids = Vec::new();
        let mut tool_ids = Vec::new();
        let mut asg_ids = Vec::new();

        for t in r.tags.values() {
            let Some(cid) = t.content_id else { continue };
            if cid <= 0 {
                continue;
            }
            match t.content_type_str() {
                "WikiPage" => wp_ids.push(cid),
                "Attachment" => att_ids.push(cid),
                "Quizzes::Quiz" | "Quiz" => quiz_ids.push(cid),
                "DiscussionTopic" => disc_ids.push(cid),
                "ContextExternalTool" => tool_ids.push(cid),
                "Assignment" => asg_ids.push(cid),
                _ => {}
            }
        }

        wp_ids = uniq_i64(wp_ids);
        att_ids = uniq_i64(att_ids);
        quiz_ids = uniq_i64(quiz_ids);
        disc_ids = uniq_i64(disc_ids);
        tool_ids = uniq_i64(tool_ids);
        asg_ids = uniq_i64(asg_ids);

        r.wiki_pages = mdb::wiki_pages_meta(pool, &wp_ids).await?;
        let wiki_ids = uniq_i64(r.wiki_pages.values().map(|w| w.wiki_id));
        r.wiki_front_pages = mdb::wiki_front_page_urls(pool, &wiki_ids).await?;
        r.attachments = mdb::attachments_meta(pool, &att_ids).await?;
        r.quizzes = mdb::quizzes_meta(pool, &quiz_ids).await?;
        r.discussions = mdb::discussions_meta(pool, &disc_ids).await?;
        r.external_tools = mdb::external_tools_meta(pool, &tool_ids).await?;

        // Include linked assignment_ids from quizzes/discussions/wiki_pages for `unpublishable`
        let linked_asg_ids = uniq_i64(
            asg_ids
                .iter()
                .copied()
                .chain(r.quizzes.values().filter_map(|q| q.assignment_id))
                .chain(r.discussions.values().filter_map(|d| d.assignment_id))
                .chain(r.wiki_pages.values().filter_map(|w| w.assignment_id)),
        );
        r.assignments_basic = mdb::assignments_basic_meta(pool, &linked_asg_ids).await?;
        r.assignment_ids_with_subs =
            mdb::assignment_ids_with_submissions(pool, &linked_asg_ids).await?;
        r.quiz_ids_with_subs = mdb::quiz_ids_with_submissions(pool, &quiz_ids).await?;
        r.discussion_ids_with_entries =
            mdb::discussion_ids_with_student_entries(pool, need.course_id, &disc_ids).await?;

        if need.include_estimated_durations {
            let tag_ids: Vec<i64> = r.tags.keys().copied().collect();
            let durs = mdb::estimated_durations_batch(
                pool,
                &tag_ids,
                &asg_ids,
                &att_ids,
                &wp_ids,
                &disc_ids,
                &quiz_ids,
            )
            .await?;
            for d in durs {
                let Some(secs) = d.duration_secs else { continue };
                if let Some(tid) = d.content_tag_id {
                    r.tag_durations.insert(tid, secs);
                }
                if let Some(id) = d.assignment_id {
                    r.content_durations.insert(("Assignment", id), secs);
                }
                if let Some(id) = d.attachment_id {
                    r.content_durations.insert(("Attachment", id), secs);
                }
                if let Some(id) = d.wiki_page_id {
                    r.content_durations.insert(("WikiPage", id), secs);
                }
                if let Some(id) = d.discussion_topic_id {
                    r.content_durations
                        .insert(("DiscussionTopic", id), secs);
                }
                if let Some(id) = d.quiz_id {
                    r.content_durations
                        .insert(("Quizzes::Quiz", id), secs);
                }
            }
        }

        if need.filter_da && !need.da_user_ids.is_empty() {
            r.da_filtered = true;
            r.da_has_selective_release =
                mdb::course_has_selective_release_overrides(pool, need.course_id).await?;
            if r.da_has_selective_release {
                if !asg_ids.is_empty() || !disc_ids.is_empty() {
                    r.visible_assignment_ids = mdb::visible_assignment_ids_for_students(
                        pool,
                        need.course_id,
                        &need.da_user_ids,
                    )
                    .await?;
                }
                if !wp_ids.is_empty() {
                    r.visible_wiki_page_ids = mdb::visible_wiki_page_ids_for_students(
                        pool,
                        need.course_id,
                        &need.da_user_ids,
                    )
                    .await?;
                }
                if !quiz_ids.is_empty() {
                    r.visible_quiz_ids = mdb::visible_quiz_ids_for_students(
                        pool,
                        need.course_id,
                        &need.da_user_ids,
                    )
                    .await?;
                }
                if !disc_ids.is_empty() {
                    r.visible_discussion_ids = mdb::visible_discussion_ids_for_students(
                        pool,
                        need.course_id,
                        &need.da_user_ids,
                        &r.visible_assignment_ids,
                    )
                    .await?;
                }
            }
        }

        if need.include_content_details {
            let detail_asg_ids = uniq_i64(
                asg_ids
                    .iter()
                    .copied()
                    .chain(r.discussions.values().filter_map(|d| d.assignment_id))
                    .chain(r.quizzes.values().filter_map(|q| q.assignment_id))
                    .chain(r.wiki_pages.values().filter_map(|p| p.assignment_id)),
            );
            if !detail_asg_ids.is_empty() {
                let aneed = AssignmentNeed {
                    course: Some(need.course_id),
                    assignments: detail_asg_ids,
                    viewer: need.viewer,
                    ..AssignmentNeed::default()
                };
                r.assignment_rows = Some(AssignmentRows::load(pool, &aneed, domain_root, now).await?);
            }
            if !att_ids.is_empty() {
                let fneed = AttachmentNeed {
                    attachments: att_ids.clone(),
                    now: Some(now),
                    ..AttachmentNeed::default()
                };
                r.attachment_rows = Some(AttachmentRows::load(pool, &fneed, domain_root).await?);
            }
            if let Some(uid) = need.viewer {
                for p in mdb::progressions_for_user(pool, uid, &mod_ids).await? {
                    if let Some(mid) = p.context_module_id {
                        r.viewer_progressions.insert(mid, p);
                    }
                }
            }
        }

        Ok(r)
    }

    pub fn estimated_duration_secs(&self, tag: &ContentTagRow) -> Option<i64> {
        let ct = tag.content_type_str();
        let content_dur = match ct {
            "Attachment" | "Assignment" | "WikiPage" | "Quizzes::Quiz" | "DiscussionTopic" => {
                tag.content_id
                    .and_then(|cid| self.content_durations.get(&(ct, cid)).copied())
            }
            _ => None,
        };
        content_dur.or_else(|| self.tag_durations.get(&tag.id).copied())
    }
}

/// Arguments for `module_json`.
#[derive(Clone, Debug, Default)]
pub struct ModuleArgs<'a> {
    pub module_id: i64,
    pub progression: Option<&'a ProgressionRow>,
    pub includes: &'a [String],
    pub can_view_published: bool,
    pub can_have_estimated_time: bool,
    pub can_have_requirement_count: bool,
    pub search_term: Option<&'a str>,
    pub frame_external_urls: bool,
    pub only: Option<&'a [String]>,
}

/// Arguments for `module_item_json`.
#[derive(Clone, Debug, Default)]
pub struct ModuleItemArgs<'a> {
    pub tag_id: i64,
    pub module_id: Option<i64>,
    pub progression: Option<&'a ProgressionRow>,
    pub includes: &'a [String],
    pub can_view_published: Option<bool>,
    pub can_have_estimated_time: bool,
    pub frame_external_urls: bool,
    pub only: Option<&'a [String]>,
    pub for_admin: bool,
}

/// One request's serializer context for `module_json` / `module_item_json`.
pub struct ModuleView<'a> {
    pub p: &'a Policy<'a>,
    pub rows: &'a ModuleRows,
    pub assignment_view: Option<AssignmentView<'a>>,
    pub viewer: Option<i64>,
    pub domain_root: i64,
    pub origin: &'a str,
    pub now: NaiveDateTime,
}

impl<'a> ModuleView<'a> {
    fn me(&self) -> Option<UserId> {
        self.viewer.map(UserId)
    }

    fn cm_can(&self, module_id: i64, right: &str) -> bool {
        self.p
            .grants(self.p.context_module(module_id), self.me(), right)
    }

    fn visible_tags_for_module(&self, module_id: i64) -> Result<Vec<&'a ContentTagRow>, ProjectionError> {
        let is_teacher = self.cm_can(module_id, "read_as_admin");
        let ids = self
            .rows
            .module_tag_ids
            .get(&module_id)
            .map(Vec::as_slice)
            .unwrap_or(&[]);
        let mut tags: Vec<&'a ContentTagRow> = ids
            .iter()
            .filter_map(|id| self.rows.tags.get(id))
            .filter(|t| if is_teacher { !t.deleted() } else { t.active() })
            .collect();

        if !is_teacher && self.viewer.is_some() && self.rows.da_filtered && self.rows.da_has_selective_release {
            tags.retain(|t| match t.content_type_str() {
                "Assignment" => t
                    .content_id
                    .is_some_and(|cid| self.rows.visible_assignment_ids.contains(&cid)),
                "WikiPage" => t
                    .content_id
                    .is_some_and(|cid| self.rows.visible_wiki_page_ids.contains(&cid)),
                "Quizzes::Quiz" | "Quiz" => t
                    .content_id
                    .is_some_and(|cid| self.rows.visible_quiz_ids.contains(&cid)),
                "DiscussionTopic" => t
                    .content_id
                    .is_some_and(|cid| self.rows.visible_discussion_ids.contains(&cid)),
                _ => true,
            });
        }
        Ok(tags)
    }

    /// `Api::V1::ContextModule#module_json`.
    /// Returns `Ok(None)` when `include[]=items` + `search_term` matches neither the
    /// module name nor any item title (matching Ruby's `return nil if tags.count == 0`).
    pub fn module_json(
        &self,
        args: &ModuleArgs<'_>,
    ) -> Result<Option<Map<String, Value>>, ModuleError> {
        let cm = self
            .rows
            .modules
            .get(&args.module_id)
            .ok_or(ProjectionError::Missing("context_module not loaded"))?;

        let prereqs = mdb::parse_prerequisites(cm.prerequisites.as_deref())?;
        let reqs = mdb::parse_completion_requirements(cm.completion_requirements.as_deref())?;

        let mut h = Map::new();
        // MODULE_JSON_ATTRS = %w[id position name unlock_at] (Rails api_json preserves only: order)
        h.insert("id".into(), cm.id.into());
        h.insert("position".into(), opt(cm.position));
        h.insert("name".into(), opt(cm.name.clone()));
        h.insert("unlock_at".into(), time(cm.unlock_at));
        h.insert(
            "require_sequential_progress".into(),
            cm.require_sequential_progress.unwrap_or(false).into(),
        );
        let req_type = if !reqs.is_empty() && cm.requirement_count == Some(1) {
            "one"
        } else {
            "all"
        };
        h.insert("requirement_type".into(), req_type.into());
        if args.can_have_requirement_count {
            h.insert("requirement_count".into(), opt(cm.requirement_count));
        }
        h.insert("publish_final_grade".into(), cm.publish_final_grade().into());

        // ContextModule#prerequisites filters against Course's non-deleted modules
        let prereq_ids: Vec<Value> = prereqs
            .iter()
            .filter(|p| p.kind == "context_module" && self.rows.module_names.contains_key(&p.id))
            .map(|p| Value::from(p.id))
            .collect();
        h.insert("prerequisite_module_ids".into(), Value::Array(prereq_ids));

        if let Some(prog) = args.progression {
            h.insert("state".into(), prog.workflow_state.clone().into());
            h.insert("completed_at".into(), time(prog.completed_at));
        }

        let can_view_published = self.cm_can(cm.id, "update") || args.can_view_published;
        if can_view_published {
            h.insert("published".into(), cm.active().into());
        }

        let mut tags = self.visible_tags_for_module(cm.id)?;
        let count = tags.len();
        h.insert("items_count".into(), (count as i64).into());
        h.insert(
            "items_url".into(),
            Value::String(format!(
                "{}/api/v1/courses/{}/modules/{}/items",
                self.origin,
                canvas_core::id::GlobalId(cm.context_id).to_param(),
                canvas_core::id::GlobalId(cm.id).to_param()
            )),
        );

        let inc_durations = args.includes.iter().any(|s| s == "estimated_durations");
        if inc_durations && args.can_have_estimated_time {
            let mut sum: i64 = 0;
            for t in &tags {
                if let Some(s) = self.rows.estimated_duration_secs(t) {
                    sum += s;
                }
            }
            h.insert(
                "estimated_duration".into(),
                if sum == 0 {
                    Value::Null
                } else {
                    Value::String(format_iso8601_duration(sum))
                },
            );
        }

        let inc_items = args.includes.iter().any(|s| s == "items");
        if inc_items && count <= MAX_INLINE_ITEMS {
            if let Some(st) = args.search_term.filter(|s| !s.is_empty()) {
                let name_matches = cm
                    .name
                    .as_deref()
                    .is_some_and(|n| matches_search_term(n, st));
                if !name_matches {
                    tags.retain(|t| {
                        t.title
                            .as_deref()
                            .is_some_and(|title| matches_search_term(title, st))
                    });
                    if tags.is_empty() {
                        return Ok(None);
                    }
                }
            }
            let item_includes: Vec<String> = args
                .includes
                .iter()
                .filter(|s| s.as_str() == "content_details" || s.as_str() == "estimated_durations")
                .cloned()
                .collect();
            let mut items_out = Vec::with_capacity(tags.len());
            for tag in tags {
                let item_json = self.module_item_json(&ModuleItemArgs {
                    tag_id: tag.id,
                    module_id: Some(cm.id),
                    progression: args.progression,
                    includes: &item_includes,
                    can_view_published: Some(args.can_view_published),
                    can_have_estimated_time: args.can_have_estimated_time,
                    frame_external_urls: args.frame_external_urls,
                    only: args.only,
                    for_admin: false,
                })?;
                items_out.push(Value::Object(item_json));
            }
            h.insert("items".into(), Value::Array(items_out));
        }

        Ok(Some(h))
    }

    /// `Api::V1::ContextModule#module_item_json`.
    pub fn module_item_json(&self, args: &ModuleItemArgs<'_>) -> Result<Map<String, Value>, ModuleError> {
        let tag = self
            .rows
            .tags
            .get(&args.tag_id)
            .ok_or(ProjectionError::Missing("content_tag not loaded"))?;
        let mid = args
            .module_id
            .or(tag.context_module_id)
            .ok_or(ProjectionError::Missing("content_tag missing context_module_id"))?;
        let cm = self
            .rows
            .modules
            .get(&mid)
            .ok_or(ProjectionError::Missing("context_module not loaded"))?;

        let ct = tag.content_type_str();
        let reqs = mdb::parse_completion_requirements(cm.completion_requirements.as_deref())?;

        // Check `params[:only]` early? No, Rails builds hash then slices, but only needs id, title, type.
        if let Some(only) = args.only {
            let mut h = Map::new();
            h.insert("id".into(), tag.id.into());
            h.insert("title".into(), opt(tag.title.clone()));
            if only.iter().any(|s| s == "type") {
                h.insert("type".into(), self.content_type_class(tag).into());
            }
            return Ok(h);
        }

        let mut h = Map::new();
        // MODULE_ITEM_JSON_ATTRS = %w[id position title indent] + ContentTag#as_json `methods: :quiz_lti`
        h.insert("id".into(), tag.id.into());
        h.insert("position".into(), opt(tag.position));
        h.insert("title".into(), opt(tag.title.clone()));
        h.insert("indent".into(), tag.indent.unwrap_or(0).into());
        h.insert("quiz_lti".into(), self.tag_quiz_lti(tag).into());
        h.insert("type".into(), opt(tag.content_type.as_deref().map(api_data_type)));
        h.insert("module_id".into(), mid.into());

        // html_url
        if ct != "ContextModuleSubHeader" {
            let html_url = if ct == "ExternalUrl" && !args.frame_external_urls {
                format!(
                    "{}/api/v1/courses/{}/module_item_redirect/{}",
                    self.origin, cm.context_id, tag.id
                )
            } else {
                format!(
                    "{}/courses/{}/modules/items/{}",
                    self.origin, cm.context_id, tag.id
                )
            };
            h.insert("html_url".into(), Value::String(html_url));
        }

        // content_id
        if !matches!(ct, "WikiPage" | "ContextModuleSubHeader" | "ExternalUrl") {
            h.insert("content_id".into(), opt(tag.content_id));
        }

        // page_url + publish_at (WikiPage only has publish_at)
        let mut wiki_url_opt: Option<&str> = None;
        if ct == "WikiPage" {
            let cid = tag.content_id.ok_or(ProjectionError::Missing("wiki_page tag missing content_id"))?;
            let wp = self
                .rows
                .wiki_pages
                .get(&cid)
                .ok_or(ProjectionError::Missing("wiki_page not loaded"))?;
            let url = match wp.lookup_slug.as_deref() {
                Some(slug) if self.p.feature_enabled(self.p.site_admin(), "permanent_page_links") => slug,
                _ => wp.url.as_deref().unwrap_or(""),
            };
            wiki_url_opt = Some(url);
            h.insert("page_url".into(), Value::String(url.to_string()));
            h.insert("publish_at".into(), time(wp.publish_at));
        }

        // url (API endpoint)
        let api_url = match ct {
            "Quizzes::Quiz" | "Quiz" => {
                let cid = tag.content_id.ok_or(ProjectionError::Missing("quiz tag missing content_id"))?;
                Some(format!(
                    "{}/api/v1/courses/{}/quizzes/{}",
                    self.origin, canvas_core::id::GlobalId(cm.context_id).to_param(), canvas_core::id::GlobalId(cid).to_param()
                ))
            }
            "DiscussionTopic" => {
                let cid = tag
                    .content_id
                    .ok_or(ProjectionError::Missing("discussion tag missing content_id"))?;
                Some(format!(
                    "{}/api/v1/courses/{}/discussion_topics/{}",
                    self.origin, canvas_core::id::GlobalId(cm.context_id).to_param(), canvas_core::id::GlobalId(cid).to_param()
                ))
            }
            "Assignment" => {
                let cid = tag
                    .content_id
                    .ok_or(ProjectionError::Missing("assignment tag missing content_id"))?;
                Some(format!(
                    "{}/api/v1/courses/{}/assignments/{}",
                    self.origin, canvas_core::id::GlobalId(cm.context_id).to_param(), canvas_core::id::GlobalId(cid).to_param()
                ))
            }
            "WikiPage" => {
                let page_url = wiki_url_opt.unwrap_or("");
                Some(format!(
                    "{}/api/v1/courses/{}/pages/{}",
                    self.origin, canvas_core::id::GlobalId(cm.context_id).to_param(), page_url
                ))
            }
            "Attachment" => {
                let cid = tag
                    .content_id
                    .ok_or(ProjectionError::Missing("attachment tag missing content_id"))?;
                Some(format!(
                    "{}/api/v1/courses/{}/files/{}",
                    self.origin, canvas_core::id::GlobalId(cm.context_id).to_param(), canvas_core::id::GlobalId(cid).to_param()
                ))
            }
            "ContextExternalTool" => {
                let base = format!(
                    "{}/api/v1/courses/{}/external_tools/sessionless_launch",
                    self.origin, canvas_core::id::GlobalId(cm.context_id).to_param()
                );
                let tool = tag
                    .content_id
                    .and_then(|cid| self.rows.external_tools.get(&cid));
                let query = if let Some(t) = tool {
                    if t.tool_id.is_some() {
                        let u = tag.url.as_deref().or(t.url.as_deref()).unwrap_or("");
                        format!("id={}&url={}", t.id, rails_query_escape(u))
                    } else if tag.content_id.is_some() {
                        format!("launch_type=module_item&module_item_id={}", tag.id)
                    } else {
                        let u = tag.url.as_deref().or(t.url.as_deref()).unwrap_or("");
                        format!("url={}", rails_query_escape(u))
                    }
                } else {
                    match tag.url.as_deref() {
                        Some(u) => format!("url={}", rails_query_escape(u)),
                        None => "url=".to_string(),
                    }
                };
                Some(format!("{base}?{query}"))
            }
            _ => None,
        };
        if let Some(u) = api_url {
            h.insert("url".into(), Value::String(u));
        }

        if matches!(ct, "ExternalUrl" | "ContextExternalTool") {
            h.insert("external_url".into(), opt(tag.url.clone()));
            h.insert("new_tab".into(), opt(tag.new_tab));
        }

        // completion_requirement
        if let Some(criterion) = reqs.iter().find(|r| r.id == tag.id) {
            let mut ch = Map::new();
            ch.insert("type".into(), criterion.kind.clone().into());
            if criterion.kind == "min_score" {
                ch.insert("min_score".into(), float_or_null(criterion.min_score));
            }
            if criterion.kind == "min_percentage" {
                ch.insert(
                    "min_percentage".into(),
                    float_or_null(criterion.min_percentage),
                );
            }
            if let Some(prog) = args.progression {
                let met = mdb::parse_requirements_met(prog.requirements_met.as_deref())?;
                let completed = met
                    .iter()
                    .any(|r| r.id == tag.id && r.kind == criterion.kind);
                ch.insert("completed".into(), completed.into());
            }
            h.insert("completion_requirement".into(), Value::Object(ch));
        }

        // published & unpublishable
        let can_view_published = args
            .can_view_published
            .unwrap_or_else(|| self.cm_can(cm.id, "update"));
        if can_view_published {
            h.insert("published".into(), tag.active().into());
            h.insert("unpublishable".into(), self.module_item_unpublishable(tag).into());
        }

        // content_details
        if args.includes.iter().any(|s| s == "content_details") {
            let details = self.content_details_for(tag, cm, args.for_admin, args.progression)?;
            h.insert("content_details".into(), Value::Object(details));
        }

        // estimated_duration
        if args.can_have_estimated_time
            && args.includes.iter().any(|s| s == "estimated_durations")
        {
            let dur = match self.rows.estimated_duration_secs(tag) {
                Some(s) if s != 0 => Value::String(format_iso8601_duration(s)),
                _ => Value::Null,
            };
            h.insert("estimated_duration".into(), dur);
        }

        // mastery_paths
        if args.includes.iter().any(|s| s == "mastery_paths") {
            // Only index passes conditional_release_rules. It projects
            // those separately. Show calls rules_for(nil, nil, nil).
            h.insert("mastery_paths".into(), Value::Null);
        }

        Ok(h)
    }

    /// `Api::V1::ContextModule#content_details(content_tag, current_user, opts)`.
    pub fn content_details(
        &self,
        tag: &ContentTagRow,
        cm: &ContextModuleRow,
        for_admin: bool,
    ) -> Json {
        self.content_details_for(tag, cm, for_admin, None)
    }

    /// [`Self::content_details`] with the viewer's evaluated progression for `cm`, which
    /// decides module locks from prerequisites or sequential progress in `cm`.
    pub fn content_details_for(
        &self,
        tag: &ContentTagRow,
        cm: &ContextModuleRow,
        for_admin: bool,
        progression: Option<&ProgressionRow>,
    ) -> Json {
        let evaluated = tag.content_type.as_deref().zip(tag.content_id)
            .and_then(|key| self.rows.content_locks.get(&key));
        // `locked_by_module_item?` for content tagged in modules: `Some(false)` when a tag is
        // known open, `Some(true)` when every tag is known locked and the first tag is in
        // `cm`, `None` when Rails' progressions are needed.
        let module_status = |states: &[String],
                             unlocks: &[Option<chrono::NaiveDateTime>],
                             gated: &[bool],
                             mod_ids: &[i64],
                             positions: &[Option<i32>]|
         -> Option<bool> {
            if let Some(lock) = evaluated {
                return Some(lock.is_some());
            }
            if states.is_empty() {
                return Some(false);
            }
            let mut unknown = false;
            for i in 0..states.len() {
                let st = states[i].as_str();
                let future = unlocks[i].is_some_and(|u| u > self.now);
                let tag_locked = match st {
                    "deleted" => Some(false),
                    "unpublished" => Some(true),
                    _ if future => Some(true),
                    _ if !gated[i] => Some(false),
                    _ if mod_ids[i] == cm.id => progression.map(|p| {
                        p.workflow_state == "locked"
                            || (cm.require_sequential_progress == Some(true)
                                && positions[i].is_some_and(|tp| p.current_position.is_some_and(|cp| cp < tp)))
                    }),
                    _ => None,
                };
                match tag_locked {
                    Some(false) => return Some(false),
                    None => unknown = true,
                    Some(true) => {}
                }
            }
            if unknown || mod_ids[0] != cm.id {
                None
            } else {
                Some(true)
            }
        };
        let module_lock = |asset_string: String| LockInfo {
            asset_string,
            unlock_at: None,
            lock_at: None,
            can_view: None,
            context_module: Some(match evaluated.and_then(Option::as_ref) {
                Some(m) => ContextModuleLock {
                    id: m.id, name: m.name.clone(), context_type: m.context_type.clone(),
                    context_id: m.context_id, workflow_state: m.workflow_state.clone(), unlock_at: m.unlock_at.map(Into::into),
                },
                None => ContextModuleLock {
                    id: cm.id, name: cm.name.clone(), context_type: cm.context_type.clone(),
                    context_id: cm.context_id, workflow_state: cm.workflow_state.clone(), unlock_at: cm.unlock_at,
                },
            }),
            manually_locked: None,
            missing_permission: None,
        };
        let paced = self.p.facts.courses.get(&CourseId(cm.context_id))
            .is_some_and(|c| c.settings.truthy("enable_course_paces"));
        let date_lock = |asset_string, unlock_at: Option<canvas_db::civil_date::WideTime>, lock_at: Option<canvas_db::civil_date::WideTime>, can_view| LockInfo {
            asset_string,
            unlock_at,
            lock_at,
            can_view,
            context_module: None,
            manually_locked: None,
            missing_permission: None,
        };
        let mut details = Map::new();
        let ct = tag.content_type_str();
        match ct {
            "Assignment" => {
                let cid = tag
                    .content_id
                    .ok_or(ProjectionError::Missing("assignment tag missing content_id"))?;
                self.assignment_content_details(cid, cm, "assignment", for_admin, &mut details)?;
            }
            "Attachment" => {
                let cid = tag
                    .content_id
                    .ok_or(ProjectionError::Missing("attachment tag missing content_id"))?;
                let att = self
                    .rows
                    .attachments
                    .get(&cid)
                    .ok_or(ProjectionError::Missing("attachment not loaded"))?;
                // `details[:usage_rights] = attachment.usage_rights`, rendered with its JSON root.
                if let Some(raw) = att.usage_rights_json.as_deref() {
                    let ur: Value = serde_json::from_str(raw)
                        .map_err(|_| ProjectionError::Missing("content_details attachment usage_rights"))?;
                    details.insert("usage_rights".into(), json!({ "usage_rights": ur }));
                }
                if att.locked == Some(true) {
                    details.insert("locked".into(), Value::Bool(true));
                }
                // Folder chain (the file's folder first) for `hidden?` and `Folder.is_locked?`.
                let chain: Vec<Value> = match att.folder_chain_json.as_deref() {
                    Some(raw) => serde_json::from_str(raw).map_err(|_| ProjectionError::Missing("attachment folder chain"))?,
                    None => vec![],
                };
                let ts = |v: &Value, k: &str| {
                    v.get(k).and_then(Value::as_str).and_then(|t| {
                        chrono::NaiveDateTime::parse_from_str(t, "%Y-%m-%dT%H:%M:%S%.f").ok()
                    })
                };
                let folder_hidden =
                    chain.iter().any(|f| f.get("workflow_state").and_then(Value::as_str) == Some("hidden"));
                let folder_locked = chain.iter().any(|f| {
                    f.get("locked").and_then(Value::as_bool) == Some(true)
                        || ts(f, "lock_at").is_some_and(|l| self.now > l)
                        || ts(f, "unlock_at").is_some_and(|u| self.now < u)
                });
                if att.file_state.as_deref() == Some("hidden") || folder_hidden {
                    details.insert("hidden".into(), Value::Bool(true));
                }
                if let Some(dn) = att.display_name.as_deref() {
                    details.insert("display_name".into(), Value::String(dn.to_string()));
                }
                if let Some(u) = att.unlock_at {
                    details.insert("unlock_at".into(), time(Some(u)));
                }
                if let Some(l) = att.lock_at {
                    details.insert("lock_at".into(), time(Some(l)));
                }
                if !for_admin {
                    // `authenticated_thumbnail_url` -> `Attachment#thumbnail_url`: nil without a
                    // `thumb` thumbnail or a media object (not inst-fs hosted in this setup).
                    // `Thumbnail#cached_s3_url` on local storage: `local_storage_path`.
                    let thumb = match (att.thumb_id, att.media_id.as_ref(), self.rows.thumbnail_host.as_deref()) {
                        (None, None, _) => Value::Null,
                        (None, Some(_), _) => Value::String(self.rows.media_thumbnails.get(&cid)
                            .ok_or(ProjectionError::NilMethod("[]"))?.clone()),
                        (Some(tid), _, Some(host)) => {
                            let root = cm.root_account_id.unwrap_or(self.domain_root);
                            let mut url = format!("{}://{host}/images/thumbnails/show/{tid}", self.rows.thumbnail_protocol);
                            if !self.p.feature_enabled(canvas_policy::ids::AccountId(root), "file_association_access") {
                                url.push('/');
                                url.push_str(att.thumb_uuid.as_deref().unwrap_or(""));
                            }
                            Value::String(url)
                        }
                        _ => return Err(ProjectionError::Missing("content_details attachment thumbnail_url")),
                    };
                    details.insert("thumbnail_url".into(), thumb);
                    // `Attachment#locked_for?(user, check_policies: true)`
                    let asset = format!("attachment_{cid}");
                    let plain = |unlock_at: Option<chrono::NaiveDateTime>, lock_at: Option<chrono::NaiveDateTime>, manually_locked| LockInfo {
                        asset_string: asset.clone(),
                        unlock_at: unlock_at.map(Into::into),
                        lock_at: lock_at.map(Into::into),
                        can_view: None,
                        context_module: None,
                        manually_locked,
                        missing_permission: None,
                    };
                    let lock_info = if self.cm_can(cm.id, "read_as_admin") {
                        None
                    } else if att.locked == Some(true) || folder_locked {
                        Some(plain(None, None, Some(true)))
                    } else if att.unlock_at.is_some_and(|u| self.now < u) {
                        Some(plain(att.unlock_at, None, None))
                    } else if att.lock_at.is_some_and(|l| self.now > l) {
                        Some(plain(None, att.lock_at, None))
                    } else if att.could_be_locked == Some(true) {
                        match module_status(&att.tag_module_states, &att.tag_module_unlocks, &att.tag_module_gated, &att.tag_module_ids, &att.tag_positions) {
                            None => return Err(ProjectionError::Missing("content_details attachment lock_for non-admin")),
                            Some(false) => None,
                            Some(true) => {
                                let mut li = module_lock(asset.clone());
                                li.unlock_at = li.context_module.as_ref().and_then(|m| m.unlock_at).filter(|u| *u > self.now.into());
                                Some(li)
                            }
                        }
                    } else {
                        None
                    };
                    locked_json(
                        &mut details,
                        lock_info.as_ref(),
                        "file",
                        Some(cm.context_id),
                        self.origin,
                        self.now,
                    )?;
                }
            }
            "WikiPage" => {
                let cid = tag
                    .content_id
                    .ok_or(ProjectionError::Missing("wiki_page tag missing content_id"))?;
                let wp = self
                    .rows
                    .wiki_pages
                    .get(&cid)
                    .ok_or(ProjectionError::Missing("wiki_page not loaded"))?;
                // content_details reads the page's attributes, even for a graded page.
                // The assignment participates only in the non-admin lock check.
                let admin = self.cm_can(cm.id, "read_as_admin");
                if let Some(u) = wp.unlock_at {
                    details.insert("unlock_at".into(), time(Some(u)));
                }
                if let Some(l) = wp.lock_at {
                    details.insert("lock_at".into(), time(Some(l)));
                }
                if !for_admin {
                    let (asset, unlock, lock) = match wp.assignment_id {
                        Some(id) if !admin => {
                            let (_, unlock, lock) = self.overridden_assignment_dates(id)?;
                            (format!("assignment_{id}"), unlock, lock)
                        }
                        _ => (format!("wiki_page_{cid}"), wp.unlock_at.map(Into::into), wp.lock_at.map(Into::into)),
                    };
                    let lock_info = if admin {
                        None
                    } else if !paced && unlock.is_some_and(|u| u > self.now.into()) {
                        Some(date_lock(asset, unlock, None, None))
                    } else if wp.could_be_locked == Some(true)
                        && module_status(&wp.tag_module_states, &wp.tag_module_unlocks, &wp.tag_module_gated, &wp.tag_module_ids, &wp.tag_positions)
                            .ok_or(ProjectionError::Missing("content_details wiki_page locked_for non-admin"))?
                    {
                        Some(module_lock(format!("wiki_page_{cid}")))
                    } else if !paced && lock.is_some_and(|l| l < self.now.into()) {
                        Some(date_lock(asset, None, lock, None))
                    } else {
                        None
                    };
                    locked_json(
                        &mut details,
                        lock_info.as_ref(),
                        "page",
                        Some(cm.context_id),
                        self.origin,
                        self.now,
                    )?;
                }
            }
            "Quizzes::Quiz" | "Quiz" => {
                let cid = tag
                    .content_id
                    .ok_or(ProjectionError::Missing("quiz tag missing content_id"))?;
                let q = self
                    .rows
                    .quizzes
                    .get(&cid)
                    .ok_or(ProjectionError::Missing("quiz not loaded"))?;
                let q_admin = self.cm_can(cm.id, "read_as_admin");
                let q_status = module_status(&q.tag_module_states, &q.tag_module_unlocks, &q.tag_module_gated, &q.tag_module_ids, &q.tag_positions);
                // `item.overridden_for(user)`: a graded quiz's overrides are its assignment's.
                let (q_due, q_unlock, q_lock) = match (q.has_active_overrides, q.assignment_id) {
                    (true, Some(aid)) => self.overridden_assignment_dates(aid)?,
                    _ => (q.due_at.map(Into::into), q.unlock_at.map(Into::into), q.lock_at.map(Into::into)),
                };
                if let Some(d) = q_due {
                    details.insert("due_at".into(), time(Some(d)));
                }
                if let Some(u) = q_unlock {
                    details.insert("unlock_at".into(), time(Some(u)));
                }
                if let Some(l) = q_lock {
                    details.insert("lock_at".into(), time(Some(l)));
                }
                if let Some(pp) = q.points_possible {
                    details.insert("points_possible".into(), float_or_null(Some(pp)));
                }
                if !for_admin {
                    let course_id = cm.context_id;
                    let q_asset = format!("quizzes:quiz_{cid}");
                    let course = &self.p.facts.courses[&CourseId(course_id)];
                    let manually_unlocked = self.viewer.is_some_and(|v| q.manually_unlocked_user_ids.contains(&v));
                    let lock_info = if manually_unlocked {
                        None
                    } else if !paced && q_unlock.is_some_and(|u| u > self.now.into()) {
                        Some(LockInfo {
                            asset_string: q_asset,
                            unlock_at: q_unlock,
                            lock_at: None,
                            can_view: None,
                            context_module: None,
                            manually_locked: None,
                            missing_permission: None,
                        })
                    } else if !paced && q_lock.is_some_and(|l| l <= self.now.into()) {
                        Some(LockInfo {
                            asset_string: q_asset,
                            unlock_at: None,
                            lock_at: q_lock,
                            can_view: Some(true),
                            context_module: None,
                            manually_locked: None,
                            missing_permission: None,
                        })
                    } else if !q_admin && let Some(id) = q.assignment_id
                        && let Some(av) = &self.assignment_view
                        && let Some(a) = av.rows.assignments.get(&id)
                        && let Some(lock) = av.assignment_lock_info(a)?
                    {
                        Some(lock)
                    } else if !q_admin && q_status.ok_or(ProjectionError::Missing("content_details for quiz non-admin"))? {
                        Some(module_lock(q_asset))
                    } else if !course.is_public
                        && !self.p.grants(course, self.viewer.map(UserId), "participate_as_student")
                    {
                        Some(LockInfo {
                            asset_string: q_asset,
                            unlock_at: None,
                            lock_at: None,
                            can_view: None,
                            context_module: None,
                            manually_locked: None,
                            missing_permission: Some("participate_as_student".into()),
                        })
                    } else {
                        None
                    };
                    locked_json(
                        &mut details,
                        lock_info.as_ref(),
                        "quiz",
                        Some(course_id),
                        self.origin,
                        self.now,
                    )?;
                }
            }
            "DiscussionTopic" => {
                let cid = tag
                    .content_id
                    .ok_or(ProjectionError::Missing("discussion tag missing content_id"))?;
                let dt = self
                    .rows
                    .discussions
                    .get(&cid)
                    .ok_or(ProjectionError::Missing("discussion not loaded"))?;
                if let Some(aid) = dt.assignment_id {
                    self.assignment_content_details(aid, cm, "topic", for_admin, &mut details)?;
                } else {
                    // Ungraded: `item` is the topic itself.
                    let (unlock, lock) = self.p.facts.coursework.discussion_topics.get(&cid)
                        .map(|topic| self.p.topic_overridden_dates(topic, self.me()))
                        .unwrap_or((dt.unlock_at.or(dt.delayed_post_at).map(Into::into), dt.lock_at.map(Into::into)));
                    if dt.locked == Some(true) {
                        details.insert("locked".into(), Value::Bool(true));
                    }
                    if let Some(u) = unlock {
                        details.insert("unlock_at".into(), time(Some(u)));
                    }
                    if let Some(l) = lock {
                        details.insert("lock_at".into(), time(Some(l)));
                    }
                    if !for_admin {
                        // `DiscussionTopic#low_level_locked_for?(check_policies: true)`
                        let lock_info = if self.cm_can(cm.id, "read_as_admin") {
                            None
                        } else if !paced && unlock.is_some_and(|u| u > self.now.into()) {
                            Some(date_lock(format!("discussion_topic_{cid}"), unlock, None, None))
                        } else if !paced && lock.is_some_and(|l| l < self.now.into()) {
                            Some(date_lock(format!("discussion_topic_{cid}"), None, lock, Some(true)))
                        } else {
                            let topic_lock = LockInfo {
                                asset_string: format!("discussion_topic_{cid}"),
                                unlock_at: None,
                                lock_at: None,
                                can_view: Some(true),
                                context_module: None,
                                manually_locked: None,
                                missing_permission: None,
                            };
                            match module_status(&dt.tag_module_states, &dt.tag_module_unlocks, &dt.tag_module_gated, &dt.tag_module_ids, &dt.tag_positions) {
                                None => return Err(ProjectionError::Missing("content_details for ungraded discussion")),
                                Some(true) => Some(module_lock(format!("discussion_topic_{cid}"))),
                                Some(false) if dt.locked == Some(true) => Some(topic_lock),
                                Some(false) => dt.root_topic_id
                                    .and_then(|id| self.p.facts.coursework.discussion_topics.get(&id))
                                    .and_then(|root| {
                                        let (unlock, lock) = self.p.topic_overridden_dates(root, self.me());
                                        let asset = format!("discussion_topic_{}", root.id);
                                        if !paced && unlock.is_some_and(|u| u > self.now.into()) {
                                            Some(date_lock(asset, unlock, None, None))
                                        } else if !paced && lock.is_some_and(|l| l < self.now.into()) {
                                            Some(date_lock(asset, None, lock, Some(true)))
                                        } else {
                                            root.locked.then(|| date_lock(asset, None, None, Some(true)))
                                        }
                                    }),
                            }
                        };
                        locked_json(
                            &mut details,
                            lock_info.as_ref(),
                            "topic",
                            Some(cm.context_id),
                            self.origin,
                            self.now,
                        )?;
                    }
                }
            }
            _ => {
                // SubHeader, ExternalUrl, ContextExternalTool: lock_item = content_tag
                if !for_admin {
                    let lock_info = self.content_tag_lock_info(tag, cm)?;
                    locked_json(
                        &mut details,
                        lock_info.as_ref(),
                        "",
                        Some(cm.context_id),
                        self.origin,
                        self.now,
                    )?;
                }
            }
        }
        Ok(details)
    }

    /// `(due_at, unlock_at, lock_at)` of an assignment overridden for the viewer.
    fn overridden_assignment_dates(
        &self,
        cid: i64,
    ) -> Result<(Option<canvas_db::civil_date::WideTime>, Option<canvas_db::civil_date::WideTime>, Option<canvas_db::civil_date::WideTime>), ProjectionError> {
        let av = self
            .assignment_view
            .as_ref()
            .ok_or(ProjectionError::Missing("assignment_view not provided"))?;
        let assignment = av.rows.assignments.get(&cid).ok_or(ProjectionError::Missing("assignment not loaded"))?;
        let (unlock, lock, due) = av.overridden_dates_for(assignment, self.viewer);
        Ok((due, unlock, lock))
    }

    fn assignment_content_details(
        &self,
        cid: i64,
        cm: &ContextModuleRow,
        item_type: &str,
        for_admin: bool,
        details: &mut Map<String, Value>,
    ) -> Result<(), ProjectionError> {
        let av = self
            .assignment_view
            .as_ref()
            .ok_or(ProjectionError::Missing("assignment_view not provided"))?;
        let a = av
            .rows
            .assignments
            .get(&cid)
            .ok_or(ProjectionError::Missing("assignment not loaded"))?;
        let (unlock_at, lock_at, due_at) = av.overridden_dates_for(a, self.viewer);
        if let Some(d) = due_at {
            details.insert("due_at".into(), time(Some(d)));
        }
        if let Some(u) = unlock_at {
            details.insert("unlock_at".into(), time(Some(u)));
        }
        if let Some(l) = lock_at {
            details.insert("lock_at".into(), time(Some(l)));
        }
        if let Some(pp) = a.points_possible {
            details.insert("points_possible".into(), float_or_null(Some(pp)));
        }
        if !for_admin {
            let lock_info = av.assignment_lock_info(a)?;
            locked_json(
                details,
                lock_info.as_ref(),
                item_type,
                Some(cm.context_id),
                self.origin,
                self.now,
            )?;
        }
        Ok(())
    }

    fn content_tag_lock_info(
        &self,
        tag: &ContentTagRow,
        cm: &ContextModuleRow,
    ) -> Result<Option<LockInfo>, ProjectionError> {
        if cm.deleted() {
            return Ok(None);
        }
        if self.cm_can(cm.id, "read_as_admin") {
            return Ok(None);
        }
        let prereqs = mdb::parse_prerequisites(cm.prerequisites.as_deref())
            .map_err(|e| ProjectionError::ModuleYaml(Box::new(e)))?;
        let reqs = mdb::parse_completion_requirements(cm.completion_requirements.as_deref())
            .map_err(|e| ProjectionError::ModuleYaml(Box::new(e)))?;
        let to_be_unlocked = cm.unlock_at.is_some_and(|u| u > self.now.into());
        let active_prereqs = prereqs
            .iter()
            .any(|p| p.kind == "context_module" && self.rows.module_names.contains_key(&p.id));
        let simple_available = cm.active()
            && !to_be_unlocked
            && !active_prereqs
            && (reqs.is_empty() || !cm.require_sequential_progress.unwrap_or(false));
        if simple_available {
            return Ok(None);
        }
        let lock = |unlock_at| LockInfo {
            asset_string: format!("context_module_{}", cm.id),
            unlock_at,
            lock_at: None,
            can_view: None,
            context_module: Some(ContextModuleLock {
                id: cm.id,
                name: cm.name.clone(),
                context_type: cm.context_type.clone(),
                context_id: cm.context_id,
                workflow_state: cm.workflow_state.clone(),
                unlock_at: cm.unlock_at,
            }),
            manually_locked: None,
            missing_permission: None,
        };
        if !cm.active() {
            return Ok(Some(lock(None)));
        }
        // `available_for?` from the viewer's progression, which the handler evaluated
        // before loading rows (no `deep_check_if_needed`).
        let available = match self.rows.viewer_observer {
            Some(true) => true,
            Some(false) => {
                let Some(p) = self.rows.viewer_progressions.get(&cm.id) else {
                    return Err(ProjectionError::Missing("content_tag locked_for progression check"));
                };
                let seq_locked = tag.context_module_id == Some(cm.id)
                    && cm.require_sequential_progress == Some(true)
                    && p.current_position.zip(tag.position).is_some_and(|(cp, tp)| cp < tp);
                p.workflow_state != "locked" && !seq_locked
            }
            None => return Err(ProjectionError::Missing("content_tag locked_for progression check")),
        };
        if !available {
            return Ok(Some(lock(None)));
        }
        Ok(to_be_unlocked.then(|| lock(cm.unlock_at)))
    }

    fn tag_quiz_lti(&self, tag: &ContentTagRow) -> bool {
        if tag.content_type_str() != "Assignment" {
            return false;
        }
        tag.content_id
            .and_then(|cid| self.rows.assignments_basic.get(&cid))
            .is_some_and(|a| a.quiz_lti)
    }

    fn content_type_class(&self, tag: &ContentTagRow) -> String {
        match tag.content_type_str() {
            "Assignment" => {
                if let Some(a) = tag
                    .content_id
                    .and_then(|cid| self.rows.assignments_basic.get(&cid))
                {
                    if a.submission_types.as_deref() == Some("online_quiz") {
                        return "quiz".into();
                    }
                    if a.submission_types.as_deref() == Some("discussion_topic") {
                        return "discussion_topic".into();
                    }
                    if a.quiz_lti {
                        return "lti-quiz".into();
                    }
                }
                "assignment".into()
            }
            "Quizzes::Quiz" | "Quiz" => "quiz".into(),
            "WikiPage" => "wiki_page".into(),
            "DiscussionTopic" => "discussion_topic".into(),
            "Attachment" => "attachment".into(),
            "ContextExternalTool" => "context_external_tool".into(),
            "ExternalUrl" => "external_url".into(),
            "ContextModuleSubHeader" => "context_module_sub_header".into(),
            other => other.to_ascii_lowercase(),
        }
    }

    /// `ContextModulesHelper#module_item_unpublishable?(item)`.
    pub fn module_item_unpublishable(&self, tag: &ContentTagRow) -> bool {
        let Some(cid) = tag.content_id else {
            return true;
        };
        match tag.content_type_str() {
            "Assignment" => !self.rows.assignment_ids_with_subs.contains(&cid),
            "WikiPage" => {
                let Some(wp) = self.rows.wiki_pages.get(&cid) else {
                    return true;
                };
                match self.rows.wiki_front_pages.get(&wp.wiki_id) {
                    Some(fp) => wp.url.as_deref() != Some(fp.as_str()),
                    None => true,
                }
            }
            "Attachment" => {
                let Some(att) = self.rows.attachments.get(&cid) else {
                    return true;
                };
                att.can_unpublish()
            }
            "DiscussionTopic" => {
                let Some(dt) = self.rows.discussions.get(&cid) else {
                    return true;
                };
                if let Some(aid) = dt.assignment_id {
                    !self.rows.assignment_ids_with_subs.contains(&aid)
                } else {
                    !self.rows.discussion_ids_with_entries.contains(&cid)
                }
            }
            "Quizzes::Quiz" | "Quiz" => {
                if self.rows.quiz_ids_with_subs.contains(&cid) {
                    return false;
                }
                if let Some(q) = self.rows.quizzes.get(&cid) {
                    if let Some(aid) = q.assignment_id {
                        return !self.rows.assignment_ids_with_subs.contains(&aid);
                    }
                }
                true
            }
            _ => true,
        }
    }
}

/// `Api::V1::ModuleAssignmentOverride#module_assignment_overrides_json`.
pub fn module_assignment_overrides_json(
    overrides: &[mdb::ModuleOverrideRow],
    override_students: &HashMap<i64, Vec<i64>>,
    visible_user_ids: &HashSet<i64>,
    user_names: &HashMap<i64, Option<String>>,
    section_names: &HashMap<i64, String>,
    group_non_collab: &HashMap<i64, bool>,
) -> Vec<Value> {
    overrides
        .iter()
        .map(|o| {
            let mut m = Map::new();
            m.insert("id".into(), o.id.into());
            m.insert("context_module_id".into(), opt(o.context_module_id));
            m.insert("title".into(), opt(o.title.clone()));
            match o.set_type.as_str() {
                "ADHOC" => {
                    let sids = override_students
                        .get(&o.id)
                        .map(Vec::as_slice)
                        .unwrap_or(&[]);
                    // Preserve deduplicated visible student ids
                    let mut seen = BTreeSet::new();
                    let students: Vec<Value> = sids
                        .iter()
                        .copied()
                        .filter(|uid| visible_user_ids.contains(uid) && seen.insert(*uid))
                        .map(|uid| {
                            let mut sm = Map::new();
                            sm.insert("id".into(), uid.into());
                            sm.insert(
                                "name".into(),
                                opt(user_names.get(&uid).and_then(|n| n.clone())),
                            );
                            Value::Object(sm)
                        })
                        .collect();
                    m.insert("students".into(), Value::Array(students));
                }
                "CourseSection" => {
                    if let Some(sid) = o.set_id {
                        let mut cm = Map::new();
                        cm.insert("id".into(), sid.into());
                        cm.insert("name".into(), opt(section_names.get(&sid).cloned()));
                        m.insert("course_section".into(), Value::Object(cm));
                    }
                }
                "Group" => {
                    if let Some(gid) = o.set_id {
                        let mut gm = Map::new();
                        gm.insert("id".into(), gid.into());
                        gm.insert(
                            "non_collaborative".into(),
                            group_non_collab.get(&gid).copied().unwrap_or(false).into(),
                        );
                        m.insert("group".into(), Value::Object(gm));
                    }
                }
                _ => {}
            }
            Value::Object(m)
        })
        .collect()
}

fn float_or_null(v: Option<f64>) -> Value {
    match v {
        Some(f) => serde_json::Number::from_f64(f)
            .map(Value::Number)
            .unwrap_or(Value::Null),
        None => Value::Null,
    }
}

/// Case-insensitive substring match for `SearchTermHelper#matches_attribute?`.
pub fn matches_search_term(haystack: &str, needle: &str) -> bool {
    let n = needle.trim().to_lowercase();
    if n.is_empty() {
        return true;
    }
    let h = haystack.to_lowercase();
    n.split_whitespace().all(|tok| h.contains(tok))
}

/// Matches Ruby `CGI.escape` used by `Hash#to_query`.
fn rails_query_escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' => {
                out.push(b as char);
            }
            b' ' => out.push('+'),
            other => {
                use std::fmt::Write;
                let _ = write!(out, "%{other:02X}");
            }
        }
    }
    out
}

/// Helper to check whether `viewer` has `read_as_admin` on `course_id`.
pub fn course_read_as_admin(p: &Policy<'_>, course_id: i64, viewer: Option<i64>) -> bool {
    p.grants(
        &p.facts.courses[&CourseId(course_id)],
        viewer.map(UserId),
        "read_as_admin",
    )
}
