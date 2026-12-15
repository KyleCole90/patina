//! ERB fragment renderers for `ContextModulesController` HTML views:
//! - `app/views/context_modules/_prerequisites_message.html.erb`
//! - `app/views/context_modules/_module_item_next.html.erb`
//! - `app/views/context_modules/_module_item_conditional_next.html.erb`
//! - `app/views/context_modules/_context_module_next.html.erb`
//! - `app/views/context_modules/items_html.html.erb`
//! - `app/views/context_modules/module_html.html.erb`
//! - `app/views/context_modules/_content_next.html.erb`
//! - `app/views/shared/_select_content_dialog.html.erb`
//! - `app/views/context_modules/_keyboard_navigation.html.erb`

use std::collections::{HashMap, HashSet};
use std::fmt::Write;

use canvas_db::modules_html_rows as mhdb;
use canvas_db::modules_rows::{
    self as mdb, AssignmentBasicMeta, AttachmentMeta, CompletionRequirement, ContentTagRow,
    ContextModuleRow, CourseRow, DiscussionMeta, Prerequisite, QuizMeta, WikiPageMeta, uniq_i64,
};
use canvas_policy::coursework_facts::{self, CourseworkScope};
use canvas_policy::ids::{CourseId, UserId};
use chrono::NaiveDateTime;
use serde_json::{Value, json};

use super::html_views::datetime_string_in;
use super::mastery_paths::Placeholder;
use super::{ModPerm, da_filter_user_ids};
use crate::api::Fallback;

pub(super) fn html_escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            _ => out.push(c),
        }
    }
    out
}

pub(super) fn datetime_string_verbose_in(
    dt: NaiveDateTime,
    tz: &crate::routes::calendar::tz::CalTz,
) -> String {
    use chrono::Timelike;
    let dt = tz.utc_to_local(dt);
    let date_part = dt.format("%b %-d, %Y").to_string();
    let time_part = if dt.minute() == 0 {
        dt.format("%-l%P").to_string()
    } else {
        dt.format("%-l:%M%P").to_string()
    };
    format!("{date_part} at {}", time_part.trim())
}

fn round_if_whole(v: f64) -> String {
    if !v.is_nan() && (v as i64 as f64) == v {
        (v as i64).to_string()
    } else {
        v.to_string()
    }
}

fn format_criterion_num(v: f64) -> String {
    // Rails displays Float/Integer from YAML completion_requirements directly via to_s
    if !v.is_nan() && (v as i64 as f64) == v {
        format!("{:.1}", v)
    } else {
        v.to_string()
    }
}

/// Preloaded metadata for rendering module items (`_module_item_next`, `_context_module_next`, `items_html`).
pub(super) struct FragmentData {
    mastery_paths: HashMap<i64, Placeholder>,
    pub assignments: HashMap<i64, AssignmentBasicMeta>,
    pub quizzes: HashMap<i64, QuizMeta>,
    pub discussions: HashMap<i64, DiscussionMeta>,
    pub wiki_pages: HashMap<i64, WikiPageMeta>,
    pub attachments: HashMap<i64, AttachmentMeta>,
    pub wiki_front_urls: HashMap<i64, String>,
    pub asg_ids_with_subs: HashSet<i64>,
    pub quiz_ids_with_subs: HashSet<i64>,
    pub disc_ids_with_entries: HashSet<i64>,
    pub asg_ids_with_ext_tool: HashSet<i64>,
    pub sub_assignments_by_parent: HashMap<i64, Vec<mhdb::SubAssignmentRow>>,
    pub student_sub_states: HashMap<i64, (String, Option<String>)>,
    pub student_cp_due_ats: HashMap<i64, Option<NaiveDateTime>>,
    pub items_restrictions: HashMap<i64, bool>,
    pub not_deleted_mod_names: HashMap<i64, String>,
    pub active_mod_names: HashMap<i64, String>,
    pub module_ids_with_overrides: HashSet<i64>,
    pub can_manage_assignments_edit: bool,
    pub can_moderate_forum: bool,
    pub can_manage_wiki_assign_to: bool,
    pub disc_ids_manage_assign_to: HashSet<i64>,
}

/// Shared render context for module & item ERB fragments.
pub(super) struct FragmentCtx<'a> {
    pub locale: &'a str,
    pub course: &'a CourseRow,
    pub abs_ctx_url: &'a str,
    pub now: NaiveDateTime,
    pub user_tz: &'a crate::routes::calendar::tz::CalTz,
    pub course_tz: &'a crate::routes::calendar::tz::CalTz,
    pub me: Option<i64>,
    pub is_student: bool,
    pub can_view: bool,
    pub can_add: bool,
    pub can_edit: bool,
    pub can_delete: bool,
    pub can_direct_share: bool,
    pub can_manage_speed_grader: bool,
    pub horizon_course: bool,
    pub discussion_checkpoints_enabled: bool,
    pub peer_review_alloc_enabled: bool,
    pub assignments_2_student_enabled: bool,
    pub additional_speedgrader_links: bool,
    pub commons_new_quizzes: bool,
    pub create_external_apps_side_tray_overrides: bool,
    pub rqd_check_extra: bool,
    pub modules_perf_active: bool,
    pub total_modules_count: usize,
    pub viewable_module_ids: &'a HashSet<i64>,
    pub menu_tools: &'a HashMap<String, Vec<Value>>,
    pub data: &'a FragmentData,
}

/// Loads `content_tags_visible_to` for one or more modules and rejects `hide_on_modules_view?` items.
pub(super) async fn load_visible_tags_by_module(
    pool: &canvas_db::PgPool,
    perm: &mut ModPerm<'_>,
    course: &CourseRow,
    module_ids: &[i64],
    user_id: Option<i64>,
    is_teacher: bool,
) -> Result<(HashMap<i64, Vec<ContentTagRow>>, Vec<ContentTagRow>), Fallback> {
    if module_ids.is_empty() {
        return Ok((HashMap::new(), vec![]));
    }
    let mut tags = mdb::context_module_tags_for_modules(pool, module_ids, is_teacher).await?;
    if !is_teacher {
        if let Some(da_users) = da_filter_user_ids(pool, perm, course, user_id, false).await? {
            super::progression::filter_tags_for_da(pool, course.id, &da_users, &mut tags, false)
                .await?;
        }
    }

    // Filter out items whose Assignment has hide_on_modules_view? workflow_state
    let direct_asg_ids = uniq_i64(
        tags.iter()
            .filter(|t| t.content_type_str() == "Assignment")
            .filter_map(|t| t.content_id),
    );
    if !direct_asg_ids.is_empty() {
        let meta = mdb::assignments_basic_meta(pool, &direct_asg_ids).await?;
        tags.retain(|t| {
            if t.content_type_str() == "Assignment" {
                if let Some(a) = t.content_id.and_then(|id| meta.get(&id)) {
                    return !matches!(
                        a.workflow_state.as_str(),
                        "duplicating"
                            | "failed_to_duplicate"
                            | "outcome_alignment_cloning"
                            | "failed_to_clone_outcome_alignment"
                    );
                }
            }
            true
        });
    }

    let mut by_mod: HashMap<i64, Vec<ContentTagRow>> = HashMap::new();
    for t in &tags {
        if let Some(mid) = t.context_module_id {
            by_mod.entry(mid).or_default().push(t.clone());
        }
    }
    Ok((by_mod, tags))
}

/// Preloads all content metadata needed to render `_context_module_next` / `_module_item_next`.
pub(super) async fn load_fragment_data(
    pool: &canvas_db::PgPool,
    perm: &mut ModPerm<'_>,
    course: &CourseRow,
    me: Option<i64>,
    is_student: bool,
    can_view: bool,
    is_child_hide_bp_lock: bool,
    discussion_checkpoints_enabled: bool,
    peer_review_alloc_enabled: bool,
    tags: &[ContentTagRow],
    all_course_mods: &[ContextModuleRow],
) -> Result<FragmentData, Fallback> {
    let quiz_ids = uniq_i64(
        tags.iter()
            .filter(|t| matches!(t.content_type_str(), "Quizzes::Quiz" | "Quiz"))
            .filter_map(|t| t.content_id),
    );
    let disc_ids = uniq_i64(
        tags.iter()
            .filter(|t| t.content_type_str() == "DiscussionTopic")
            .filter_map(|t| t.content_id),
    );
    let wp_ids = uniq_i64(
        tags.iter()
            .filter(|t| t.content_type_str() == "WikiPage")
            .filter_map(|t| t.content_id),
    );
    let att_ids = uniq_i64(
        tags.iter()
            .filter(|t| t.content_type_str() == "Attachment")
            .filter_map(|t| t.content_id),
    );

    let quizzes = mdb::quizzes_meta(pool, &quiz_ids).await?;
    let discussions = mdb::discussions_meta(pool, &disc_ids).await?;
    let wiki_pages = mdb::wiki_pages_meta(pool, &wp_ids).await?;
    let attachments = mdb::attachments_meta(pool, &att_ids).await?;

    let mut asg_ids: Vec<i64> = tags
        .iter()
        .filter(|t| t.content_type_str() == "Assignment")
        .filter_map(|t| t.content_id)
        .collect();
    asg_ids.extend(quizzes.values().filter_map(|q| q.assignment_id));
    asg_ids.extend(discussions.values().filter_map(|d| d.assignment_id));
    asg_ids.extend(wiki_pages.values().filter_map(|w| w.assignment_id));
    let asg_ids = uniq_i64(asg_ids);
    let assignments = mdb::assignments_basic_meta(pool, &asg_ids).await?;

    let wiki_ids = uniq_i64(wiki_pages.values().map(|w| w.wiki_id));
    let wiki_front_urls = mdb::wiki_front_page_urls(pool, &wiki_ids).await?;

    let (asg_ids_with_subs, quiz_ids_with_subs, disc_ids_with_entries) = if can_view {
        let a_subs = mdb::assignment_ids_with_submissions(pool, &asg_ids).await?;
        let q_subs = mdb::quiz_ids_with_submissions(pool, &quiz_ids).await?;
        let d_ents = mdb::discussion_ids_with_student_entries(pool, course.id, &disc_ids).await?;
        (a_subs, q_subs, d_ents)
    } else {
        (HashSet::new(), HashSet::new(), HashSet::new())
    };

    let direct_asg_ids = uniq_i64(
        tags.iter()
            .filter(|t| t.content_type_str() == "Assignment")
            .filter_map(|t| t.content_id),
    );
    let asg_ids_with_ext_tool: HashSet<i64> =
        mhdb::assignment_ids_with_external_tool_tag(pool, &direct_asg_ids)
            .await?
            .into_iter()
            .collect();

    // Load sub-assignments for checkpoints or peer reviews
    let mut parent_asg_ids: Vec<i64> = Vec::new();
    if discussion_checkpoints_enabled || peer_review_alloc_enabled || can_view {
        for a in assignments.values() {
            if a.has_sub_assignments || a.peer_reviews == Some(true) {
                parent_asg_ids.push(a.id);
            }
        }
    }
    let parent_asg_ids = uniq_i64(parent_asg_ids);
    let sub_rows = mhdb::sub_assignments_for_parents(pool, &parent_asg_ids).await?;
    let mut sub_asg_ids_with_subs = HashSet::new();
    if can_view && !sub_rows.is_empty() {
        let sub_ids: Vec<i64> = sub_rows
            .iter()
            .filter(|s| s.kind.as_deref() != Some("PeerReviewSubAssignment"))
            .map(|s| s.id)
            .collect();
        sub_asg_ids_with_subs = mdb::assignment_ids_with_submissions(pool, &sub_ids).await?;
    }
    let mut asg_ids_with_subs = asg_ids_with_subs;
    for s in &sub_rows {
        if sub_asg_ids_with_subs.contains(&s.id) {
            asg_ids_with_subs.insert(s.parent_assignment_id);
        }
    }

    // If student + discussion checkpoints enabled, load checkpoint submissions & resolve overrides
    let mut student_sub_states: HashMap<i64, (String, Option<String>)> = HashMap::new();
    let mut student_cp_due_ats: HashMap<i64, Option<NaiveDateTime>> = HashMap::new();
    if is_student && discussion_checkpoints_enabled && !sub_rows.is_empty() {
        let cp_rows: Vec<&mhdb::SubAssignmentRow> = sub_rows
            .iter()
            .filter(|s| {
                matches!(
                    s.sub_assignment_tag.as_deref(),
                    Some("reply_to_topic" | "reply_to_entry")
                )
            })
            .collect();
        let cp_ids: Vec<i64> = cp_rows.iter().map(|s| s.id).collect();
        if !cp_ids.is_empty() {
            if let Some(uid) = me {
                let ov_ids = mhdb::assignment_ids_with_active_overrides(pool, &cp_ids).await?;
                if !ov_ids.is_empty() {
                    let deprioritize_nonactive = perm
                        .ask(|p| {
                            p.feature_enabled(
                                p.site_admin(),
                                "deprioritize_section_overrides_for_nonactive_enrollments",
                            )
                        })
                        .await?;
                    student_cp_due_ats = super::assignment_info::overridden_due_ats_for_student(
                        pool,
                        course.id,
                        uid,
                        deprioritize_nonactive,
                        &cp_rows,
                    )
                    .await?;
                }
                for (aid, ws, st) in
                    mhdb::student_submissions_for_assignments(pool, uid, &cp_ids).await?
                {
                    student_sub_states.insert(aid, (ws, st));
                }
            }
        }
    }

    let mut sub_assignments_by_parent: HashMap<i64, Vec<mhdb::SubAssignmentRow>> = HashMap::new();
    for s in sub_rows {
        sub_assignments_by_parent
            .entry(s.parent_assignment_id)
            .or_default()
            .push(s);
    }

    let items_restrictions = if is_child_hide_bp_lock && !is_student && !tags.is_empty() {
        let tag_ids: Vec<i64> = tags.iter().map(|t| t.id).collect();
        let raw = mdb::fetch_module_item_restrictions_for_child(pool, &tag_ids).await?;
        raw.into_iter()
            .map(|(tid, r)| {
                let has_any = r.as_deref().is_some_and(|s| {
                    let st = canvas_policy::facts::Settings::parse(Some(s));
                    !st.keys().is_empty()
                });
                (tid, has_any)
            })
            .collect()
    } else {
        HashMap::new()
    };

    let not_deleted_mod_names = mdb::context_module_names_not_deleted(pool, course.id).await?;
    let active_mod_names: HashMap<i64, String> = all_course_mods
        .iter()
        .filter(|m| m.workflow_state == "active")
        .map(|m| (m.id, m.name.clone().unwrap_or_default()))
        .collect();
    let module_ids_with_overrides =
        mdb::active_module_override_ids_for_course(pool, course.id).await?;

    // The course rights behind each content type's `manage_assign_to`
    // (Assignment, Quizzes::Quiz, WikiPage); topics ask their own policy.
    let cid = CourseId(course.id);
    let uid = me.map(UserId);
    if !disc_ids.is_empty() {
        let cw = CourseworkScope { discussion_topics: disc_ids.clone(), ..Default::default() };
        coursework_facts::load(pool, &mut perm.facts, &cw).await?;
    }
    let (can_manage_assignments_edit, can_moderate_forum, can_manage_wiki_assign_to, disc_ids_manage_assign_to) =
        perm.ask(|p| {
            let c = &p.facts.courses[&cid];
            let manage_disc: HashSet<i64> = disc_ids
                .iter()
                .copied()
                .filter(|id| {
                    p.facts
                        .coursework
                        .discussion_topics
                        .get(id)
                        .is_some_and(|dt| p.grants(dt, uid, "manage_assign_to"))
                })
                .collect();
            (
                p.grants(c, uid, "manage_assignments_edit"),
                p.grants(c, uid, "moderate_forum"),
                uid.is_some() && p.grants(c, uid, "manage_wiki_update"),
                manage_disc,
            )
        })
        .await?;

    let mastery_paths = if let Some(user) = me
        && !assignments.is_empty()
        && super::course_conditional_release_enabled(perm, course).await?
    {
        super::mastery_paths::placeholders(pool, course.id, user, is_student).await?
    } else {
        HashMap::new()
    };
    Ok(FragmentData {
        mastery_paths,
        assignments,
        quizzes,
        discussions,
        wiki_pages,
        attachments,
        wiki_front_urls,
        asg_ids_with_subs,
        quiz_ids_with_subs,
        disc_ids_with_entries,
        asg_ids_with_ext_tool,
        sub_assignments_by_parent,
        student_sub_states,
        student_cp_due_ats,
        items_restrictions,
        not_deleted_mod_names,
        active_mod_names,
        module_ids_with_overrides,
        can_manage_assignments_edit,
        can_moderate_forum,
        can_manage_wiki_assign_to,
        disc_ids_manage_assign_to,
    })
}

pub(super) fn item_assignment<'a>(tag: &ContentTagRow, data: &'a FragmentData) -> Option<&'a AssignmentBasicMeta> {
    let cid = tag.content_id?;
    match tag.content_type_str() {
        "Assignment" => data.assignments.get(&cid),
        "Quizzes::Quiz" | "Quiz" => data
            .quizzes
            .get(&cid)
            .and_then(|q| q.assignment_id)
            .and_then(|aid| data.assignments.get(&aid)),
        "DiscussionTopic" => data
            .discussions
            .get(&cid)
            .and_then(|d| d.assignment_id)
            .and_then(|aid| data.assignments.get(&aid)),
        "WikiPage" => data
            .wiki_pages
            .get(&cid)
            .and_then(|w| w.assignment_id)
            .and_then(|aid| data.assignments.get(&aid)),
        _ => None,
    }
}

pub(super) fn item_graded(tag: &ContentTagRow, data: &FragmentData) -> bool {
    match tag.content_type_str() {
        "Assignment" => true,
        "WikiPage" => false,
        "DiscussionTopic" => tag
            .content_id
            .and_then(|id| data.discussions.get(&id))
            .is_some_and(|d| d.assignment_id.is_some()),
        "Quizzes::Quiz" | "Quiz" => tag
            .content_id
            .and_then(|id| data.quizzes.get(&id))
            .is_some_and(|q| q.assignment_id.is_some()),
        _ => false,
    }
}

fn item_content_type_class(tag: &ContentTagRow, data: &FragmentData, is_student: bool) -> &'static str {
    match tag.content_type_str() {
        "Assignment" => {
            if let Some(a) = tag.content_id.and_then(|id| data.assignments.get(&id)) {
                match a.submission_types.as_deref() {
                    Some("online_quiz") => {
                        if is_student {
                            "lti-quiz"
                        } else {
                            "quiz"
                        }
                    }
                    Some("discussion_topic") => "discussion_topic",
                    _ if a.quiz_lti => "lti-quiz",
                    _ => "assignment",
                }
            } else {
                "assignment"
            }
        }
        "Quizzes::Quiz" | "Quiz" => "quiz",
        "DiscussionTopic" => "discussion_topic",
        "WikiPage" => "wiki_page",
        "Attachment" => "attachment",
        "ExternalUrl" => "external_url",
        "ContextExternalTool" => "context_external_tool",
        "ContextModuleSubHeader" => "context_module_sub_header",
        _ => "",
    }
}

fn item_translated_content_type(tag: Option<&ContentTagRow>, data: &FragmentData, is_student: bool) -> &'static str {
    let Some(t) = tag else { return "" };
    if item_content_type_class(t, data, false) == "lti-quiz" {
        return if is_student { "Quiz" } else { "New Quiz" };
    }
    match t.content_type_str() {
        "Announcement" => "Announcement",
        "Assignment" => "Assignment",
        "Attachment" => "Attachment",
        "ContextExternalTool" => "External Tool",
        "ContextModuleSubHeader" => "Context Module Sub Header",
        "DiscussionTopic" => "Discussion Topic",
        "ExternalUrl" => "External Url",
        "Quizzes::Quiz" | "Quiz" => "Quiz",
        "WikiPage" => "Page",
        _ => "",
    }
}

fn item_class(tag: &ContentTagRow) -> String {
    let ct = tag.content_type_str();
    let stripped = match ct.split_once("::") {
        Some((_, rest)) => rest,
        None => ct,
    };
    match tag.content_id {
        Some(cid) => format!("{stripped}_{cid}"),
        None => format!("{stripped}_"),
    }
}

fn item_assignment_can_duplicate(tag: &ContentTagRow, data: &FragmentData) -> Option<bool> {
    match tag.content_type_str() {
        "Assignment" => {
            let a = tag.content_id.and_then(|id| data.assignments.get(&id))?;
            if a.submission_types.as_deref() == Some("online_quiz") {
                return Some(false);
            }
            if data.asg_ids_with_ext_tool.contains(&a.id)
                && a.submission_types
                    .as_deref()
                    .is_some_and(|s| s.contains("external_tool"))
                && !a.quiz_lti
            {
                return Some(false);
            }
            Some(true)
        }
        "WikiPage" => Some(true),
        _ => None,
    }
}

pub(super) fn item_duplicate_able(tag: &ContentTagRow, data: &FragmentData) -> bool {
    match item_content_type_class(tag, data, false) {
        "assignment" => item_assignment_can_duplicate(tag, data).unwrap_or(false),
        "discussion_topic" | "wiki_page" => true,
        _ => false,
    }
}

fn item_direct_share_type(tag: &ContentTagRow) -> Option<&'static str> {
    if tag.content_id.unwrap_or(0) <= 0 {
        return None;
    }
    match tag.content_type_str() {
        "Assignment" => Some("assignment"),
        "Attachment" => Some("attachment"),
        "DiscussionTopic" => Some("discussion_topic"),
        "WikiPage" => Some("page"),
        "Quizzes::Quiz" | "Quiz" => Some("quiz"),
        _ => None,
    }
}

fn item_direct_share_select_class(tag: &ContentTagRow) -> &'static str {
    match item_direct_share_type(tag) {
        Some("assignment") => "assignments",
        Some("attachment") => "attachments",
        Some("discussion_topic") => "discussion_topics",
        Some("page") => "pages",
        Some("quiz") => "quizzes",
        _ => "",
    }
}

fn item_show_assign_to(tag: &ContentTagRow, data: &FragmentData) -> bool {
    match tag.content_type_str() {
        "Assignment" | "Quizzes::Quiz" | "Quiz" | "WikiPage" => true,
        "DiscussionTopic" => {
            if item_graded(tag, data) {
                true
            } else {
                tag.content_id
                    .and_then(|id| data.discussions.get(&id))
                    .is_some_and(|d| d.group_category_id.is_none())
            }
        }
        _ => false,
    }
}

pub(super) fn item_can_manage_assign_to(tag: &ContentTagRow, data: &FragmentData) -> bool {
    match tag.content_type_str() {
        "WikiPage" => data.can_manage_wiki_assign_to,
        "Quizzes::Quiz" | "Quiz" => data.can_manage_assignments_edit,
        "Assignment" => {
            data.can_manage_assignments_edit
                && (data.can_moderate_forum
                    || item_assignment(tag, data)
                        .is_none_or(|a| a.submission_types.as_deref() != Some("discussion_topic")))
        }
        "DiscussionTopic" => tag
            .content_id
            .is_some_and(|id| data.disc_ids_manage_assign_to.contains(&id)),
        _ => false,
    }
}

pub(super) fn item_publishable_id(tag: Option<&ContentTagRow>, data: &FragmentData) -> String {
    let Some(t) = tag else {
        return String::new();
    };
    match t.content_type_str() {
        "WikiPage" => t
            .content_id
            .and_then(|id| data.wiki_pages.get(&id))
            .and_then(|w| w.url.clone())
            .unwrap_or_default(),
        "Assignment" | "Quizzes::Quiz" | "Quiz" | "DiscussionTopic" | "Attachment" => {
            t.content_id.map(|id| id.to_string()).unwrap_or_default()
        }
        _ => t.id.to_string(),
    }
}

pub(super) fn item_publishable(tag: Option<&ContentTagRow>, data: &FragmentData) -> bool {
    let Some(t) = tag else { return true };
    match t.content_type_str() {
        "Assignment" => t
            .content_id
            .and_then(|id| data.assignments.get(&id))
            .is_none_or(|a| matches!(a.workflow_state.as_str(), "unpublished" | "published")),
        _ => true,
    }
}

pub(super) fn item_unpublishable(tag: Option<&ContentTagRow>, data: &FragmentData) -> bool {
    let Some(t) = tag else { return true };
    let Some(cid) = t.content_id else { return true };
    match t.content_type_str() {
        "Assignment" => !data.asg_ids_with_subs.contains(&cid),
        "Quizzes::Quiz" | "Quiz" => {
            if data.quiz_ids_with_subs.contains(&cid) {
                return false;
            }
            if let Some(aid) = data.quizzes.get(&cid).and_then(|q| q.assignment_id) {
                return !data.asg_ids_with_subs.contains(&aid);
            }
            true
        }
        "DiscussionTopic" => {
            if data.disc_ids_with_entries.contains(&cid) {
                return false;
            }
            if let Some(aid) = data.discussions.get(&cid).and_then(|d| d.assignment_id) {
                return !data.asg_ids_with_subs.contains(&aid);
            }
            true
        }
        "WikiPage" => {
            if let Some(w) = data.wiki_pages.get(&cid) {
                if let Some(fp_url) = data.wiki_front_urls.get(&w.wiki_id) {
                    if w.url.as_deref() == Some(fp_url.as_str()) {
                        return false;
                    }
                }
            }
            true
        }
        "Attachment" => {
            data.attachments.get(&cid).is_none_or(|a| a.can_unpublish())
        }
        _ => true,
    }
}

pub(super) fn item_publish_at(tag: Option<&ContentTagRow>, data: &FragmentData) -> String {
    let Some(t) = tag else {
        return String::new();
    };
    if t.content_type_str() == "WikiPage" {
        if let Some(dt) = t
            .content_id
            .and_then(|id| data.wiki_pages.get(&id))
            .and_then(|w| w.publish_at)
        {
            return dt.format("%Y-%m-%dT%H:%M:%SZ").to_string();
        }
    }
    String::new()
}

pub(super) fn item_cyoe_able(tag: &ContentTagRow, data: &FragmentData) -> bool {
    let graded = item_graded(tag, data);
    if !graded {
        return false;
    }
    match tag.content_type_str() {
        "Assignment" => tag
            .content_id
            .and_then(|id| data.assignments.get(&id))
            .is_some_and(|a| !matches!(a.submission_types.as_deref(), Some("not_graded" | "wiki_page"))),
        "Quizzes::Quiz" | "Quiz" => tag
            .content_id
            .and_then(|id| data.quizzes.get(&id))
            .is_some_and(|q| q.quiz_type.as_deref() == Some("assignment")),
        _ => true,
    }
}

fn item_quiz_lti(tag: &ContentTagRow, data: &FragmentData) -> bool {
    tag.content_type_str() == "Assignment"
        && tag
            .content_id
            .and_then(|id| data.assignments.get(&id))
            .is_some_and(|a| a.quiz_lti)
}

/// `parsed.query = parse_nested_query(query).merge(key => [val]).to_query`:
/// keys sorted, values `CGI.escape`d.
fn append_url_params(base_url: &str, key: &str, val: &str) -> String {
    fn cgi_escape(s: &str) -> String {
        let mut out = String::new();
        for b in s.bytes() {
            match b {
                b'a'..=b'z' | b'A'..=b'Z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'*' => out.push(b as char),
                b' ' => out.push('+'),
                _ => out.push_str(&format!("%{b:02X}")),
            }
        }
        out
    }
    let (path, query) = base_url.split_once('?').unwrap_or((base_url, ""));
    let mut pairs: Vec<(String, String)> = query
        .split('&')
        .filter(|p| !p.is_empty())
        .map(|p| {
            let (k, v) = p.split_once('=').unwrap_or((p, ""));
            (k.to_string(), v.to_string())
        })
        .filter(|(k, _)| k != &format!("{key}%5B%5D"))
        .collect();
    pairs.push((format!("{key}%5B%5D"), cgi_escape(val)));
    pairs.sort_by(|a, b| a.0.cmp(&b.0));
    let q: Vec<String> = pairs.into_iter().map(|(k, v)| format!("{k}={v}")).collect();
    format!("{path}?{}", q.join("&"))
}

pub(in crate::routes) fn render_external_tools_menu_items(
    out: &mut String,
    tools: &[Value],
    link_class: &str,
    settings_key: &str,
    url_param: Option<(&str, &str)>,
) {
    for tool in tools {
        let base_url = tool
            .get("base_url")
            .and_then(Value::as_str)
            .unwrap_or_default();
        let href = match url_param {
            Some((k, v)) if !base_url.is_empty() => append_url_params(base_url, k, v),
            _ => base_url.to_string(),
        };
        let tid = tool
            .get("id")
            .and_then(Value::as_i64)
            .map(|n| n.to_string())
            .unwrap_or_default();
        let launch_method = tool
            .get("launch_method")
            .and_then(Value::as_str)
            .unwrap_or("");
        let title = tool.get("title").and_then(Value::as_str).unwrap_or("");
        let icon_html = if let Some(cls) = tool.get("canvas_icon_class").and_then(Value::as_str) {
            format!("<i class=\"{}\"></i>", html_escape(cls))
        } else if let Some(url) = tool.get("icon_url").and_then(Value::as_str) {
            format!("<img class=\"icon lti_tool_icon\" alt=\"\" src=\"{}\" />", html_escape(url))
        } else {
            String::new()
        };
        let _ = write!(
            out,
            "<li role=\"presentation\" class=\"{settings_key}\"><a href=\"{}\" data-tool-id=\"{tid}\" data-tool-launch-type=\"{settings_key}\" data-tool-launch-method=\"{}\" class=\"{link_class}\">{icon_html}{}</a></li>",
            html_escape(&href),
            html_escape(launch_method),
            html_escape(title)
        );
    }
}

/// Renders `app/views/context_modules/items_html.html.erb`.
pub(super) fn render_items_html(
    fc: &FragmentCtx<'_>,
    cm: &ContextModuleRow,
    items: &[ContentTagRow],
    total_items: usize,
) -> Result<String, Fallback> {
    let comp_reqs = mdb::parse_completion_requirements(cm.completion_requirements.as_deref()).map_err(crate::api::raised::stored_yaml)?;
    let mut out = String::with_capacity(items.len() * 2048 + 128);
    let manageable = if fc.can_view { "manageable" } else { "" };
    let _ = write!(
        out,
        "<ul class=\"ig-list items context_module_items {manageable}\" data-total-items=\"{total_items}\">\n"
    );
    for item in items {
        render_module_item_next(&mut out, fc, Some(item), &comp_reqs)?;
    }
    out.push_str("</ul>");
    Ok(out)
}

// Translate only template text. Titles and other user data never pass
// through the translation catalogue.
fn label(locale: &str, text: &str) -> String {
    if locale == "en" { return html_escape(text); }
    html_escape(&crate::i18n::t_inferred(locale, text, &[]))
}

fn keyed(locale: &str, key: &str, text: &str) -> String {
    if locale == "en" { return html_escape(text); }
    html_escape(&crate::i18n::t(locale, key, text, &[]))
}

/// Renders `app/views/context_modules/_prerequisites_message.html.erb`.
fn render_prerequisites_message(
    out: &mut String,
    fc: &FragmentCtx<'_>,
    cm: Option<&ContextModuleRow>,
) -> Result<(), Fallback> {
    let mut prereqs: Vec<Prerequisite> = if let Some(m) = cm {
        let raw = mdb::parse_prerequisites(m.prerequisites.as_deref()).map_err(crate::api::raised::stored_yaml)?;
        let name_map = if fc.can_view {
            &fc.data.not_deleted_mod_names
        } else {
            &fc.data.active_mod_names
        };
        raw.into_iter()
            .filter_map(|mut p| {
                let name = name_map.get(&p.id)?;
                p.name = Some(name.clone());
                Some(p)
            })
            .collect()
    } else {
        vec![]
    };

    if fc.is_student {
        prereqs.retain(|p| fc.viewable_module_ids.contains(&p.id));
    }
    let show = cm.is_some() && !prereqs.is_empty();
    let prereq_list: String = prereqs
        .iter()
        .map(|p| p.name.as_deref().unwrap_or(""))
        .collect::<Vec<_>>()
        .join(", ");
    let esc_list = html_escape(&prereq_list);

    out.push_str("<div class=\"prerequisites\">\n");
    if cm.is_some() {
        for pre in &prereqs {
            let kind = html_escape(&pre.kind);
            let name = html_escape(pre.name.as_deref().unwrap_or(""));
            let _ = write!(
                out,
                "<div class=\"prerequisite_criterion {kind}_criterion pull-left\">\
                 <span class=\"id\" style=\"display: none;\">{}</span>\
                 <span class=\"type\" style=\"display: none;\">{kind}</span>\
                 <span class=\"name\" style=\"display: none;\">{name}</span>\
                 </div>\n",
                pre.id
            );
        }
    }
    let style = if show { "" } else { "display: none;" };
    let title = label(fc.locale, "Prerequisites:");
    let heading = crate::i18n::before_label(fc.locale,
        &keyed(fc.locale, "context_modules.prerequisites_message.labels.prerequisites", "Prerequisites"));
    let _ = write!(
        out,
        "<div class=\"prerequisites_message\" title='{title} {esc_list}' style=\"{style}\">{heading} {esc_list}</div>\n</div>\n"
    );
    Ok(())
}

/// Renders `app/views/context_modules/_context_module_next.html.erb`.
pub(super) fn render_context_module_next(
    out: &mut String,
    fc: &FragmentCtx<'_>,
    cm: Option<&ContextModuleRow>,
    items: &[ContentTagRow],
) -> Result<(), Fallback> {
    let comp_reqs = match cm {
        Some(m) => mdb::parse_completion_requirements(m.completion_requirements.as_deref()).map_err(crate::api::raised::stored_yaml)?,
        None => vec![],
    };
    let had_data = !items.is_empty();
    let published_status = if cm.is_some_and(|m| m.workflow_state == "active") {
        "published"
    } else {
        "unpublished"
    };
    let abs_ctx_url = fc.abs_ctx_url;

    let mod_id_str = cm.map(|m| m.id.to_string()).unwrap_or_else(|| "{{ id }}".into());
    let mod_id_opt = cm.map(|m| m.id.to_string()).unwrap_or_default();
    let mod_name_raw = cm.and_then(|m| m.name.as_deref()).unwrap_or("");
    let mod_name_esc = html_escape(mod_name_raw);
    let mod_name_or_nbsp = if mod_name_raw.is_empty() {
        "&nbsp;".to_string()
    } else {
        mod_name_esc.clone()
    };
    let mod_name_or_word = if cm.is_some() {
        mod_name_raw
    } else {
        "module"
    };
    let wf_state = cm
        .map(|m| html_escape(&m.workflow_state))
        .unwrap_or_else(|| "{{ workflow_state }}".into());
    let dom_id = cm.map(|m| m.id.to_string()).unwrap_or_else(|| "blank".into());
    let style_hidden = if cm.is_none() { "display: none;" } else { "" };
    let editable_cls = if fc.can_add { "editable_context_module" } else { "" };
    let has_req_cls = if cm.is_some() && !comp_reqs.is_empty() {
        "has_requirements"
    } else {
        ""
    };
    let reorder_style = if fc.total_modules_count > 1 && fc.can_edit {
        ""
    } else {
        "display: none;"
    };

    let locale = fc.locale;
    let reorder = keyed(locale, "context_modules.context_module_next.reorder_modules", "Drag to reorder modules");
    let toggle = label(locale, "toggle module visibility");
    let _ = write!(
        out,
        "<div class=\"item-group-condensed context_module {editable_cls} {has_req_cls}\" \
         aria-label=\"{mod_name_esc}\" \
         data-workflow-state=\"{wf_state}\" \
         data-module-url=\"{abs_ctx_url}/modules/{mod_id_str}\" \
         data-module-id=\"{mod_id_str}\" \
         id=\"context_module_{dom_id}\" \
         style=\"{style_hidden}\">\n\
         <a id=\"module_{mod_id_opt}\"></a>\n\
         <div class=\"ig-header header\" id=\"{mod_id_opt}\">\n\
         <span class=\"sortable-handle reorder_module_link\" title=\"{reorder}\" style=\"{reorder_style}\">\
         <i aria-hidden=\"true\" class=\"icon-drag-handle\"></i></span>\n\
         <h2 class='screenreader-only'>{mod_name_or_nbsp}</h2>\n\
         <span role=\"button\" tabindex=\"0\" href=\"{abs_ctx_url}/modules/{mod_id_str}/collapse\" \
         class=\"ig-header-title collapse_module_link ellipsis\" \
         aria-controls=\"context_module_content_{mod_id_opt}\" \
         aria-expanded=\"true\" \
         aria-label=\"{mod_name_or_nbsp} {toggle}\" \
         title=\"{mod_name_or_nbsp}\">\
         <i class=\"icon-mini-arrow-down\"></i>\
         <span class=\"name\">{mod_name_or_nbsp}</span>"
    );
    if fc.horizon_course {
        out.push_str("<span class=\"estimated_duration_header_title\"></span><span class=\"estimated_duration_header_minutes\"></span>");
    }
    let _ = write!(
        out,
        "</span>\n\
         <span role=\"button\" tabindex=\"0\" href=\"{abs_ctx_url}/modules/{mod_id_str}/collapse\" \
         class=\"ig-header-title expand_module_link ellipsis\" \
         aria-controls=\"context_module_content_{mod_id_opt}\" \
         aria-expanded=\"false\" \
         aria-label=\"{mod_name_or_nbsp} {toggle}\" \
         title=\"{mod_name_or_nbsp}\">\
         <i class=\"icon-mini-arrow-right\"></i>\
         <span class=\"name ellipsis\">{mod_name_or_nbsp}</span>"
    );
    if fc.horizon_course {
        out.push_str("<span class=\"estimated_duration_header_title\"></span><span class=\"estimated_duration_header_minutes\"></span>");
    }
    out.push_str("</span>\n");

    render_prerequisites_message(out, fc, cm)?;

    let req_type = match cm {
        Some(m) => {
            if !comp_reqs.is_empty() && m.requirement_count == Some(1) {
                "one"
            } else {
                "all"
            }
        }
        None => "",
    };
    let _ = write!(
        out,
        "<div class=\"module_header_items\">\n<div class=\"ig-header-admin\">\n\
         <div class=\"requirements_message\" data-requirement-type=\"{req_type}\">\n"
    );
    if let Some(m) = cm {
        if !comp_reqs.is_empty() {
            let count = m.requirement_count;
            let label = label(locale, if count == Some(1) {
                "Complete One Item"
            } else {
                "Complete All Items"
            });
            let count_str = count.map(|c| c.to_string()).unwrap_or_default();
            let _ = write!(
                out,
                "<ul class=\"pill\"><li aria-label=\"{label}\" data-requirement-count=\"{count_str}\">{label}</li></ul>\n"
            );
        }
    }
    out.push_str("</div>\n");

    if !fc.can_view {
        if let Some(m) = cm {
            let to_be_unlocked = m.unlock_at.is_some_and(|u| u > fc.now);
            let locked_title = if to_be_unlocked {
                let u_str = m
                    .unlock_at
                    .map(|u| datetime_string_in(u, fc.now, fc.user_tz))
                    .unwrap_or_else(|| "&nbsp;".into());
                html_escape(&crate::i18n::t_inferred(locale, "Locked until %{unlock_date}", &[("unlock_date", &u_str)]))
            } else {
                label(locale, "Locked")
            };
            let completed = label(locale, "Completed");
            let module_completed = label(locale, "Module Completed");
            let in_progress = label(locale, "In Progress");
            let module_in_progress = label(locale, "Module In Progress");
            let module_locked = label(locale, "Module Locked");
            let _ = write!(
                out,
                "<div class=\"completion_status\">\
                 <i class=\"icon-check complete_icon\" data-tooltip title=\"{completed}\"><span class=\"screenreader-only\">{module_completed}</span></i>\
                 <i class=\"icon-minimize in_progress_icon\" data-tooltip title=\"{in_progress}\"><span class=\"screenreader-only\">{module_in_progress}</span></i>\
                 <i class=\"icon-lock locked_icon\" data-tooltip title=\"{locked_title}\"><span class=\"screenreader-only\">{module_locked}</span></i>\
                 </div>\n"
            );
        }
    }

    if fc.can_edit {
        let ctx_id_str = cm.map(|m| m.context_id.to_string()).unwrap_or_default();
        let pub_bool = published_status == "published";
        let _ = write!(
            out,
            "<div data-course-id=\"{ctx_id_str}\" data-module-id=\"{mod_id_opt}\" data-published=\"{pub_bool}\" class=\"module-publish-icon\"></div>\n"
        );
    }

    if fc.can_add {
        let add_content = html_escape(&crate::i18n::t_inferred(locale, "Add Content to %{module_name}", &[("module_name", mod_name_or_word)]));
        let _ = write!(
            out,
            "<button aria-label=\"{add_content}\" rel=\"{abs_ctx_url}/modules/{mod_id_str}/items\" class=\"add_module_item_link Button--icon-action\">\
             <i class=\"icon-plus\"></i><span class=\"screenreader-only\">{add_content}</span></button>\n"
        );
    }

    if fc.can_view || fc.can_direct_share {
        let manage = html_escape(&crate::i18n::t_inferred(locale, "Manage %{module_name}", &[("module_name", mod_name_or_word)]));
        let _ = write!(
            out,
            "<button class=\"Button--icon-action al-trigger\" aria-label=\"{manage}\" aria-haspopup=\"false\">\
             <i class=\"icon-more\" aria-hidden=\"true\"></i></button>\n<ul class=\"al-options\">\n"
        );
        if fc.can_edit {
            let move_style = if had_data { "" } else { "display:none;" };
            let move_contents_title = label(locale, "Move module contents");
            let move_contents = label(locale, "Move Contents...");
            let move_module_title = label(locale, "Move this module");
            let move_module = label(locale, "Move Module...");
            let assign_title = label(locale, "Assign this module");
            let assign = label(locale, "Assign To...");
            let title = keyed(locale, "context_modules.context_module_next.links.title.edit_module", "Edit");
            let text = keyed(locale, "context_modules.context_module_next.links.text.edit_module", "Edit");
            let _ = write!(
                out,
                "<li role=\"presentation\"><a href=\"{abs_ctx_url}/modules/{mod_id_str}\" class=\"icon-edit edit_module_link\" title=\"{title}\">{text}</a></li>\n\
                 <li role=\"presentation\" class=\"move-contents-container\" style=\"{move_style}\"><a href=\"#{mod_id_str}\" class=\"move_module_contents_link icon-move-down\" title=\"{move_contents_title}\">{move_contents}</a></li>\n\
                 <li role=\"presentation\"><a href=\"#{mod_id_str}\" class=\"move_module_link icon-updown\" title=\"{move_module_title}\">{move_module}</a></li>\n\
                 <li role=\"presentation\"><a href=\"#{mod_id_str}\" class=\"assign_module_link icon-permissions\" title=\"{assign_title}\">{assign}</a></li>\n"
            );
        }
        if fc.can_delete {
            let title = keyed(locale, "context_modules.context_module_next.links.title.delete_module", "Delete this module");
            let text = keyed(locale, "context_modules.context_module_next.links.text.delete_module", "Delete");
            let _ = write!(
                out,
                "<li role=\"presentation\"><a href=\"{abs_ctx_url}/modules/{mod_id_str}\" class=\"delete_module_link icon-trash\" title=\"{title}\">{text}</a></li>\n"
            );
        }
        if fc.can_add {
            let duplicate_title = label(locale, "Duplicate this module");
            let duplicate_text = label(locale, "Duplicate");
            let duplicate_label = html_escape(&crate::i18n::t_inferred(locale, "Duplicate %{module_name}", &[("module_name", mod_name_or_word)]));
            let _ = write!(
                out,
                "<li role=\"presentation\" class=\"duplicate_module_menu_item\"><a href=\"/api/v1{abs_ctx_url}/modules/{mod_id_str}/duplicate\" class=\"duplicate_module_link icon-copy-course\" aria-label=\"{duplicate_label}\" title=\"{duplicate_title}\">{duplicate_text}</a></li>\n"
            );
        }
        if fc.can_direct_share {
            let send_title = label(locale, "Send this module to another user...");
            let copy_title = label(locale, "Copy this module to a course...");
            let send = label(locale, "Send To...");
            let copy = label(locale, "Copy To...");
            let _ = write!(
            out,
            "<li role=\"presentation\"><a href=\"#\" class=\"module_send_to icon-user\" aria-label=\"{send_title}\" title=\"{send_title}\">{send}</a></li>\n\
                 <li role=\"presentation\"><a href=\"#\" class=\"module_copy_to icon-duplicate\" aria-label=\"{copy_title}\" title=\"{copy_title}\">{copy}</a></li>\n",
            );
        }
        if fc.can_view {
            let mm = fc.menu_tools.get("module_menu").map(Vec::as_slice).unwrap_or(&[]);
            let mgm = fc.menu_tools.get("module_group_menu").map(Vec::as_slice).unwrap_or(&[]);
            let mmm = fc.menu_tools.get("module_menu_modal").map(Vec::as_slice).unwrap_or(&[]);
            if fc.create_external_apps_side_tray_overrides {
                let mut grouped = serde_json::Map::new();
                if !mm.is_empty() {
                    let list: Vec<Value> = mm
                        .iter()
                        .map(|t| {
                            let mut cloned = t.clone();
                            if let Some(obj) = cloned.as_object_mut() {
                                if let Some(bu) = obj.get("base_url").and_then(Value::as_str) {
                                    obj.insert(
                                        "base_url".into(),
                                        Value::String(append_url_params(bu, "modules", &mod_id_str)),
                                    );
                                }
                            }
                            json!({ "context_external_tool": cloned })
                        })
                        .collect();
                    grouped.insert("module_menu".into(), Value::Array(list));
                }
                if !mgm.is_empty() {
                    let list: Vec<Value> = mgm
                        .iter()
                        .map(|t| json!({ "context_external_tool": t }))
                        .collect();
                    grouped.insert("module_group_menu".into(), Value::Array(list));
                }
                if !mmm.is_empty() {
                    let list: Vec<Value> = mmm
                        .iter()
                        .map(|t| json!({ "context_external_tool": t }))
                        .collect();
                    grouped.insert("module_menu_modal".into(), Value::Array(list));
                }
                if !grouped.is_empty() {
                    let j = serde_json::to_string(&Value::Object(grouped))
                        .unwrap_or_else(|_| "{}".into());
                    let _ = write!(
                        out,
                        "<li role=\"presentation\"><a href=\"#\" class=\"module_external_apps icon-integrations\" aria-label=\"View external apps...\" title=\"View external apps...\" data-external-tools=\"{}\" role=\"presentation\">External Apps...</a></li>\n",
                        html_escape(&j)
                    );
                }
            } else {
                render_external_tools_menu_items(
                    out,
                    mm,
                    "menu_tool_link",
                    "module_menu",
                    Some(("modules", &mod_id_str)),
                );
                render_external_tools_menu_items(
                    out,
                    mgm,
                    "menu_tray_tool_link",
                    "module_group_menu",
                    None,
                );
                render_external_tools_menu_items(
                    out,
                    mmm,
                    "menu_tray_tool_link",
                    "module_menu_modal",
                    None,
                );
            }
        }
        out.push_str("</ul>\n");
    }

    let pfg_str = match cm {
        Some(m) => {
            let has_pfg = m
                .completion_events
                .as_deref()
                .is_some_and(|s| s.split(',').any(|e| e == "publish_final_grade"));
            if has_pfg { "true" } else { "&nbsp;" }
        }
        None => "&nbsp;",
    };
    let seq_str = match cm.and_then(|m| m.require_sequential_progress) {
        Some(true) => "true",
        _ => "",
    };
    let _ = write!(
        out,
        "<span style=\"display: none;\">\
         <span class=\"name\">{mod_name_esc}</span>\
         <span class=\"id\">{mod_id_opt}</span>\
         <span class=\"publish_final_grade\">{pfg_str}</span>\
         <span class=\"require_sequential_progress\">{seq_str}</span>\
         </span>\n</div>\n"
    );

    if fc.can_edit {
        out.push_str("<div class=\"view_assign\">\n");
        if let Some(m) = cm {
            if fc.data.module_ids_with_overrides.contains(&m.id) {
                let _ = write!(
                    out,
                    "<i aria-hidden=\"true\" class=\"icon-group\"></i>\
                     <button class=\"btn view_assign_link\" aria-label=\"View {mod_name_esc} Assign To\" title=\"View Assign To\">View Assign To</button>\n"
                );
            }
        }
        out.push_str("</div>\n");
    }

    let _ = write!(
        out,
        "</div>\n</div>\n<div class=\"content\" id=\"context_module_content_{mod_id_opt}\">\n"
    );

    if !fc.modules_perf_active {
        let manageable = if fc.can_view { "manageable" } else { "" };
        let _ = write!(out, "<ul class=\"ig-list items context_module_items {manageable}\">\n");
        if cm.is_some() {
            for item in items {
                render_module_item_next(out, fc, Some(item), &comp_reqs)?;
            }
        }
        out.push_str("</ul>\n");
    }

    if cm.is_none() || (fc.can_view && items.is_empty()) {
        let _ = write!(
            out,
            "<div class='module_dnd' data-context-module-id=\"{mod_id_opt}\"></div>\n"
        );
    }

    let to_be_unlocked = cm.and_then(|m| m.unlock_at).is_some_and(|u| u > fc.now);
    let unlock_style = if to_be_unlocked { "" } else { "display: none;" };
    let unlock_verbose = cm
        .and_then(|m| m.unlock_at)
        .map(|u| datetime_string_verbose_in(u, fc.user_tz))
        .unwrap_or_default();
    let unlock_short = cm
        .and_then(|m| m.unlock_at)
        .map(|u| datetime_string_in(u, fc.now, fc.user_tz))
        .unwrap_or_else(|| "&nbsp;".into());
    let unlock_tooltip = if let Some(u) = cm.and_then(|m| m.unlock_at) {
        let local_time = datetime_string_in(u, fc.now, fc.user_tz);
        let course_time = datetime_string_in(u, fc.now, fc.course_tz);
        if course_time != local_time {
            format!(" data-tooltip data-html-tooltip-title=\"Local: {local_time}<br>Course: {course_time}\"")
        } else {
            format!(" data-tooltip data-html-tooltip-title=\"{local_time}\"")
        }
    } else {
        String::new()
    };

    let student_progress = keyed(locale, "context_modules.context_module_next.links.title.student_progress", "See Student Progress for this Module");
    let started = crate::i18n::t_wrapped(locale, "context_modules.context_module_next.progression_started_count",
        "*%{count}* In Progress", &[("count", "0")], &[r#"<span class="progression_started_count">\1</span>"#]);
    let complete = crate::i18n::t_wrapped(locale, "context_modules.context_module_next.progression_complete_count",
        "*%{count}* Complete", &[("count", "0")], &[r#"<span class="progression_complete_count">\1</span>"#]);
    let unlock = crate::i18n::t_wrapped(locale, "context_modules.context_module_next.module_will_unlock_at",
        "Will unlock *%{unlock_date}*", &[("unlock_date", "\u{0}date\u{0}")],
        &[&format!(r#"<span class="displayed_unlock_at"{unlock_tooltip}>\1</span>"#)])
        .replace("\u{0}date\u{0}", &unlock_short);
    let _ = write!(
        out,
        "<div class=\"footer\">\n<div class=\"progression_container\">\n\
         <a href=\"#\" class=\"progression_details_link\" title=\"{student_progress}\" style=\"display: none;\">\
         <span class=\"progression_started\">{started}</span> \
         <span class=\"progression_complete\">{complete}</span></a>\n\
         <div class=\"unlock_details\" style=\"{unlock_style}\">\
         <div class=\"unlock_at\" style=\"display: none;\">{unlock_verbose}</div>\
         {unlock}\
         </div>\n</div>\n</div>\n</div>\n</div>\n"
    );

    Ok(())
}

/// Renders `app/views/context_modules/_module_item_next.html.erb`.
pub(super) fn render_module_item_next(
    out: &mut String,
    fc: &FragmentCtx<'_>,
    item: Option<&ContentTagRow>,
    completion_criteria: &[CompletionRequirement],
) -> Result<(), Fallback> {
    let data = fc.data;
    let abs_ctx_url = fc.abs_ctx_url;
    let path = item
        .and_then(|t| item_assignment(t, data))
        .and_then(|a| data.mastery_paths.get(&a.id))
        .copied();
    let criterion = item.and_then(|t| completion_criteria.iter().find(|c| c.id == t.id));
    let is_published = item.is_some_and(|t| t.workflow_state == "active");
    let pub_status = if is_published { "published" } else { "unpublished" };

    let disc_checkpoints = item.and_then(|t| {
        if t.content_type_str() != "DiscussionTopic" {
            return None;
        }
        let d = t.content_id.and_then(|id| data.discussions.get(&id))?;
        let aid = d.assignment_id?;
        let asg = data.assignments.get(&aid)?;
        if !asg.has_sub_assignments {
            return None;
        }
        let subs = data.sub_assignments_by_parent.get(&aid)?;
        let rtt = subs
            .iter()
            .find(|s| s.sub_assignment_tag.as_deref() == Some("reply_to_topic"));
        let rte = subs
            .iter()
            .find(|s| s.sub_assignment_tag.as_deref() == Some("reply_to_entry"));
        if rtt.is_some() || rte.is_some() {
            Some((d, rtt, rte))
        } else {
            None
        }
    });
    let show_checkpoints = fc.discussion_checkpoints_enabled && disc_checkpoints.is_some();
    let item_restrictions = item
        .and_then(|t| data.items_restrictions.get(&t.id).copied())
        .unwrap_or(false);

    let dom_id = item.map(|t| t.id.to_string()).unwrap_or_else(|| "blank".into());
    let id_or_tpl = item.map(|t| t.id.to_string()).unwrap_or_else(|| "{{ id }}".into());
    let style_hidden = if item.is_none() { "display: none;" } else { "" };

    let mut li_classes = vec!["context_module_item".to_string()];
    if fc.is_student {
        li_classes.push("student-view".into());
    }
    if let Some(t) = item {
        if item_assignment_can_duplicate(t, data) == Some(false) {
            li_classes.push("cannot-duplicate".into());
        }
        if t.content_type_str() == "Assignment"
            && (!item_quiz_lti(t, data) || fc.commons_new_quizzes)
        {
            li_classes.push("show_assignment_menu".into());
        }
        let ctc = item_content_type_class(t, data, fc.is_student);
        if !ctc.is_empty() {
            li_classes.push(ctc.into());
        }
        if item_graded(t, data) {
            li_classes.push("also_assignment".into());
        }
    }
    let indent_val = if fc.horizon_course {
        0
    } else {
        item.and_then(|t| t.indent).unwrap_or(0)
    };
    li_classes.push(format!("indent_{indent_val}"));
    if let Some(c) = criterion {
        li_classes.push("progression_requirement".into());
        li_classes.push(format!("{}_requirement", c.kind));
    } else {
        li_classes.push("_requirement".into());
    }
    if let Some(t) = item {
        li_classes.push(item_class(t));
        if item_duplicate_able(t, data) {
            li_classes.push("dupeable".into());
        }
    }

    let _ = write!(
        out,
        "<li id=\"context_module_item_{dom_id}\" style=\"{style_hidden}\" class=\"{}\">\n",
        li_classes.join(" ")
    );

    let mut row_classes = vec!["ig-row"];
    if criterion.is_some() {
        row_classes.push("with-completion-requirements");
    }
    if is_published {
        row_classes.push("ig-published");
    }
    if fc.is_student {
        row_classes.push("student-view");
    }
    row_classes.push("no-estimated-duration");
    let _ = write!(out, "<div class=\"{}\">\n", row_classes.join(" "));

    let locale = fc.locale;
    if fc.can_edit || item.is_none() {
        let drag = keyed(locale, "context_modules.module_item_next.drag_to_reorder", "Drag to reorder or move item to another module");
        let _ = write!(out,
            "<div aria-hidden=\"true\" class=\"ig-handle\">\
             <span class=\"draggable-handle move_item_link\" title=\"{drag}\">\
             <i class=\"icon-drag-handle\" aria-hidden=\"true\"></i></span></div>\n",
        );
    }

    let translated_type = label(locale, item_translated_content_type(item, data, fc.is_student));
    let mastery_connect = label(locale, "Mastery Connect");
    let mc_svg = if is_published {
        "mc-assignment-pub-v2.svg"
    } else {
        "mc-assignment-unpub-v2.svg"
    };
    let _ = write!(
        out,
        "<span class=\"type_icon\" title=\"{translated_type}\" role=\"none\">\
         <span class=\"screenreader-only\">{translated_type}</span>\
         <span class=\"ig-type-icon\" aria-hidden=\"true\">\
         <i class=\"icon-document\"></i><i class=\"icon-paperclip\"></i><i class=\"icon-discussion\"></i>\
         <i class=\"icon-assignment\"></i><i class=\"icon-quiz\"></i><i class=\"icon-quiz icon-Solid\"></i>\
         <i class=\"icon-link\"></i>\
         <img id=\"mc_icon\" src=\"/images/icons/{mc_svg}\" alt=\"{mastery_connect}\" style=\"display: none; width: 1rem; height: 1rem;\"/>\
         </span></span>\n<div class=\"ig-info\">\n"
    );

    let is_sub_header = item.is_some_and(|t| t.content_type_str() == "ContextModuleSubHeader");
    if is_sub_header {
        out.push_str("<h3 class=\"module-item-title\">\n");
    } else {
        out.push_str("<div class=\"module-item-title\">\n");
    }

    let title_raw = item.and_then(|t| t.title.as_deref()).unwrap_or("");
    let title_esc = html_escape(title_raw);
    out.push_str("<span class=\"item_name\">\n");
    if let Some(t) = item {
        if t.content_type_str() == "ExternalUrl" && t.new_tab == Some(true) {
            let url_esc = html_escape(t.url.as_deref().unwrap_or(""));
            let _ = write!(
                out,
                "<a title=\"{title_esc}\" class=\"title external_url_link\" target=\"_blank\" href=\"{url_esc}\" data-item-href=\"{abs_ctx_url}/modules/items/{}\">{title_esc}</a>\n",
                t.id
            );
        } else if !is_sub_header {
            let lock_desc = match path {
                Some(Placeholder::Locked) => format!(" aria-describedby=\"module-item-locked-{}\"", t.id),
                _ => String::new(),
            };
            let _ = write!(
                out,
                "<a title=\"{title_esc}\" class=\"ig-title title item_link\" href=\"{abs_ctx_url}/modules/items/{}\" aria-describedby=\"module-item-{}-details\"{lock_desc}>{title_esc}</a>\n",
                t.id, t.id
            );
            if !title_raw.is_empty() && item_restrictions {
                out.push_str("🔒\n");
            }
        }
    } else {
        let _ = write!(
            out,
            "<a title=\"\" class=\"ig-title title item_link\" href=\"{abs_ctx_url}/modules/items/{{{{ id }}}}\" aria-describedby=\"module-item-{{{{ id }}}}-details\"></a>\n"
        );
    }

    let asg = item.and_then(|t| item_assignment(t, data));
    let pts_str = asg
        .and_then(|a| a.points_possible)
        .map(round_if_whole)
        .unwrap_or_else(|| "&nbsp;".into());
    let pos_str = item
        .and_then(|t| t.position)
        .map(|p| p.to_string())
        .unwrap_or_default();
    let url_str = if fc.can_view {
        html_escape(item.and_then(|t| t.url.as_deref()).unwrap_or(""))
    } else {
        String::new()
    };
    let new_tab_str = if fc.can_view {
        if item.is_some_and(|t| t.new_tab == Some(true)) {
            "1"
        } else {
            "0"
        }
    } else {
        ""
    };
    let _ = write!(
        out,
        "<span title=\"{title_esc}\" class=\"title locked_title\">{title_esc}</span>\
         <span class=\"points_possible\" style=\"display: none;\">{pts_str}</span>\
         <span class=\"requirement\" style=\"display: none;\">&nbsp;</span>\
         <span class=\"completion_requirement\" style=\"display: none;\">&nbsp;</span>\
         <span class=\"position\" style=\"display: none;\">{pos_str}</span>\
         <span class=\"url\" style=\"display: none;\">{url_str}</span>\
         <span class=\"new_tab\" style=\"display: none;\">{new_tab_str}</span>\
         <span class=\"estimated_duration_minutes\" style=\"display: none;\"></span>\
         <span class=\"can_set_estimated_duration\" style=\"display: none;\"></span>\
         </span>\n</div>\n"
    );

    let crit_cls = if criterion.is_some() { "defined" } else { "" };
    let crit_min_score = criterion
        .and_then(|c| c.min_score)
        .map(format_criterion_num)
        .unwrap_or_else(|| "&nbsp;".into());
    let crit_min_pct = criterion
        .and_then(|c| c.min_percentage)
        .map(format_criterion_num)
        .unwrap_or_else(|| "&nbsp;".into());
    let crit_type = criterion
        .map(|c| html_escape(&c.kind))
        .unwrap_or_else(|| "&nbsp;".into());
    let type_span = item
        .map(|t| item_content_type_class(t, data, false))
        .unwrap_or("&nbsp;");
    let id_span = item
        .map(|t| t.id.to_string())
        .unwrap_or_else(|| "&nbsp;".into());
    let graded_span = if item.is_some_and(|t| item_graded(t, data)) {
        "1"
    } else {
        "0"
    };
    let _ = write!(
        out,
        "<div class=\"module_item_icons nobr\">\
         <span class=\"criterion {crit_cls}\">\
         <span class=\"min_score\" style=\"display: none;\">{crit_min_score}</span>\
         <span class=\"min_percentage\" style=\"display: none;\">{crit_min_pct}</span>\
         <span class=\"criterion_type\" style=\"display: none;\">{crit_type}</span>\
         </span>\
         <span class=\"type\" style=\"display: none;\">{type_span}</span>\
         <span class=\"id\" style=\"display: none;\">{id_span}</span>\
         <span class=\"graded\" style=\"display: none;\">{graded_span}</span>\
         </div>\n"
    );

    let _ = write!(out, "<div id=\"module-item-{id_or_tpl}-details\" class=\"ig-details\">\n");
    if !fc.is_student && show_checkpoints {
        out.push_str(
            "<div class=\"ig-details__item reply_to_topic_display\"></div>\
             <div class=\"ig-details__item reply_to_entry_display\"></div>\n",
        );
    }
    let peer_review_sub = item.and_then(|t| {
        if t.content_type_str() != "Assignment" {
            return None;
        }
        let cid = t.content_id?;
        data.sub_assignments_by_parent.get(&cid)?.iter().find(|s| {
            s.kind.as_deref() == Some("PeerReviewSubAssignment")
        })
    });
    let show_peer_review_info = !fc.is_student
        && fc.peer_review_alloc_enabled
        && item.is_some_and(|t| {
            t.content_type_str() == "Assignment"
                && t.content_id
                    .and_then(|id| data.assignments.get(&id))
                    .is_some_and(|a| a.peer_reviews == Some(true))
                && peer_review_sub.is_some()
        });
    let render_peer_review_container = !fc.is_student
        && fc.peer_review_alloc_enabled
        && (item.is_none()
            || (item.is_some_and(|t| t.content_type_str() == "Assignment")
                && peer_review_sub.is_some()));

    if !show_peer_review_info {
        let _ = write!(
            out,
            "<div id=\"module-item-{id_or_tpl}-due-date\" class=\"due_date_display ig-details__item\"></div>\n"
        );
        let show_points = (item.is_none() && !fc.is_student)
            || (item.is_some_and(|t| item_graded(t, data)) && !fc.rqd_check_extra);
        if show_points {
            let _ = write!(
                out,
                "<div id=\"module-item-{id_or_tpl}-points\" class=\"points_possible_display ig-details__item\"></div>\n"
            );
        }
    }
    if render_peer_review_container {
        let cid_str = item
            .and_then(|t| t.content_id)
            .map(|id| id.to_string())
            .unwrap_or_else(|| "{{ content_id }}".into());
        let cmid_str = item
            .and_then(|t| t.context_module_id)
            .map(|id| id.to_string())
            .unwrap_or_else(|| "{{ context_module_id }}".into());
        let pr_style = if show_peer_review_info {
            ""
        } else {
            "display: none;"
        };
        let _ = write!(
            out,
            "<div class=\"peer-review-info-container\" id=\"module_teacher_peer_review_info_{cid_str}_{cmid_str}\" style=\"{pr_style}\"></div>\n"
        );
    }

    let score_display = format!("<span class=\"min_score\">{crit_min_score}</span>");
    let pct_display = format!("<span class=\"min_percentage\">{crit_min_pct}</span>");
    let _ = write!(out,
        "<div id=\"module-item-{id_or_tpl}-requirement\" class=\"requirement-description ig-details__item\">\
         <span class=\"completion_requirement\">");
    // Each score is a safe span. Insert it after translating and escaping
    // the rest of the text, just like the html_safe argument in the view.
    for (kind, score, unit) in [("min_score", score_display, ""), ("min_percentage", pct_display, "%")] {
        let _ = write!(out, "<span class=\"requirement_type {kind}_requirement\">");
        for (state, action, sr) in [
            ("unfulfilled", "Score at least", format!("Must score at least %{{score}}{unit} to complete this module item")),
            ("fulfilled", "Scored at least", format!("Module item has been completed by scoring at least %{{score}}{unit}")),
        ] {
            let text = keyed(locale, &format!("context_modules.module_item_next.{kind}.{state}"),
                             &format!("{action} %{{score}}{unit}")).replace("%{score}", &score);
            let sr = label(locale, &sr).replace("%{score}", &score);
            let _ = write!(out, "<span class=\"{state}\">{text}<span class=\"screenreader-only\">{sr}</span></span>");
        }
        out.push_str("</span>");
    }
    let requirements = [
        ("must_view", "View", "Must view in order to complete this module item", "Viewed", "Module item has been viewed and is complete"),
        ("must_mark_done", "Mark done", "Must mark this module item done in order to complete", "Marked done", "Module item marked as done and is complete"),
        ("must_contribute", "Contribute", "Must contribute to this module item to complete it", "Contributed", "Contributed to this module item and is complete"),
        ("must_submit", "Submit", "Must submit this module item to complete it", "Submitted", "Module item submitted and is complete"),
    ];
    for (kind, todo, todo_sr, done, done_sr) in requirements {
        let _ = write!(out, "<span class=\"requirement_type {kind}_requirement\">");
        for (state, text, sr) in [("unfulfilled", todo, todo_sr), ("fulfilled", done, done_sr)] {
            let text = if matches!(kind, "must_contribute" | "must_submit") {
                keyed(locale, &format!("context_modules.module_item_next.{kind}.{state}"), text)
            } else {
                label(locale, text)
            };
            let sr = label(locale, sr);
            let _ = write!(out, "<span class=\"{state}\">{text}<span class=\"screenreader-only\">{sr}</span></span>");
        }
        out.push_str("</span>");
    }
    out.push_str("</span></div>\n\
         <div class=\"estimated_duration_display ig-details__item\"></div>\
         <div class=\"mc_objectives ig-details__item\"></div>\n</div>\n");

    if is_sub_header {
        out.push_str("</h3>\n");
    } else {
        out.push_str("</div>\n");
    }

    if !fc.can_view {
        out.push_str("<div class=\"module-item-status-icon\"></div>\n");
    }

    let ds_type = item.and_then(item_direct_share_type);
    let direct_shareable = ds_type.is_some();
    if fc.can_view || item.is_none() || (fc.can_direct_share && direct_shareable) {
        out.push_str("<div class=\"ig-admin\">\n");
        let item_id_opt = item.map(|t| t.id.to_string()).unwrap_or_default();
        let item_type_opt = item
            .map(|t| item_content_type_class(t, data, false))
            .unwrap_or("");
        let item_cid_opt = item
            .and_then(|t| t.content_id)
            .map(|id| id.to_string())
            .unwrap_or_default();
        if fc.can_view || item.is_none() {
            let ctx_id_opt = item.map(|t| t.context_id.to_string()).unwrap_or_default();
            let cm_id_opt = item
                .and_then(|t| t.context_module_id)
                .map(|id| id.to_string())
                .unwrap_or_default();
            let asg_id_opt = asg.map(|a| a.id.to_string()).unwrap_or_default();
            let is_cyoeable = match item {
                Some(t) => {
                    if item_cyoe_able(t, data) {
                        "true"
                    } else {
                        "false"
                    }
                }
                None => "",
            };
            let published_attr = match item {
                Some(_) => {
                    if pub_status == "published" {
                        "true"
                    } else {
                        "false"
                    }
                }
                None => "",
            };
            let publishable_bool = item_publishable(item, data)
                && !(fc.horizon_course
                    && item.is_some_and(|t| t.content_type_str() == "Quizzes::Quiz"));
            let unpublishable_bool = item_unpublishable(item, data);
            let pub_id = item_publishable_id(item, data);
            let pub_at = item_publish_at(item, data);

            let _ = write!(
                out,
                "<span data-module-item-id=\"{item_id_opt}\" data-module-type=\"{item_type_opt}\" data-content-id=\"{item_cid_opt}\" class=\"lock-icon\"></span>\n\
                 <span data-module-item-name=\"{title_esc}\" \
                 data-module-type=\"{item_type_opt}\" \
                 data-content-id=\"{item_cid_opt}\" \
                 data-id=\"{}\" \
                 data-course-id=\"{ctx_id_opt}\" \
                 data-module-id=\"{cm_id_opt}\" \
                 data-module-item-id=\"{item_id_opt}\" \
                 data-assignment-id=\"{asg_id_opt}\" \
                 data-is-cyoeable=\"{is_cyoeable}\" \
                 data-published=\"{published_attr}\" \
                 data-publishable=\"{publishable_bool}\" \
                 data-unpublishable=\"{unpublishable_bool}\" \
                 data-publish-at=\"{pub_at}\" \
                 data-publish-title=\"{title_esc}\" \
                 title=\"\" data-tooltip \
                 class=\"publish-icon {pub_status}\">\
                 <i class=\"icon-{pub_status}\"></i></span>\n",
                html_escape(&pub_id)
            );
        }

        let manage_label = html_escape(&crate::i18n::t_inferred(locale, "Manage %{item_name}",
            &[("item_name", if title_raw.is_empty() { "item" } else { title_raw })]));
        let details = label(locale, "Edit item details");
        let edit = label(locale, "Edit");
        let assign_title = label(locale, "Assign this module");
        let assign_to = label(locale, "Assign To...");
        let duplicate_item = label(locale, "Duplicate Item");
        let duplicate = label(locale, "Duplicate");
        let move_item = label(locale, "Move this item");
        let move_to = label(locale, "Move to...");
        let decrease = label(locale, "Decrease indent");
        let increase = label(locale, "Increase indent");
        let remove_item = label(locale, "Remove this item from the module");
        let remove = label(locale, "Remove");
        let _ = write!(
            out,
            "<div class=\"inline-block cog-menu-container\">\
             <a class=\"al-trigger al-trigger-gray\" role=\"button\" tabindex=\"0\">\
             <i class=\"icon-more\" aria-hidden=\"true\"></i>\
             <span class=\"screenreader-only\">{manage_label}</span></a>\n<ul class=\"al-options\">\n"
        );

        let is_quiz_lti = item.is_some_and(|t| item_quiz_lti(t, data));
        if fc.additional_speedgrader_links {
            if fc.can_edit || item.is_none() {
                let _ = write!(
                    out,
                    "<li role=\"presentation\"><a href=\"{abs_ctx_url}/modules/items/{id_or_tpl}\" class=\"edit_item_link edit_link\" title=\"{details}\"><i class='icon-edit'></i> {edit}</a></li>\n"
                );
            }
            if (fc.can_add || item.is_none()) && is_quiz_lti {
                let _ = write!(
                    out,
                    "<li role=\"presentation\"><a href=\"{abs_ctx_url}/modules/items/{id_or_tpl}?build=true\" title=\"Build quiz\"><i class='icon-quiz'></i> Build</a></li>\n"
                );
            }
            if fc.can_manage_speed_grader {
                let sg_id = match item {
                    Some(_) => format!("{item_type_opt}-{item_cid_opt}"),
                    None => "blank".into(),
                };
                let sg_show = asg.is_some()
                    && matches!(
                        item_type_opt,
                        "assignment" | "quiz" | "lti-quiz" | "discussion_topic"
                    )
                    && pub_status == "published";
                let sg_cls = if sg_show { "" } else { "hidden" };
                let sg_asg_id = asg
                    .map(|a| a.id.to_string())
                    .unwrap_or_else(|| "{{ assignment_id }}".into());
                let _ = write!(
                    out,
                    "<li id=\"speed-grader-container-{sg_id}\" role='presentation' class=\"speed-grader-link-container {sg_cls}\">\
                     <a href=\"{abs_ctx_url}/gradebook/speed_grader?assignment_id={sg_asg_id}\" target=\"_blank\" rel=\"noopener\" title=\"SpeedGrader\"><i class='icon-speed-grader'></i> SpeedGrader</a></li>\n"
                );
            }
            let show_assign_to = item.is_some_and(|t| {
                item_show_assign_to(t, data) && item_can_manage_assign_to(t, data)
            });
            let assign_cls = if show_assign_to { "" } else { "hidden" };
            let ctx_id_opt = item.map(|t| t.context_id.to_string()).unwrap_or_default();
            let has_asg_str = match item {
                Some(_) => {
                    if asg.is_some() {
                        "true"
                    } else {
                        ""
                    }
                }
                None => "",
            };
            let has_cp_str = match item {
                Some(_) => match asg {
                    Some(a) => {
                        let is_cp_parent = a.has_sub_assignments
                            && data.sub_assignments_by_parent.get(&a.id).is_some_and(|subs| {
                                subs.iter().any(|s| {
                                    matches!(
                                        s.sub_assignment_tag.as_deref(),
                                        Some("reply_to_topic" | "reply_to_entry")
                                    )
                                })
                            });
                        if is_cp_parent {
                            "true"
                        } else {
                            "false"
                        }
                    }
                    None => "",
                },
                None => "",
            };
            let _ = write!(
                out,
                "<li class=\"assign-to-option {assign_cls}\" role=\"presentation\">\
                 <a class=\"module-item-assign-to-link\" href=\"#{id_or_tpl}\" title=\"{assign_title}\">\
                 <span class=\"assign-to-link-resources\" translate=\"no\" \
                 data-item-id=\"{item_id_opt}\" data-item-name=\"{title_esc}\" \
                 data-item-type=\"{item_type_opt}\" data-item-context-id=\"{ctx_id_opt}\" \
                 data-item-content-id=\"{item_cid_opt}\" data-item-has-assignment=\"{has_asg_str}\" \
                 data-item-has-assignment-checkpoint=\"{has_cp_str}\"></span>\
                 <i class='icon-permissions'></i> {assign_to}</a></li>\n"
            );
            if fc.can_add || item.is_none() {
                let _ = write!(
                    out,
                    "<li class=\"dupe-option\" role=\"presentation\"><a href=\"/api/v1{abs_ctx_url}/modules/items/{id_or_tpl}/duplicate\" class=\"duplicate_item_link\" title=\"{duplicate_item}\"><i class='icon-copy-course'></i> {duplicate}</a></li>\n"
                );
            }
            if fc.can_edit || item.is_none() {
                let _ = write!(
                    out,
                    "<li role=\"presentation\"><a href=\"#{id_or_tpl}\" aria-label=\"{move_item}\" class=\"move_module_item_link\" title=\"{move_item}\"><i class='icon-updown'></i> {move_to}</a></li>\n"
                );
                if !fc.horizon_course {
                    let _ = write!(
                        out,
                        "<li role=\"presentation\"><a href=\"{abs_ctx_url}/modules/items/{id_or_tpl}\" class=\"outdent_item_link\" title=\"{decrease}\"><i class='icon-arrow-left'></i> {decrease}</a></li>\n\
                         <li role=\"presentation\"><a href=\"{abs_ctx_url}/modules/items/{id_or_tpl}\" class=\"indent_item_link\" title=\"{increase}\"><i class='icon-arrow-right'></i> {increase}</a></li>\n"
                    );
                }
            }
            if fc.can_direct_share && (item.is_none() || direct_shareable) {
                let ds_t = ds_type.unwrap_or("");
                let ds_sc = item.map(item_direct_share_select_class).unwrap_or("");
                let send_title = label(locale, "Send this module item to another user...");
                let copy_title = label(locale, "Copy this module item to a course...");
                let send = label(locale, "Send To...");
                let copy = label(locale, "Copy To...");
                let _ = write!(
                    out,
                    "<li role=\"presentation\"><a href=\"#\" class=\"module_item_send_to\" data-content-id=\"{item_cid_opt}\" data-content-type=\"{ds_t}\" title=\"{send_title}\" aria-label=\"{send_title}\"><i class='icon-user'></i> {send}</a></li>\n\
                     <li role=\"presentation\"><a href=\"#\" class=\"module_item_copy_to\" data-select-id=\"{item_cid_opt}\" data-select-class=\"{ds_sc}\" title=\"{copy_title}\" aria-label=\"{copy_title}\"><i class='icon-duplicate'></i> {copy}</a></li>\n"
                );
            }
            if fc.can_view || item.is_none() {
                render_item_menu_tools(out, fc, item, &id_or_tpl);
            }
            if (fc.can_delete || item.is_none()) && !(fc.horizon_course && is_published) {
                let _ = write!(
                    out,
                    "<li role=\"presentation\"><a href=\"{abs_ctx_url}/modules/items/{id_or_tpl}\" class=\"delete_item_link delete_link\" title=\"{remove_item}\"><i class=\"icon-trash\"></i> {remove}</a></li>\n"
                );
            }
        } else {
            if fc.can_edit || item.is_none() {
                let _ = write!(
                    out,
                    "<li role=\"presentation\"><a href=\"{abs_ctx_url}/modules/items/{id_or_tpl}\" class=\"edit_item_link edit_link\" title=\"{details}\"><i class='icon-edit'></i> {edit}</a></li>\n\
                     <li role=\"presentation\"><a href=\"#{id_or_tpl}\" aria-label=\"{move_item}\" class=\"move_module_item_link icon-updown\" title=\"{move_item}\">Move to...</a></li>\n\
                     <li role=\"presentation\"><a href=\"{abs_ctx_url}/modules/items/{id_or_tpl}\" class=\"outdent_item_link\" title=\"{decrease}\"><i class='icon-arrow-left'></i> {decrease}</a></li>\n\
                     <li role=\"presentation\"><a href=\"{abs_ctx_url}/modules/items/{id_or_tpl}\" class=\"indent_item_link\" title=\"{increase}\"><i class='icon-arrow-right'></i> {increase}</a></li>\n"
                );
            }
            if fc.can_add || item.is_none() {
                if is_quiz_lti {
                    let _ = write!(
                        out,
                        "<li role=\"presentation\"><a href=\"{abs_ctx_url}/modules/items/{id_or_tpl}?build=true\" title=\"Build quiz\"><i class='icon-quiz'></i> Build</a></li>\n"
                    );
                }
                let _ = write!(
                    out,
                    "<li class=\"dupe-option\" role=\"presentation\"><a href=\"/api/v1{abs_ctx_url}/modules/items/{id_or_tpl}/duplicate\" class=\"duplicate_item_link\" title=\"{duplicate_item}\"><i class='icon-copy-course'></i> {duplicate}</a></li>\n"
                );
            }
            if fc.can_delete || item.is_none() {
                let _ = write!(
                    out,
                    "<li role=\"presentation\"><a href=\"{abs_ctx_url}/modules/items/{id_or_tpl}\" class=\"delete_item_link delete_link\" title=\"{remove_item}\"><i class=\"icon-trash\"></i> {remove}</a></li>\n"
                );
            }
            if fc.can_direct_share && (item.is_none() || direct_shareable) {
                let ds_t = ds_type.unwrap_or("");
                let ds_sc = item.map(item_direct_share_select_class).unwrap_or("");
                let send_title = label(locale, "Send this module item to another user...");
                let copy_title = label(locale, "Copy this module item to a course...");
                let send = label(locale, "Send To...");
                let copy = label(locale, "Copy To...");
                let _ = write!(
                    out,
                    "<li role=\"presentation\"><a href=\"#\" class=\"module_item_send_to\" data-content-id=\"{item_cid_opt}\" data-content-type=\"{ds_t}\" title=\"{send_title}\" aria-label=\"{send_title}\"><i class='icon-user'></i> {send}</a></li>\n\
                     <li role=\"presentation\"><a href=\"#\" class=\"module_item_copy_to\" data-select-id=\"{item_cid_opt}\" data-select-class=\"{ds_sc}\" title=\"{copy_title}\" aria-label=\"{copy_title}\"><i class='icon-duplicate'></i> {copy}</a></li>\n"
                );
            }
            if fc.can_view || item.is_none() {
                render_item_menu_tools(out, fc, item, &id_or_tpl);
            }
        }
        out.push_str("</ul>\n</div>\n</div>\n");
    }

    out.push_str("</div>\n");

    // Student discussion checkpoints
    if fc.is_student && show_checkpoints {
        if let Some((disc, rtt, rte)) = disc_checkpoints {
            let indent = item.and_then(|t| t.indent).unwrap_or(0);
            let left_pad = match indent {
                1 => "60px",
                2 => "80px",
                3 => "100px",
                4 => "120px",
                5 => "140px",
                _ => "40px",
            };
            let _ = write!(out, "<div class=\"context_module_item indent_{indent}\">\n");
            for cp in [rtt, rte].into_iter().flatten() {
                let _ = write!(
                    out,
                    "<div class=\"ig-row\" data-testid=\"checkpoint\" style=\"display: flex; align-items: center;\">\
                     <span class=\"ig-type-icon\" aria-hidden=\"true\" style=\"display: inline-block; max-width: 1.75rem; font-size: 1.125rem; padding-left: {left_pad}\">\
                     <i class='icon-arrow-nest'></i></span>"
                );
                let submitted = data.student_sub_states.get(&cp.id).is_some_and(|(ws, st)| {
                    ws == "submitted" || (ws == "graded" && st.is_some())
                });
                if submitted {
                    out.push_str(
                        "<span class=\"ig-type-icon\" aria-hidden=\"true\" style=\"display: inline-block; max-width: 1rem; font-size: 1.125rem;\"><i class='icon-complete'></i></span>\
                         <span class=\"screenreader-only\">submitted</span>",
                    );
                }
                let cp_label = if cp.sub_assignment_tag.as_deref() == Some("reply_to_topic") {
                    "Reply to Topic".to_string()
                } else {
                    format!(
                        "Required Replies ({})",
                        disc.reply_to_entry_required_count.unwrap_or(0)
                    )
                };
                let _ = write!(
                    out,
                    "<div style=\"display: inline-block\">\
                     <div class=\"module-item-title\" style=\"display: block; margin-left: 10px;\">\
                     <span class=\"item_name\"><span class=\"ig-title\">{cp_label}</span></span></div>"
                );
                let eff_due_at = data
                    .student_cp_due_ats
                    .get(&cp.id)
                    .copied()
                    .unwrap_or(cp.due_at);
                if let Some(due_at) = eff_due_at {
                    let _ = write!(
                        out,
                        "<div class=\"ig-details\" style=\"display: block; margin-left: 10px;\">\
                         <div class=\"ig-details__item\">{}</div></div>",
                        datetime_string_in(due_at, fc.now, fc.user_tz)
                    );
                }
                out.push_str("</div></div>\n");
            }
            out.push_str("</div>\n");
        }
    }

    out.push_str("</li>\n");

    if fc.is_student && fc.assignments_2_student_enabled {
        if let Some(t) = item {
            if t.content_type_str() == "Assignment" {
                let cid_str = t.content_id.map(|id| id.to_string()).unwrap_or_default();
                let cmid_str = t
                    .context_module_id
                    .map(|id| id.to_string())
                    .unwrap_or_default();
                let _ = write!(
                    out,
                    "<div id=\"module_student_view_peer_reviews_{cid_str}_{cmid_str}\"></div>\n"
                );
            }
        }
    }

    if fc.is_student
        && let (Some(tag), Some(path)) = (item, path)
    {
        render_conditional_item(out, fc, tag, path);
    }
    Ok(())
}

/// `_module_item_conditional_next.html.erb`, after the item and its peer reviews.
fn render_conditional_item(out: &mut String, fc: &FragmentCtx<'_>, tag: &ContentTagRow, path: Placeholder) {
    let id = tag.id;
    let indent = tag.indent.unwrap_or(0);
    let (label, icon, kind) = match path {
        Placeholder::Locked => ("Locked Content", "lock", "Locked"),
        Placeholder::Choice(_) => ("Content Choice", "unlock", "Choice"),
        Placeholder::Processing => ("Mastery path processing", "lock", "Locked"),
    };
    let _ = write!(
        out,
        r#"<li id="context_module_item_{id}" class="context_module_item context_module_item_conditional_info indent_{indent}">
<div class="ig-row mastery_path_row">
<span class="type_icon" title="{label}"><span class="ig-type-icon">
<i class="icon-{icon}" aria-label="Item type: {kind}"></i>
</span></span>
<div class="ig-info"><div class="module-item-title">
"#
    );
    if let Placeholder::Choice(count) = path {
        let url = fc.abs_ctx_url;
        let plural = if count == 1 { "" } else { "s" };
        let _ = write!(
            out,
            r#"<span class="item_name">
<a href="{url}/modules/items/{id}/choose" title="Choose Assignment Group" class="ig-title">Choose Assignment Group</a>
</span>
<span class='conditional_options_count'>{count} Option{plural}</span>
"#
        );
    } else {
        // Rails uses the underlying content title even if the tag has been renamed.
        let data = fc.data;
        let title = tag.content_id.and_then(|cid| match tag.content_type_str() {
            "Quizzes::Quiz" | "Quiz" => data.quizzes.get(&cid)?.title.as_deref(),
            "DiscussionTopic" => data.discussions.get(&cid)?.title.as_deref(),
            "WikiPage" => data.wiki_pages.get(&cid)?.title.as_deref(),
            _ => data.assignments.get(&cid)?.title.as_deref(),
        });
        let title = html_escape(title.unwrap_or(""));
        let message = if matches!(path, Placeholder::Locked) {
            format!("Locked until &quot;{title}&quot; is graded")
        } else {
            format!("Locked until mastery path is processed for &quot;{title}&quot;")
        };
        let _ = writeln!(
            out,
            r#"<span class="item_name" id="module-item-locked-{id}"><em class="ig-title">{message}</em></span>"#
        );
    }
    out.push_str("</div></div>\n</div>\n</li>\n");
}

fn render_item_menu_tools(
    out: &mut String,
    fc: &FragmentCtx<'_>,
    item: Option<&ContentTagRow>,
    id_or_tpl: &str,
) {
    let mapping = [
        ("assignment_menu", "Assignment"),
        ("discussion_topic_menu", "DiscussionTopic"),
        ("file_menu", "Attachment"),
        ("quiz_menu", "Quizzes::Quiz"),
        ("wiki_page_menu", "WikiPage"),
    ];
    for (menu_type, ct) in mapping {
        let matches_type = item.is_none_or(|t| t.content_type_str() == ct);
        if !matches_type {
            continue;
        }
        let tools = fc.menu_tools.get(menu_type).map(Vec::as_slice).unwrap_or(&[]);
        if tools.is_empty() {
            continue;
        }
        if menu_type == "file_menu" {
            let cid_str = item
                .and_then(|t| t.content_id)
                .map(|id| id.to_string())
                .unwrap_or_else(|| "{{ content_id }}".into());
            render_external_tools_menu_items(
                out,
                tools,
                "menu_tool_link",
                menu_type,
                Some(("files", &cid_str)),
            );
        } else {
            render_external_tools_menu_items(
                out,
                tools,
                "menu_tool_link",
                menu_type,
                Some(("module_items", id_or_tpl)),
            );
        }
    }
}

pub(super) const MODULES_KEYBOARD_NAV_HTML: &str = r#"<ul class="navigation_list" tabindex="-1">
    <li>
      <span class="keycode">⟦⟧Up⟦/⟧</span>
      <span class="colon">:</span>
      <span class="description">⟦⟧Previous Module/Item⟦/⟧</span>
    </li>
    <li>
      <span class="keycode">⟦⟧Down⟦/⟧</span>
      <span class="colon">:</span>
      <span class="description">⟦⟧Next Module/Item⟦/⟧</span>
    </li>
    <li>
      <span class="keycode">⟦⟧Space⟦/⟧</span>
      <span class="colon">:</span>
      <span class="description">⟦⟧Move Module/Item⟦/⟧</span>
    </li>
    <li>
      <span class="keycode">⟦⟧j⟦/⟧</span>
      <span class="colon">:</span>
      <span class="description">⟦⟧Previous Module/Item⟦/⟧</span>
    </li>
    <li>
      <span class="keycode">⟦⟧k⟦/⟧</span>
      <span class="colon">:</span>
      <span class="description">⟦⟧Next Module/Item⟦/⟧</span>
    </li>
    <li>
      <span class="keycode">⟦⟧e⟦/⟧</span>
      <span class="colon">:</span>
      <span class="description">⟦⟧Edit Module/Item⟦/⟧</span>
    </li>
    <li>
      <span class="keycode">⟦⟧d⟦/⟧</span>
      <span class="colon">:</span>
      <span class="description">⟦⟧Delete Current Module/Item⟦/⟧</span>
    </li>
    <li>
      <span class="keycode">⟦⟧i⟦/⟧</span>
      <span class="colon">:</span>
      <span class="description">⟦⟧Increase Indent⟦/⟧</span>
    </li>
    <li>
      <span class="keycode">⟦⟧o⟦/⟧</span>
      <span class="colon">:</span>
      <span class="description">⟦⟧Decrease Indent⟦/⟧</span>
    </li>
    <li>
      <span class="keycode">⟦⟧n⟦/⟧</span>
      <span class="colon">:</span>
      <span class="description">⟦⟧New Module⟦/⟧</span>
    </li>
  </ul>
"#;

pub(super) struct ClassicContentArgs<'a> {
    pub fc: &'a FragmentCtx<'a>,
    pub origin: &'a str,
    pub include_csrf: bool,
    pub modules_all: &'a [ContextModuleRow],
    pub modules_to_show: &'a [ContextModuleRow],
    pub items_by_mod: &'a HashMap<i64, Vec<ContentTagRow>>,
    pub can_view_grades: bool,
    pub can_add_assignments: bool,
    pub allow_web_export: bool,
    pub allow_menu_tools: bool,
    pub last_web_export: Option<NaiveDateTime>,
    pub progress_id: Option<i64>,
    pub instui_header: bool,
    pub feature_teacher_mod_sel: bool,
    pub feature_student_mod_sel: bool,
    pub show_teacher_only_id: Option<i64>,
    pub show_student_only_id: Option<i64>,
    pub new_quizzes_enabled: bool,
    pub new_quizzes_by_default: bool,
    pub newquizzes_engine_selected: Option<&'a str>,
    pub csrf_token: &'a str,
    pub default_new_tab: bool,
    pub wiki_pages: &'a [(i64, String)],
    pub folders: &'a [(i64, String, Option<i64>)],
    pub quizzes: &'a [(i64, String, &'static str)],
    pub quizzes_has_both: bool,
    pub asg_groups: &'a [(i64, String)],
    pub asgs: &'a [(i64, String, i64)],
    pub discussions: &'a [(i64, String)],
    pub menu_tools_raw: &'a [Value],
}

/// Renders `app/views/context_modules/_content_next.html.erb` for `context_modules#index`.
pub(super) fn render_classic_content_next(a: &ClassicContentArgs<'_>) -> Result<String, Fallback> {
    let fc = a.fc;
    let locale = fc.locale;
    let heading = keyed(locale, "context_modules.content_next.headings.course_modules", "Course Modules");
    let cid = fc.course.id;
    let abs_ctx_url = fc.abs_ctx_url;
    let mut html = String::with_capacity(24_576);

    if fc.can_edit {
        let warning = keyed(locale, "context_modules.content_next.modules_keyboard_hint_updated", "Warning: For improved accessibility in reordering Modules (or Module items), please use the Move To Dialog option found in the menu.");
        let _ = write!(
            html,
            r##"<div tabindex="0" class="drag_and_drop_warning screenreader-only">{warning}</div>"##,
        );
    }

    if a.instui_header {
        let last_export_date = a
            .last_web_export
            .map(|dt| Value::String(datetime_string_in(dt, fc.now, fc.user_tz)))
            .unwrap_or(Value::Null);
        let header_props = json!({
            "title": "Modules",
            "viewProgress": {
                "label": "View Progress",
                "url": format!("/courses/{cid}/modules/progressions"),
                "visible": a.can_view_grades,
            },
            "publishMenu": {
                "courseId": cid,
                "runningProgressId": a.progress_id,
                "disabled": a.modules_all.is_empty(),
                "visible": fc.can_edit,
            },
            "addModule": {
                "label": "Add Module",
                "visible": fc.can_add,
            },
            "moreMenu": {
                "label": "Modules Settings",
                "menuTools": {
                    "items": a.menu_tools_raw,
                    "visible": a.allow_menu_tools,
                },
                "exportCourseContent": {
                    "label": "Export Course Content",
                    "url": format!("{abs_ctx_url}/start_offline_web_export"),
                    "visible": if a.allow_web_export { Value::Bool(true) } else { Value::Null },
                },
            },
            "lastExport": {
                "label": "Last Export: ",
                "url": format!("{abs_ctx_url}/offline_web_exports"),
                "date": last_export_date,
                "visible": a.last_web_export.is_some(),
            },
        });
        let props_json = serde_json::to_string(&header_props).unwrap_or_else(|_| "{}".into());
        let _ = write!(
            html,
            "<div id=\"context-modules-header-root\" data-props='{}'></div>\n",
            props_json.replace('\'', "&#39;")
        );
    } else {
        let _ = write!(html, r##"<h1 class="context-modules-title screenreader-only">{heading}</h1>"##);
        let collapse_modules = label(locale, "Collapse All Modules");
        let collapse = label(locale, "Collapse All");
        html.push_str(r##"<div class="header-bar"><div class="header-bar-right header-bar__module-layout"><div class="header-bar-right__buttons">"##);
        let _ = write!(
            html,
            r##"<button class="btn" id="expand_collapse_all" aria-expanded="false" data-expand="false" data-url="{abs_ctx_url}/collapse_all_modules" aria-label="{collapse_modules}">{collapse}</button>"##
        );
        if a.can_view_grades {
            let progress = keyed(locale, "context_modules.content_next.links.student_progress", "View Progress");
            let _ = write!(
                html,
                r##"<a class="btn module_progressions_link" href="/courses/{cid}/modules/progressions">{progress}</a>"##
            );
        }
        if a.allow_web_export {
            let csrf_input = if a.include_csrf {
                format!(
                    r##"<input type="hidden" name="authenticity_token" value="{}" autocomplete="off" />"##,
                    html_escape(a.csrf_token)
                )
            } else {
                String::new()
            };
            let export_course = label(locale, "Export Course Content");
            let _ = write!(
                html,
                r##"<form action="{abs_ctx_url}/start_offline_web_export" accept-charset="UTF-8" method="post"><input name="utf8" type="hidden" value="&#x2713;" autocomplete="off" />{csrf_input}<button type="submit" class="btn offline_web_export"><i class="icon-export" role="presentation"></i> {export_course}</button></form>"##,
            );
        }
        if fc.can_edit {
            let pid = a.progress_id.map(|id| id.to_string()).unwrap_or_default();
            let _ = write!(
                html,
                r##"<div id="context-modules-publish-menu" data-course-id="{cid}" data-progress-id="{pid}" style="display: inline-block;" data-disabled="{}"></div>"##,
                a.modules_all.is_empty()
            );
        }
        if fc.can_add {
            let add = label(locale, "Add");
            let module = label(locale, "Module");
            let _ = write!(
            html,
            r##"<button class="btn btn-primary add_module_link"><i class="icon-plus" role="presentation"></i><span class="screenreader-only">{add}</span> {module}</button>"##,
            );
        }
        if a.allow_menu_tools {
            let settings = label(locale, "Modules Settings");
            let _ = write!(
            html,
            r##"<div class="inline-block module_index_tools"><a class="al-trigger btn" role="button" aria-haspopup="true" aria-owns="toolbar-1" href="#" data-popup-collision="flip"><i class="icon-more" aria-hidden="true"></i><span class="screenreader-only">{settings}</span></a><ul id="toolbar-1" class="al-options" role="menu" aria-hidden="true" aria-expanded="false">"##,
            );
            let idx_tools = fc
                .menu_tools
                .get("module_index_menu")
                .map(Vec::as_slice)
                .unwrap_or(&[]);
            render_external_tools_menu_items(
                &mut html,
                idx_tools,
                "menu_tray_tool_link",
                "module_index_menu",
                None,
            );
            let idx_modal = fc
                .menu_tools
                .get("module_index_menu_modal")
                .map(Vec::as_slice)
                .unwrap_or(&[]);
            render_external_tools_menu_items(
                &mut html,
                idx_modal,
                "menu_tray_tool_link",
                "module_index_menu_modal",
                None,
            );
            html.push_str("</ul></div>");
        }
        html.push_str("</div>");
        if let Some(dt) = a.last_web_export {
            let _ = write!(
                html,
                r##"<small class="muted">Last Export: <a href="{abs_ctx_url}/offline_web_exports">{}</a></small>"##,
                datetime_string_in(dt, fc.now, fc.user_tz)
            );
        }
        html.push_str("</div></div>\n");
    }

    html.push_str(
        r##"<div id="external-tool-mount-point"></div><div id="direct-share-mount-point"></div><div id="differentiated-modules-mount-point"></div><div id="vdd_tooltip_mount"></div><div class="item-group-container" id="context_modules_sortable_container"><div class="module-selector-container">"##,
    );
    if fc.can_edit {
        if a.feature_teacher_mod_sel {
            let sel = a.show_teacher_only_id.unwrap_or(0);
            let sel0 = if sel == 0 { "selected=selected" } else { "" };
            let _ = write!(
                html,
                r##"<div class="module-selector" id="teacher_module_view_selection"><label for="show_teacher_only_module_id">Teachers View</label><select id="show_teacher_only_module_id" class="module-select" aria-describedby="show_teacher_only_module_id_description"><option value="0" {sel0}>All Modules</option>"##
            );
            for m in a.modules_all {
                let s = if sel == m.id { "selected=selected" } else { "" };
                let _ = write!(
                    html,
                    "<option value=\"{}\" {s}>{}</option>",
                    m.id,
                    html_escape(m.name.as_deref().unwrap_or(""))
                );
            }
            html.push_str(r##"</select><span class="description" id="show_teacher_only_module_id_description">Selected module will be visible to teachers</span></div>"##);
        }
        if a.feature_student_mod_sel && a.modules_all.iter().any(|m| m.workflow_state == "active") {
            let sel = a.show_student_only_id.unwrap_or(0);
            let sel0 = if sel == 0 { "selected=selected" } else { "" };
            let _ = write!(
                html,
                r##"<div class="module-selector" id="student_module_view_selection"><label for="show_student_only_module_id">Students View</label><select id="show_student_only_module_id" class="module-select" aria-describedby="show_student_only_module_id_description"><option value="0" {sel0}>All Modules</option>"##
            );
            for m in a.modules_all.iter().filter(|m| m.workflow_state == "active") {
                let s = if sel == m.id { "selected=selected" } else { "" };
                let _ = write!(
                    html,
                    "<option value=\"{}\" {s}>{}</option>",
                    m.id,
                    html_escape(m.name.as_deref().unwrap_or(""))
                );
            }
            html.push_str(r##"</select><span class="description" id="show_student_only_module_id_description">Selected module will be visible to students</span></div>"##);
        }
    }
    html.push_str("</div>\n");

    html.push_str(r##"<div id="no_context_modules_message" style="display:none;">"##);
    if fc.can_add {
        html.push_str(r##"<div id="modules_homepage_user_create"></div>"##);
    } else {
        let help = keyed(locale, "context_modules.content_next.help.no_modules", "No modules have been defined for this course.");
        let _ = write!(html, "<p>{help}</p>");
    }
    html.push_str("</div>\n");

    let editable_list = if fc.can_add || fc.can_edit {
        "editable"
    } else {
        ""
    };
    let _ = write!(
        html,
        "<div id=\"context_modules\" aria-label=\"{heading}\" class=\"ig-list {editable_list}\">\n"
    );
    for m in a.modules_to_show {
        let items = a
            .items_by_mod
            .get(&m.id)
            .map(Vec::as_slice)
            .unwrap_or(&[]);
        render_context_module_next(&mut html, fc, Some(m), items)?;
    }
    html.push_str("</div>\n</div>\n");

    // Blank templates
    render_context_module_next(&mut html, fc, None, &[])?;
    render_module_item_next(&mut html, fc, None, &[])?;

    // Dialogs for editors/adders
    if fc.can_add || fc.can_edit {
        render_select_content_dialog(&mut html, a);
        render_edit_item_and_prereq_dialogs(&mut html, a);
    }

    // Hidden helper elements
    let prerequisite = label(locale, "Select prerequisite module");
    let select = keyed(locale, "context_modules.content_next.select_module.instructions", "Select Module");
    let _ = write!(
        html,
        r##"<div style="display: none;"><a href="{abs_ctx_url}/modules/progressions" class="progression_list_url">&nbsp;</a><select id="module_list" aria-label="{prerequisite}"><option value="">[ {select} ]</option>"##
    );
    for m in a.modules_all {
        let _ = write!(
            html,
            "<option value=\"{}\" class=\"context_module_option context_module_{}\">{}</option>",
            m.id,
            m.id,
            html_escape(m.name.as_deref().unwrap_or(""))
        );
    }
    html.push_str(&crate::i18n::resolve(
        r##"</select><div id="display_criterion_blank" class="criterion pull-left" style="display: none;"><span class="id" style="display: none;">&nbsp;</span><span class="type" style="display: none;">&nbsp;</span><span class="name">⟦context_modules.content_next.module⟧module⟦/⟧</span><span><a href="#" class="delete_prerequisite_link" title="⟦context_modules.content_next.links.title.remove_prerequisite⟧Remove this prerequisite⟦/⟧">&#215;</a></span></div><div id="completion_criterion_option" class="completion_criterion_option"><span style="padding: 0 4px;"><select class="id assignment_picker" tabindex="0" aria-label="⟦⟧Requirement subject⟦/⟧"></select></span> <span style="padding: 0 4px;"><select class="type assignment_requirement_picker" tabindex="0" aria-label="⟦⟧Requirement⟦/⟧"><option class="any" value="must_view">⟦context_modules.content_next.requirements.must_view⟧view the item⟦/⟧</option><option class="assignment wiki_page" value="must_mark_done">⟦⟧mark as done⟦/⟧</option><option class="wiki_page discussion_topic" value="must_contribute">⟦context_modules.content_next.requirements.must_contribute⟧contribute to the page⟦/⟧</option><option class="assignment quiz graded" value="must_submit">⟦context_modules.content_next.requirements.must_submit⟧submit the assignment⟦/⟧</option><option class="assignment quiz graded" value="min_score">⟦context_modules.content_next.requirements.must_score_at_least⟧score at least⟦/⟧</option></select></span><span class="min_score_box" style="display: none;" tabindex="0"><label class="screenreader-only" for="criterion_min_score">⟦⟧Minimum Score⟦/⟧</label><input id="criterion_min_score" type="text" class="min_score" style="width: 30px; margin-right: 5px;"/><span class="points_possible_parent">/ <span class="points_possible">&nbsp;</span></span></span></div>"##,
        locale,
    ).expect("completion criterion translations"));
    let img_url = |name: &str| -> String {
        let logical = format!("images/{name}");
        crate::page::assets::get()
            .ok()
            .and_then(|a| a.url_for(&logical))
            .unwrap_or_else(|| format!("/{logical}"))
    };
    let img_min_score = img_url("flagged_question_dim.png");
    let img_must_view = img_url("preview_dim.png");
    let img_must_submit = img_url("text_entry_dim.png");
    let img_blank = img_url("blank.png");
    for (kind, image, alt, title) in [
        ("min_score", img_min_score.as_str(), "minimum score", "Students must get at least a %{min_score} on this item before the module is considered complete"),
        ("must_view", &img_must_view, "must view", "Students must view this item before the module is considered complete"),
        ("must_submit", &img_must_submit, "must submit", "Students must submit this assignment before the module is considered complete"),
        ("must_contribute", &img_must_submit, "must contribute", "Students must contribute to this item before the module is considered complete"),
    ] {
        let alt = keyed(locale, &format!("context_modules.content_next.images.alt.{kind}"), alt);
        let title = keyed(locale, &format!("context_modules.content_next.images.title.{kind}"), title)
            .replace("%{min_score}", "{{ min_score }}");
        let _ = write!(html, r#"<img id="criterion_image_{kind}" class="image not_blank" alt="{alt}" title="{title}" src="{image}" />"#);
    }
    let _ = write!(html, r#"<img id="criterion_image_blank" class="image" alt="" src="{img_blank}" /></div>"#);
    let uid_str = fc.me.map(|u| u.to_string()).unwrap_or_default();
    let _ = write!(
        html,
        r##"<div id="current_user_progression_list" class="user_{uid_str}" style="display: none;"><div class="progression progression_blank"><div class="context_module_id">&nbsp;</div><div class="workflow_state">&nbsp;</div><div class="requirements_met">&nbsp;</div><div class="current_position">&nbsp;</div><div class="collapsed">&nbsp;</div></div></div>"##
    );

    Ok(html)
}

fn render_select_content_dialog(html: &mut String, a: &ClassicContentArgs<'_>) {
    let start = html.len();
    render_select_content_dialog_body(html, a);
    if a.fc.horizon_course {
        let dialog = horizon_select_content_dialog(&html[start..]);
        html.truncate(start);
        html.push_str(&dialog);
    }
}

/// `_select_content_dialog`'s `unless @context.horizon_course?` branches: no
/// Discussion option, "Load in a new tab" boxes, Folder row or Indentation.
fn horizon_select_content_dialog(dialog: &str) -> String {
    let mut out = dialog.to_owned();
    if let Some(start) = out.find(r#"<option value="discussion_topic">"#)
        && let Some(end) = out[start..].find("</option>")
    {
        out.replace_range(start..start + end + "</option>".len(), "");
    }
    for id in ["external_url_create_new_tab", "external_tool_create_new_tab"] {
        let label = "</label></td></tr>";
        let head = format!(r#"<tr><td colspan="2"><input type="checkbox" name="new_tab" id="{id}""#);
        if let Some(a) = out.find(&head) && let Some(b) = out[a..].find(label) {
            out.replace_range(a..a + b + label.len(), "");
        }
    }
    if let Some(f) = out.find(r#"/files.text" style="display: none;" class="add_item_url">"#)
        && let Some(a) = out[..f].rfind(r#"<tr><td><a href=""#)
        && let Some(b) = out[a..].find("</select></td></tr>")
    {
        out.replace_range(a..a + b + "</select></td></tr>".len(), "");
    }
    if let Some(a) = out.find(r#"<div class="context_module_content">"#) {
        if let Some(b) = out[a..].find("</select></div>") {
            out.replace_range(a..a + b + "</select></div>".len(), "");
        }
    }
    out
}

fn indent_options(locale: &str, edit: bool) -> String {
    let (prefix, other) = if edit {
        ("context_modules.content_next.indent.n", "Indent %{count} Levels")
    } else {
        ("shared.select_content_dialog.indent_level", "*Indent %{count} levels*")
    };
    let mut html = String::new();
    for (count, (suffix, default)) in [
        ("zero", "Don't Indent"), ("one", "Indent 1 Level"), ("other", other), ("other", other)
    ].into_iter().enumerate() {
        let text = crate::i18n::t(locale, &format!("{prefix}.{suffix}"), default, &[("count", &count.to_string())]);
        let text = if edit { &text } else { text.trim_matches('*') };
        let _ = write!(html, r#"<option value="{count}">{}</option>"#, html_escape(text));
    }
    html
}

fn render_select_content_dialog_body(html: &mut String, a: &ClassicContentArgs<'_>) {
    let locale = a.fc.locale;
    let assignment_item = keyed(locale, "shared.select_content_dialog.assignment_item", "Assignment");
    let quiz_item = keyed(locale, "shared.select_content_dialog.quiz_item", "Quiz");
    let file_item = keyed(locale, "shared.select_content_dialog.file_item", "File");
    let content_page_item = keyed(locale, "shared.select_content_dialog.content_page_item", "Page");
    let discussion_item = keyed(locale, "shared.select_content_dialog.discussion_item", "Discussion");
    let text_header_item = keyed(locale, "shared.select_content_dialog.text_header_item", "Text Header");
    let external_url_item = keyed(locale, "shared.select_content_dialog.external_url_item", "External URL");
    let external_tool_item = keyed(locale, "shared.select_content_dialog.external_tool_item", "External Tool");
    let select_type = keyed(locale, "shared.select_content_dialog.select_item_type_label", "Select the type of content to add.");
    let item = format!(r##"<select style="margin-bottom: 0px" id="add_module_item_select" aria-label="{select_type}"><option value="assignment">{assignment_item}</option><option value="quiz">{quiz_item}</option><option value="attachment">{file_item}</option><option value="wiki_page">{content_page_item}</option><option value="discussion_topic">{discussion_item}</option><option value="context_module_sub_header" class="context_module_content">{text_header_item}</option><option value="external_url" class="context_module_content">{external_url_item}</option><option value="context_external_tool" class="context_module_content">{external_tool_item}</option></select>"##);
    let add_to_module = crate::i18n::t_wrapped(locale, "shared.select_content_dialog.add_to_module", "Add %{item} to *module*", &[], &[r#"<span class="holder_name">\1</span>"#]).replace("%{item}", &item);
    let sub_header_notice = crate::i18n::t_wrapped(locale, "shared.select_content_dialog.sub_header_notice", "Type the text you'd like to add as a *module* sub-header", &[], &[r#"<span class="holder_type">\1</span>"#]);
    let external_url_notice = crate::i18n::t_wrapped(locale, "shared.select_content_dialog.external_url_notice", "Enter a URL and page name to add a link to any website URL to this *module*.", &[], &[r#"<span class="holder_type">\1</span>"#]);
    let external_tool_notice = crate::i18n::t_wrapped(locale, "shared.select_content_dialog.external_tool_notice", "Select a tool from the list below, or enter a URL for an external tool you already know is configured with Basic LTI to add a link to it to this *module*.", &[], &[r#"<span class="holder_type">\1</span>"#]);
    let page_notice = crate::i18n::t_wrapped(locale, "", "Select the page you want to associate with this *module*, or add a new page by selecting \"Create Page\".", &[], &[r#"<span class="holder_type">\1</span>"#]);
    let files_notice = crate::i18n::t_wrapped(locale, "", "Select the files you want to associate with this *module*, or add files by selecting \"Create File(s)\".", &[], &[r#"<span class="holder_type">\1</span>"#]);
    let create_quiz_notice = crate::i18n::t_wrapped(locale, "shared.select_content_dialog.create_quiz_notice", "Select the quiz you want to associate with this *module*, or add a new one by selecting \"Create Quiz\".", &[], &[r#"<span class="holder_type">\1</span>"#]);
    let create_assignment_notice = crate::i18n::t_wrapped(locale, "shared.select_content_dialog.create_assignment_notice", "Select the assignment you want to associate with this *module*, or add an assignment by selecting \"Create Assignment\".", &[], &[r#"<span class="holder_type">\1</span>"#]);
    let create_topic_notice = crate::i18n::t_wrapped(locale, "shared.select_content_dialog.create_topic_notice", "Select the topic you want to associate with this *module*, or add a topic by selecting \"Create Topic\".", &[], &[r#"<span class="holder_type">\1</span>"#]);
    let page_label = label(locale, "Select the page you want to associate, or add a new page by selecting \"Create Page\".");
    let quiz_select_label_create = keyed(locale, "shared.select_content_dialog.quiz_select_label_create", "Select the quiz you want to associate, or add a new one by selecting \"Create Quiz\".");
    let assignment_item_select_label_create = keyed(locale, "shared.select_content_dialog.assignment_item_select_label_create", "Select the assignment you want to associate, or add an assignment by selecting \"Create Assignment\".");
    let discussion_topic_select_label_create = keyed(locale, "shared.select_content_dialog.discussion_topic_select_label_create", "Select the topic you want to associate, or add a topic by selecting \"Create Topic\".");
    let create_page_option = keyed(locale, "shared.select_content_dialog.create_page_option", "[ Create Page ]");
    let create_quiz_option = keyed(locale, "shared.select_content_dialog.create_quiz_option", "[ Create Quiz ]");
    let create_assignment_option = keyed(locale, "shared.select_content_dialog.create_assignment_option", "[ Create Assignment ]");
    let create_topic_option = keyed(locale, "shared.select_content_dialog.create_topic_option", "[ Create Topic ]");
    let domain_notice = keyed(locale, "shared.select_content_dialog.domain_match_notice", "to use this tool the domain must match %{domain}").replace("%{domain}", r#"<span class="domain">&nbsp;</span>"#);
    let new_tab = keyed(locale, "shared.select_content_dialog.new_tab", "Load in a new tab");
    let loading = keyed(locale, "shared.select_content_dialog.loading", "Loading...");
    let assignments = keyed(locale, "shared.select_content_dialog.options.assignments", "Assignments");
    let classic_quiz_identifier = keyed(locale, "shared.select_content_dialog.classic_quiz_identifier", "(classic)");
    let nq = label(locale, "New Quizzes");
    let nq_description = label(locale, "Improved interface with ongoing updates");
    let classic = label(locale, "Classic Quizzes");
    let classic_description = label(locale, "The original quizzes interface");
    let header = html_escape(&crate::i18n::before_label(locale, &crate::i18n::t(locale, "shared.select_content_dialog.labels.header", "Header", &[])));
    let url = html_escape(&crate::i18n::before_label(locale, &crate::i18n::t(locale, "shared.select_content_dialog.labels.url", "URL", &[])));
    let wiki_page_name = html_escape(&crate::i18n::before_label(locale, &crate::i18n::t(locale, "shared.select_content_dialog.labels.wiki_page_name", "Page Name", &[])));
    let page_name = html_escape(&crate::i18n::before_label(locale, &crate::i18n::t(locale, "shared.select_content_dialog.labels.page_name", "Page Name", &[])));
    let files = html_escape(&crate::i18n::before_label(locale, &crate::i18n::t(locale, "shared.select_content_dialog.labels.files", "Files", &[])));
    let folder = html_escape(&crate::i18n::before_label(locale, &crate::i18n::t(locale, "shared.select_content_dialog.labels.folder", "Folder", &[])));
    let quiz_engine = html_escape(&crate::i18n::before_label(locale, &crate::i18n::t(locale, "shared.select_content_dialog.labels.quiz_engine", "Quiz Engine", &[])));
    let quiz_name = html_escape(&crate::i18n::before_label(locale, &crate::i18n::t(locale, "shared.select_content_dialog.labels.quiz_name", "Quiz Name", &[])));
    let quiz_type = html_escape(&crate::i18n::before_label(locale, &crate::i18n::t(locale, "shared.select_content_dialog.labels.quiz_type", "Quiz Type", &[])));
    let anonymous_submission = html_escape(&crate::i18n::before_label(locale, &crate::i18n::t(locale, "shared.select_content_dialog.labels.anonymous_submission", "Anonymous Submission", &[])));
    let quiz_group = html_escape(&crate::i18n::before_label(locale, &crate::i18n::t(locale, "shared.select_content_dialog.labels.quiz_group", "Group", &[])));
    let wiki_page_namem = html_escape(&crate::i18n::before_label(locale, &crate::i18n::t(locale, "shared.select_content_dialog.labels.wiki_page_namem", "Assignment Name", &[])));
    let assignment_name = html_escape(&crate::i18n::before_label(locale, &crate::i18n::t(locale, "shared.select_content_dialog.labels.assignment_name", "Assignment Name", &[])));
    let topic_name = html_escape(&crate::i18n::before_label(locale, &crate::i18n::t(locale, "shared.select_content_dialog.labels.topic_name", "Topic Name", &[])));
    let indentation = html_escape(&crate::i18n::before_label(locale, &crate::i18n::t(locale, "shared.select_content_dialog.labels.indentation", "Indentation", &[])));
    let indent_options = indent_options(locale, false);
    let cancel = keyed(locale, "buttons.cancel", "Cancel");
    let add_item = keyed(locale, "buttons.add_item", "Add Item");
    let abs_ctx_url = a.fc.abs_ctx_url;
    let origin = a.origin;
    let checked_nt = if a.default_new_tab { "checked" } else { "" };
    let _ = write!(
        html,
        r##"<div id="select_context_content_dialog" style="display: none;"><div style="margin-bottom: 5px; "><a href="{abs_ctx_url}/external_tools/%7B%7B%20id%20%7D%7D/resource_selection" id="select_content_resource_selection_url" style="display: none;">&nbsp;</a>{add_to_module}</div>"##
    );
    let _ = write!(html, r##"<div id="context_module_sub_headers_select" class="module_item_option"><div style="font-size: 0.8em;">{sub_header_notice}</div><table><tr><td><label for="sub_header_title">{header}</label></td><td><input type="text" name="title" id="sub_header_title" style="width: 200px;"/></td></tr></table></div>"##);
    let _ = write!(
        html,
        r##"<div id="external_urls_select" class="module_item_option"><div style="font-size: 0.8em;"><i class="icon-link"></i>{external_url_notice}</div><table><tr><td><label for="content_tag_create_url">{url}</label></td><td><input type="text" name="url" id="content_tag_create_url" style="width: 200px;"/><div id="content_tag_services"></div></td></tr><tr class='select_item_name'><td><label for="content_tag_create_title">{page_name}</label></td><td><input type="text" name="title" id="content_tag_create_title" style="width: 120px;"/></td></tr><tr><td colspan="2"><input type="checkbox" name="new_tab" id="external_url_create_new_tab" {checked_nt} /><label for="external_url_create_new_tab">{new_tab}</label></td></tr></table></div>"##
    );
    let _ = write!(
        html,
        r##"<div id="context_external_tools_select" class="module_item_option"><div style="font-size: 0.8em;" role="alert"><i class="icon-link"></i>{external_tool_notice}</div><a href="/api/v1{abs_ctx_url}/lti_apps/launch_definitions?per_page=100&amp;placements%5B%5D=link_selection&amp;placements%5B%5D=resource_selection" class="external_tools_url" style="display: none;">&nbsp;</a><input type="hidden" name="custom_params" id="external_tool_create_custom_params" /><input type="hidden" name="assignment_id" id="external_tool_create_assignment_id" /><input type="hidden" name="iframe_width" id="external_tool_create_iframe_width"/><input type="hidden" name="iframe_height" id="external_tool_create_iframe_height"/><input type="hidden" name="line_item" id="external_tool_create_line_item"/><input type="hidden" name="description" id="external_tool_create_description"/><input type="hidden" name="available" id="external_tool_create_available"/><input type="hidden" name="submission" id="external_tool_create_submission"/><input type="hidden" id="external_tool_create_preserve_existing_assignment_name" /><table><tr><td colspan="2"><ul class="tools" style="max-height: 250px; overflow: auto;"><li class="message" style="margin: 10px 0;">{loading}</li><li class="tool" style="display: none;"><a href="#" class="name"></a><div class="description"></div></li></ul></td></tr><tr><td><label for="external_tool_create_url">{url}</label></td><td><input type="text" name="url" id="external_tool_create_url" style="width: 200px;"/><div class="domain_message" style="font-size: 0.8em; display: none;">{domain_notice}</div></td></tr><tr class='select_item_name'><td><label for="external_tool_create_title">{page_name}</label></td><td><input type="text" name="title" id="external_tool_create_title" style="width: 120px;"/></td></tr><tr><td colspan="2"><input type="checkbox" name="new_tab" id="external_tool_create_new_tab" {checked_nt} /><label for="external_tool_create_new_tab">{new_tab}</label></td></tr></table></div>"##
    );
    let _ = write!(html, r##"<div id="wiki_pages_select" class="module_item_option"><div style="font-size: 0.8em;"><i class="icon-document"></i>{page_notice}</div><div style="margin-top: 5px;"><select class="module_item_select mathjax_ignore" aria-label="{page_label}" multiple><option value="new">{create_page_option}</option>"##);
    for (id, title) in a.wiki_pages {
        let _ = write!(html, "<option value=\"{id}\">{}</option>", html_escape(title));
    }
    let _ = write!(
        html,
        r##"</select></div><div class="new" style="margin-top: 5px;">{wiki_page_name}<input type="text" name="wiki_page[title]" class="item_title" aria-label="{page_name}"/><a href="{origin}/api/v1{abs_ctx_url}/pages" style="display: none;" class="add_item_url">&nbsp;</a></div></div>"##
    );
    let _ = write!(
        html,
        r##"<div id="attachments_select" class="module_item_option"><div style="font-size: 0.8em;" id="file_select_label"><i class="icon-paperclip" aria-hidden="true"></i>{files_notice}</div><div style="margin-top: 5px;"><div id="module_item_select_file"></div></div><div class="new" style="margin-top: 5px;"><table><tr><td>{files}</td><td style="width:100%;"><div id="module_attachment_upload_form"></div><div id="module_attachment_upload_progress" style="display: none"></div></td></tr><tr><td><a href="{abs_ctx_url}/files.text" style="display: none;" class="add_item_url">&nbsp;</a>{folder}</td><td><select name="attachment[folder_id]" id="attachment_folder_id">"##
    );
    let mut sub_by_parent: HashMap<i64, Vec<&(i64, String, Option<i64>)>> = HashMap::new();
    for f in a.folders {
        if let Some(pid) = f.2 {
            sub_by_parent.entry(pid).or_default().push(f);
        }
    }
    for f in a.folders.iter().filter(|f| f.2.is_none()) {
        let _ = write!(html, "<option value=\"{}\">{}</option>", f.0, html_escape(&f.1));
        if let Some(children) = sub_by_parent.get(&f.0) {
            for ch in children {
                let _ = write!(
                    html,
                    "<option value=\"{}\">&nbsp;&nbsp;&nbsp;- {}</option>",
                    ch.0,
                    html_escape(&ch.1)
                );
            }
        }
    }
    html.push_str("</select></td></tr></table></div></div>");

    let _ = write!(html, r##"<div id="quizs_select" class="module_item_option"><div style="font-size: 0.8em;"><i class="icon-quiz"></i>{create_quiz_notice}</div><div style="margin-top: 5px;"><select class="module_item_select mathjax_ignore" aria-label="{quiz_select_label_create}" multiple>"##);
    if a.can_add_assignments {
        let _ = write!(html, r##"<option value="new">{create_quiz_option}</option>"##);
    }
    for (id, title, qtype) in a.quizzes {
        let lbl = if a.quizzes_has_both && *qtype == "quiz" {
            format!("{title} {classic_quiz_identifier}")
        } else {
            title.clone()
        };
        let _ = write!(
            html,
            "<option value=\"{qtype}_{id}\">{}</option>",
            html_escape(&lbl)
        );
    }
    let _ = write!(html, r##"</select></div><div class="new" style="margin-top: 5px;"><input type="hidden" name="quiz[quiz_type]" value="assignment" /><table>"##);
    if a.new_quizzes_enabled && !a.new_quizzes_by_default {
        let row_style = if a.newquizzes_engine_selected.is_some() {
            "display: none;"
        } else {
            ""
        };
        let checked_nq = if a.newquizzes_engine_selected == Some("false") {
            ""
        } else {
            " checked=\"checked\""
        };
        let _ = write!(
            html,
            "<tr style=\"{row_style}\"><td>{quiz_engine}</td><td>\
             <div class=\"ic-Radio\"><input type=\"radio\" name=\"quiz_engine_selection\" id=\"new_quizzes_radio\" value=\"assignment\"{checked_nq} />\
             <label for=\"new_quizzes_radio\" class=\"ic-Label\">{nq}</label>\
             <div class=\"radio-description\">{nq_description}</div></div>\
             <div class=\"ic-Radio\"><input type=\"radio\" name=\"quiz_engine_selection\" id=\"classic_quizzes_radio\" value=\"quiz\" />\
             <label for=\"classic_quizzes_radio\" class=\"ic-Label\">{classic}</label>\
             <div class=\"radio-description\">{classic_description}</div></div></td></tr>"
        );
    }
    let _ = write!(html, r##"<tr><td>{quiz_name}</td><td><input type="text" name="quiz[title]" class="item_title" aria-label="{quiz_name}"/></td></tr>"##);
    if a.new_quizzes_enabled {
        let _ = write!(html, r##"<tr id="quiz_type_selector_row" style="display: none;"><td style="vertical-align: top; text-align: left;">{quiz_type}</td><td><div id="quiz_type_selector_mount_point"></div></td></tr><tr id="anonymous_submission_selector_row" style="display: none;"><td style="vertical-align: top; text-align: left; width: 80px;">{anonymous_submission}</td><td><div id="anonymous_submission_selector_mount_point"></div></td></tr>"##);
    }
    let _ = write!(html, r##"<tr><td>{quiz_group}</td><td><select name="quiz[assignment_group_id]" aria-label="{quiz_group}">"##);
    if a.asg_groups.is_empty() {
        let _ = write!(html, r##"<option value="">{assignments}</option>"##);
    } else {
        for (gid, gname) in a.asg_groups {
            let _ = write!(html, "<option value=\"{gid}\">{}</option>", html_escape(gname));
        }
    }
    let _ = write!(
        html,
        r##"</select></td></tr></table><a href="{abs_ctx_url}/quizzes" style="display: none;" class="add_item_url">&nbsp;</a><a href="{abs_ctx_url}/assignments" style="display: none;" class="add_item_url">&nbsp;</a></div></div>"##
    );

    let mut asgs_by_group: HashMap<i64, Vec<&(i64, String, i64)>> = HashMap::new();
    for asg in a.asgs {
        asgs_by_group.entry(asg.2).or_default().push(asg);
    }
    let _ = write!(html, r##"<div id="assignments_select" class="module_item_option"><div style="font-size: 0.8em;"><i class="icon-assignment"></i>{create_assignment_notice}</div><div style="margin-top: 5px;"><select class="module_item_select mathjax_ignore" aria-label="{assignment_item_select_label_create}" multiple>"##);
    if a.can_add_assignments {
        let _ = write!(html, r##"<option value="new">{create_assignment_option}</option>"##);
    }
    for (gid, gname) in a.asg_groups {
        let _ = write!(html, "<optgroup label=\"{}\">", html_escape(gname));
        if let Some(list) = asgs_by_group.get(gid) {
            for (aid, atitle, _) in list.iter().take(500) {
                let _ = write!(html, "<option value=\"{aid}\">{}</option>", html_escape(atitle));
            }
        }
        html.push_str("</optgroup>");
    }
    let _ = write!(
        html,
        r##"</select></div><div class="new" style="margin-top: 5px;">{wiki_page_namem}<input type="text" name="assignment[title]" class="item_title" style="margin-bottom: 5px;" aria-label="{assignment_name}"/><a href="{abs_ctx_url}/assignments" style="display: none;" class="add_item_url">&nbsp;</a></div></div>"##
    );

    let _ = write!(html, r##"<div id="discussion_topics_select" class="module_item_option"><div style="font-size: 0.8em;"><i class="icon-discussion"></i>{create_topic_notice}</div><div style="margin-top: 5px;"><select class="module_item_select mathjax_ignore" aria-label="{discussion_topic_select_label_create}" multiple><option value="new">{create_topic_option}</option>"##);
    for (did, dtitle) in a.discussions {
        let _ = write!(html, "<option value=\"{did}\">{}</option>", html_escape(dtitle));
    }
    let _ = write!(
        html,
        r##"</select></div><div class="new" style="margin-top: 5px;">{topic_name}<input type="text" name="title" class="item_title" aria-label="{topic_name}" /><input type="hidden" name="published" value="false"/><a href="/api/v1{abs_ctx_url}/discussion_topics" style="display: none;" class="add_item_url">&nbsp;</a></div></div>"##
    );
    let _ = write!(html, r##"<div class="context_module_content">{indentation}<select name="content_tag[indent]" id="content_tag_indent" aria-label="{indentation}">{indent_options}</select></div><div class="button-container"><button type="button" class="cancel_button btn">{cancel}</button><button type="button" class="add_item_button btn btn-primary">{add_item}</button></div></div>"##);
}

/// `_content_next`'s `#estimated_duration_edit` row for horizon courses.
const HORIZON_DURATION_ROW: &str = r##"<tr id="estimated_duration_edit"><td colspan="2"><label for="content_tag_estimated_duration">Time to Complete:</label><span><input min="0" style="width: 40px;" id="estimated_minutes" type="number" name="content_tag[estimated_duration_minutes]" />Minutes<button class="Button Button--icon-action-danger" onClick="resetMinutes(event)" title="Reset duration minutes" aria-label="Reset duration minutes" type="button"><i class="icon-trouble"></i></button></span><script>
              function resetMinutes(event) {
                if (event != null) {
                  event.preventDefault()
                }
                document.getElementById('estimated_minutes').value = 0
              }
            </script></td></tr>"##;

fn render_edit_item_and_prereq_dialogs(html: &mut String, a: &ClassicContentArgs<'_>) {
    let locale = a.fc.locale;
    let indent_options = indent_options(locale, true);
    let title = html_escape(&crate::i18n::before_label(locale, &crate::i18n::t(locale, "context_modules.content_next.labels.title", "Title", &[])));
    let url = html_escape(&crate::i18n::before_label(locale, &crate::i18n::t(locale, "context_modules.content_next.labels.url", "URL", &[])));
    let indent = html_escape(&crate::i18n::before_label(locale, &crate::i18n::t(locale, "context_modules.content_next.labels.indent", "Indent", &[])));
    let new_tab = keyed(locale, "context_modules.content_next.labels.new_tab", "Load in a new tab");
    let another_module = keyed(locale, "context_modules.content_next.prerequisites.another_module", "Another Module");
    let select_prerequisite = keyed(locale, "context_modules.content_next.select_prerequisite", "Select the type of prerequisite. Students cannot see a module until all prerequisites are satisfied.");
    let type_label = label(locale, "Select type of prerequisite");
    let module_label = label(locale, "Select prerequite module");
    let cancel = keyed(locale, "buttons.cancel", "Cancel");
    let update = keyed(locale, "buttons.update", "Update");
    let add_prerequisite = keyed(locale, "context_modules.content_next.headings.add_prerequisite", "Add Prerequisite to %{name}").replace("%{name}", r#"<span class="name">&nbsp;</span>"#);
    let module_details = keyed(locale, "context_modules.content_next.module_details", "Modules are shown in sequential order, so only modules that are above %{name} can be set as prerequisites.").replace("%{name}", r#"<span class="name">&nbsp;</span>"#);
    let csrf_input = if a.include_csrf {
        format!(
            r##"<input type="hidden" name="authenticity_token" value="{}" autocomplete="off" />"##,
            html_escape(a.csrf_token)
        )
    } else {
        String::new()
    };
    let indent_or_duration = if a.fc.horizon_course {
        HORIZON_DURATION_ROW
    } else {
        &format!(r##"<tr><td><label for="content_tag_indent_select">{indent}</label></td><td><select name="content_tag[indent]" id="content_tag_indent_select">{indent_options}</select></td></tr>"##)
    };
    let _ = write!(
        html,
        r##"<div id="edit_item_dialog" style="display: none;"><form id="edit_item_form" style="margin: 20px 10px;" action="" accept-charset="UTF-8" method="post"><input name="utf8" type="hidden" value="&#x2713;" autocomplete="off" /><input type="hidden" name="_method" value="put" autocomplete="off" />{csrf_input}<p tabindex="0"> </p><table class="formtable"><tr><td><label for="content_tag_title">{title}</label></td><td><input style="width: 200px;" type="text" name="content_tag[title]" id="content_tag_title" /></td></tr><tr class="external external_url"><td><label for="content_tag_url">{url}</label></td><td><input style="width: 200px;" type="text" name="content_tag[url]" id="content_tag_url" /></td></tr>{indent_or_duration}<tr class="external"><td colspan="2"><input name="content_tag[new_tab]" type="hidden" value="0" autocomplete="off" /><input type="checkbox" value="1" name="content_tag[new_tab]" id="content_tag_new_tab" /><label for="content_tag_new_tab">{new_tab}</label></td></tr><tr><td colspan="2"><div class="button-container"><button type="button" class="btn cancel_button">{cancel}</button><button type="submit" class="btn btn-primary">{update}</button></div></td></tr></table></form><form><table></table></form></div><div id="add_prerequisite_dialog" style="display: none;"><h3>{add_prerequisite}</h3><p style="display: none;">{select_prerequisite}<div><label class="screenreader-only" for="prerequisite_type_select">{type_label}</label><select id="prerequisite_type_select" class="type" style="display: none;"><option value="module">{another_module}</option></select></div></p><p class="module_details">{module_details}<div><label class="screenreader-only" for="prerequisite_module_select">{module_label}</label><select id="prerequisite_module_select" class="module_id"></select></div></p></div>"##
    );
}
