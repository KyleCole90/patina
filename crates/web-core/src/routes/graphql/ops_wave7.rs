//! The part of `routes::graphql::ops_wave7` other areas use; the rest is in
//! rust/crates/web-graphql/src/routes/graphql/ops_wave7.rs.

use std::fmt::Write as _;
use canvas_db::graphql_discussions as gdisc;
use canvas_db::graphql_wave7 as gw7;
use chrono::NaiveDateTime;
use serde_json::Value;

pub fn push_yaml_opt_str(out: &mut String, indent: &str, key: &str, val: Option<&str>) {
    match val {
        None => {
            let _ = writeln!(out, "{indent}{key}: ");
        }
        Some(s) => out.push_str(&yaml_keyed_str(indent, key, s)),
    }
}

/// `key: s` as Psych writes it in a block mapping at `indent` (two spaces
/// a level), a long plain value folded at libyaml's width.
pub fn yaml_keyed_str(indent: &str, key: &str, s: &str) -> String {
    use canvas_core::yaml::Value;
    let depth = indent.len() / 2;
    let mut v = Value::Hash(vec![(Value::Str(key.to_string()), Value::Str(s.to_string()))]);
    for _ in 0..depth {
        v = Value::Hash(vec![(Value::Str("p".to_string()), v)]);
    }
    canvas_core::yaml::encode(&v).split_inclusive('\n').skip(1 + depth).collect()
}

pub fn push_yaml_opt_i64(out: &mut String, indent: &str, key: &str, val: Option<i64>) {
    match val {
        None => {
            let _ = writeln!(out, "{indent}{key}: ");
        }
        Some(n) => {
            let _ = writeln!(out, "{indent}{key}: {n}");
        }
    }
}

pub fn push_yaml_opt_i32(out: &mut String, indent: &str, key: &str, val: Option<i32>) {
    match val {
        None => {
            let _ = writeln!(out, "{indent}{key}: ");
        }
        Some(n) => {
            let _ = writeln!(out, "{indent}{key}: {n}");
        }
    }
}

/// How a stream item's times are written: plain (`2026-01-01 00:00:00.000000 Z`),
/// or as Psych dumps a record Rails reloaded: each an
/// `ActiveSupport::TimeWithZone` whose `utc` and `time` are separate objects,
/// all sharing one anchored `Etc/UTC` zone; or, for a record just created
/// in a non-UTC `Time.zone`, as the save left them: `created_at` and
/// `updated_at` share one anchored `utc`, each `time` is the local wall clock.
#[derive(Clone, Copy)]
pub enum StreamTimes<'a> {
    Plain,
    Loaded,
    DelayedPost,
    /// An assignment saved its linked topic and touched different fields
    /// before serialization. Timestamps use the loaded record's zone.
    Assignment { edited: bool },
    Accessibility(&'a crate::routes::calendar::tz::CalTz),
    Fresh(&'a crate::routes::calendar::tz::CalTz),
    /// `StreamItem#regenerate!`: like `Fresh`, but the topic is reloaded, so
    /// `created_at` and `updated_at` are never one shared Time.
    Regenerated(&'a crate::routes::calendar::tz::CalTz),
}

pub struct TimeWriter<'a> {
    pub style: StreamTimes<'a>,
    pub zone_written: bool,
    /// `created_at`, when the save set `updated_at` to the same object
    pub shared_stamp: Option<NaiveDateTime>,
    pub anchors: u32,
    pub zone_anchor: u32,
    pub stamp_anchor: u32,
}

impl TimeWriter<'_> {
    pub fn push(&mut self, out: &mut String, indent: &str, key: &str, val: Option<NaiveDateTime>) {
        let Some(dt) = val else {
            let _ = writeln!(out, "{indent}{key}: ");
            return;
        };
        if let StreamTimes::Fresh(zone) | StreamTimes::Accessibility(zone) | StreamTimes::Regenerated(zone) = self.style {
            let utc = dt.format("%Y-%m-%d %H:%M:%S%.9f Z");
            let _ = writeln!(out, "{indent}{key}: !ruby/object:ActiveSupport::TimeWithZone");
            match (indent, key, self.shared_stamp) {
                ("", "created_at", Some(_)) => {
                    self.anchors += 1;
                    self.stamp_anchor = self.anchors;
                    let _ = writeln!(out, "{indent}  utc: &{} {utc}", self.anchors);
                }
                ("", "updated_at", Some(_)) => {
                    let _ = writeln!(out, "{indent}  utc: *{}", self.stamp_anchor);
                }
                _ => {
                    let _ = writeln!(out, "{indent}  utc: {utc}");
                }
            }
            if self.zone_written {
                let _ = writeln!(out, "{indent}  zone: *{}", self.zone_anchor);
            } else {
                self.zone_written = true;
                self.anchors += 1;
                self.zone_anchor = self.anchors;
                let _ = writeln!(out, "{indent}  zone: &{} !ruby/object:ActiveSupport::TimeZone", self.anchors);
                let _ = writeln!(out, "{indent}    name: {}", zone.iana);
            }
            let _ = writeln!(out, "{indent}  time: {}", zone.utc_to_local(dt).format("%Y-%m-%d %H:%M:%S%.9f Z"));
            return;
        }
        if matches!(self.style, StreamTimes::Plain) {
            let _ = writeln!(out, "{indent}{key}: {} Z", dt.format("%Y-%m-%d %H:%M:%S%.6f"));
            return;
        }
        let t = dt.format("%Y-%m-%d %H:%M:%S%.9f Z");
        let _ = writeln!(out, "{indent}{key}: !ruby/object:ActiveSupport::TimeWithZone");
        let _ = writeln!(out, "{indent}  utc: {t}");
        if self.zone_written {
            let _ = writeln!(out, "{indent}  zone: *1");
        } else {
            self.zone_written = true;
            let _ = writeln!(out, "{indent}  zone: &1 !ruby/object:ActiveSupport::TimeZone");
            let _ = writeln!(out, "{indent}    name: Etc/UTC");
        }
        let _ = writeln!(out, "{indent}  time: {t}");
    }
}

pub fn truncate_4k_bytes(s: &str) -> &str {
    if s.len() <= 4096 {
        return s;
    }
    let mut end = 4096;
    while end > 0 && !s.is_char_boundary(end) {
        end -= 1;
    }
    &s[..end]
}

pub fn build_topic_stream_item_yaml_ext(
    topic: &gdisc::DiscussionTopicFullRow,
    extra: &gw7::StreamTopicExtraRow,
    total_root_entries: i64,
    entries: &[gw7::StreamEntryRow],
    context_short_name: &str,
    user_ids_can_see: Option<&[i64]>,
    attachment: Option<(i64, Option<&str>)>,
    times: StreamTimes<'_>,
) -> String {
    build_topic_stream_item_yaml_keyed(
        topic,
        extra,
        total_root_entries,
        entries,
        context_short_name,
        user_ids_can_see,
        attachment,
        times,
        None,
    )
}

/// A REST save leads with the attributes the controller and callbacks
/// have already touched. The remaining keys follow database column order.
#[allow(clippy::too_many_arguments)]
pub fn build_topic_stream_item_yaml_keyed(
    topic: &gdisc::DiscussionTopicFullRow,
    extra: &gw7::StreamTopicExtraRow,
    total_root_entries: i64,
    entries: &[gw7::StreamEntryRow],
    context_short_name: &str,
    user_ids_can_see: Option<&[i64]>,
    attachment: Option<(i64, Option<&str>)>,
    times: StreamTimes<'_>,
    update: Option<&crate::api::Params>,
) -> String {
    // An assignment save touches these before serializing its topic.
    const ASSIGNMENT: &[&str] = &[
        "assignment_id", "message", "title", "updated_at", "workflow_state",
        "reply_to_entry_required_count", "context_type", "context_code", "discussion_type",
        "old_assignment_id", "lock_at", "delayed_post_at", "unlock_at", "edited_at",
    ];
    let leading = match (times, update) {
        (StreamTimes::DelayedPost, _) => vec![
            "last_reply_at", "posted_at", "workflow_state", "context_code", "discussion_type",
            "message", "title", "assignment_id", "lock_at", "delayed_post_at", "unlock_at", "context_type",
        ],
        (StreamTimes::Accessibility(_), _) => vec![
            "message", "workflow_state", "reply_to_entry_required_count", "context_type", "title",
            "context_code", "discussion_type", "assignment_id", "old_assignment_id", "lock_at",
            "delayed_post_at", "unlock_at", "edited_at",
        ],
        (StreamTimes::Assignment { edited: true }, _) => ASSIGNMENT.to_vec(),
        (StreamTimes::Assignment { edited: false }, _) => ASSIGNMENT[..6].to_vec(),
        (_, Some(params)) if !topic.is_announcement() && topic.assignment_id.is_some()
            && params.boolean("published") && !params.has("message") && !params.has("title") => {
            vec!["context_id", "unlock_at", "delayed_post_at", "lock_at", "workflow_state",
                 "last_reply_at", "posted_at", "reply_to_entry_required_count"]
        }
        (_, Some(params)) => update_leading(topic.is_announcement(), params),
        _ => Vec::new(),
    };
    topic_stream_yaml_ordered(topic, extra, total_root_entries, entries, context_short_name,
        user_ids_can_see, attachment, times, &leading)
}

/// The attributes a REST topic update touches before its save, in the
/// order `attributes` lists them.
pub fn update_leading(announcement: bool, params: &crate::api::Params) -> Vec<&'static str> {
    let changed_sections = params.has("specific_sections");
    let changed_lock = announcement && params.has("lock_at");
    let activated = announcement
        && !params.has("title")
        && !params.has("message")
        && (params.has("delayed_post_at") || params.has("unlock_at"));
    let mut lead = vec!["context_id"];
    if changed_sections {
        lead.push("is_section_specific");
    }
    if announcement {
        lead.push("editor_id");
    }
    if changed_lock {
        lead.push("lock_at");
    }
    lead.push("unlock_at");
    if announcement {
        lead.push("delayed_post_at");
    }
    if activated {
        lead.extend(["workflow_state", "locked"]);
    }
    if !changed_lock {
        lead.push("lock_at");
    }
    if activated {
        lead.push("reply_to_entry_required_count");
    }
    if announcement && !activated {
        if changed_lock {
            lead.extend(["workflow_state", "locked"]);
        }
        if params.has("title") {
            lead.push("title");
        }
        if params.has("message") {
            lead.push("message");
        }
        if !changed_lock {
            lead.push("workflow_state");
        }
        lead.extend(["reply_to_entry_required_count", "context_code", "discussion_type", "message",
            "assignment_id", "edited_at", "context_type", "title", "id"]);
    }
    // a key listed twice keeps its first position
    let mut seen = std::collections::HashSet::new();
    lead.retain(|k| seen.insert(*k));
    lead
}

/// Active Record emits attributes accessed before the save first, then
/// the remaining columns in schema order. Order before rendering so
/// Psych's shared Time.zone anchor is attached to the first time value.
#[allow(clippy::too_many_arguments)]
pub fn topic_stream_yaml_ordered(
    topic: &gdisc::DiscussionTopicFullRow,
    extra: &gw7::StreamTopicExtraRow,
    total_root_entries: i64,
    entries: &[gw7::StreamEntryRow],
    context_short_name: &str,
    user_ids_can_see: Option<&[i64]>,
    attachment: Option<(i64, Option<&str>)>,
    times: StreamTimes<'_>,
    leading: &[&str],
) -> String {
    let shared_stamp = Some(topic.created_at)
        .filter(|c| *c == topic.updated_at && leading.is_empty() && !matches!(times, StreamTimes::Regenerated(_)));
    let mut tw = TimeWriter { style: times, zone_written: false, shared_stamp, anchors: 0, zone_anchor: 0, stamp_anchor: 0 };
    let mut out = String::with_capacity(2048);
    out.push_str("---\n");
    enum Field<'a> {
        Text(Option<&'a str>),
        Number(Option<i64>),
        Flag(bool),
        Time(Option<NaiveDateTime>),
    }
    use Field::*;
    let kind = if topic.is_announcement() { "Announcement" } else { "DiscussionTopic" };
    let mut fields = [
        ("id", Number(Some(topic.id))),
        ("title", Text(topic.title.as_deref())),
        ("message", Text(topic.message.as_deref())),
        ("context_id", Number(Some(topic.context_id))),
        ("context_type", Text(Some(&topic.context_type))),
        ("type", Text(Some(kind))),
        ("user_id", Number(topic.user_id)),
        ("workflow_state", Text(Some(&topic.workflow_state))),
        ("last_reply_at", Time(topic.last_reply_at)),
        ("created_at", Time(Some(topic.created_at))),
        ("updated_at", Time(Some(topic.updated_at))),
        ("delayed_post_at", Time(topic.delayed_post_at)),
        ("posted_at", Time(topic.posted_at)),
        ("assignment_id", Number(topic.assignment_id)),
        ("attachment_id", Number(topic.attachment_id)),
        ("deleted_at", Time(topic.deleted_at)),
        ("root_topic_id", Number(topic.root_topic_id)),
        ("could_be_locked", Flag(topic.could_be_locked)),
        ("cloned_item_id", Number(topic.cloned_item_id)),
        ("context_code", Text(extra.context_code.as_deref())),
        ("position", Number(extra.position.map(i64::from))),
        ("migration_id", Text(extra.migration_id.as_deref())),
        ("old_assignment_id", Number(extra.old_assignment_id)),
        ("subtopics_refreshed_at", Time(extra.subtopics_refreshed_at)),
        ("last_assignment_id", Number(extra.last_assignment_id)),
        ("external_feed_id", Number(extra.external_feed_id)),
        ("editor_id", Number(topic.editor_id)),
        ("podcast_enabled", Flag(topic.podcast_enabled)),
        ("podcast_has_student_posts", Flag(topic.podcast_has_student_posts)),
        ("require_initial_post", Flag(topic.require_initial_post)),
        ("discussion_type", Text(topic.discussion_type.as_deref())),
        ("lock_at", Time(topic.lock_at)),
        ("pinned", Flag(topic.pinned)),
        ("locked", Flag(topic.locked)),
        ("group_category_id", Number(topic.group_category_id)),
        ("allow_rating", Flag(topic.allow_rating)),
        ("only_graders_can_rate", Flag(topic.only_graders_can_rate)),
        ("sort_by_rating", Flag(topic.sort_by_rating)),
        ("todo_date", Time(topic.todo_date)),
        ("is_section_specific", Flag(topic.is_section_specific)),
        ("root_account_id", Number(Some(topic.root_account_id))),
        ("anonymous_state", Text(topic.anonymous_state.as_deref())),
        ("is_anonymous_author", Flag(topic.is_anonymous_author)),
        ("reply_to_entry_required_count", Number(Some(i64::from(topic.reply_to_entry_required_count)))),
        ("unlock_at", Time(topic.unlock_at)),
        ("only_visible_to_overrides", Flag(topic.only_visible_to_overrides)),
        ("summary_enabled", Flag(topic.summary_enabled)),
        ("edited_at", Time(topic.edited_at)),
        ("sort_order", Text(Some(&topic.sort_order))),
        ("sort_order_locked", Flag(topic.sort_order_locked)),
        ("expanded", Flag(topic.expanded)),
        ("expanded_locked", Flag(topic.expanded_locked)),
    ];
    if !leading.is_empty() {
        fields.sort_by_key(|(key, _)| leading.iter().position(|k| k == key).unwrap_or(usize::MAX));
    }
    for (key, field) in fields {
        match field {
            Text(v) => push_yaml_opt_str(&mut out, "", key, v),
            Number(v) => push_yaml_opt_i64(&mut out, "", key, v),
            Time(v) => tw.push(&mut out, "", key, v),
            Flag(v) => { let _ = writeln!(out, "{key}: {v}"); }
        }
    }
    match extra.ordered_pinned_posts.as_deref() {
        Some(posts) if !posts.is_empty() => {
            out.push_str("ordered_pinned_posts:\n");
            for pid in posts {
                let _ = writeln!(out, "- {pid}");
            }
        }
        _ => {
            out.push_str("ordered_pinned_posts: []\n");
        }
    }
    if let Some(uids) = user_ids_can_see {
        if uids.is_empty() {
            out.push_str("user_ids_that_can_see_responses: []\n");
        } else {
            out.push_str("user_ids_that_can_see_responses:\n");
            for uid in uids {
                let _ = writeln!(out, "- {uid}");
            }
        }
    }
    let _ = writeln!(out, "total_root_discussion_entries: {total_root_entries}");
    if entries.is_empty() {
        out.push_str(":root_discussion_entries: []\n");
    } else {
        out.push_str(":root_discussion_entries:\n");
        for e in entries {
            let _ = writeln!(out, "- id: {}", e.id);
            let msg = e.message.as_deref().map(truncate_4k_bytes);
            push_yaml_opt_str(&mut out, "  ", "message", msg);
            push_yaml_opt_i64(&mut out, "  ", "discussion_topic_id", e.discussion_topic_id);
            push_yaml_opt_i64(&mut out, "  ", "user_id", e.user_id);
            push_yaml_opt_i64(&mut out, "  ", "parent_id", e.parent_id);
            tw.push(&mut out, "  ", "created_at", Some(e.created_at));
            tw.push(&mut out, "  ", "updated_at", Some(e.updated_at));
            push_yaml_opt_i64(&mut out, "  ", "attachment_id", e.attachment_id);
            push_yaml_opt_str(&mut out, "  ", "workflow_state", e.workflow_state.as_deref());
            tw.push(&mut out, "  ", "deleted_at", e.deleted_at);
            push_yaml_opt_str(&mut out, "  ", "migration_id", e.migration_id.as_deref());
            push_yaml_opt_i64(&mut out, "  ", "editor_id", e.editor_id);
            push_yaml_opt_i64(&mut out, "  ", "root_entry_id", e.root_entry_id);
            push_yaml_opt_i32(&mut out, "  ", "depth", e.depth);
            push_yaml_opt_i32(&mut out, "  ", "rating_count", e.rating_count);
            push_yaml_opt_i32(&mut out, "  ", "rating_sum", e.rating_sum);
            let _ = writeln!(out, "  root_account_id: {}", e.root_account_id);
            let _ = writeln!(out, "  legacy: {}", e.legacy);
            let _ = writeln!(out, "  include_reply_preview: {}", e.include_reply_preview);
            let _ = writeln!(out, "  is_anonymous_author: {}", e.is_anonymous_author);
            push_yaml_opt_i64(&mut out, "  ", "quoted_entry_id", e.quoted_entry_id);
            tw.push(&mut out, "  ", "edited_at", e.edited_at);
            push_yaml_opt_str(&mut out, "  ", "pin_type", e.pin_type.as_deref());
            push_yaml_opt_i64(&mut out, "  ", "pinned_by_id", e.pinned_by_id);
            push_yaml_opt_str(&mut out, "  ", "lti_id", e.lti_id.as_deref());
            if let Some(sn) = e.user_short_name.as_deref() {
                push_yaml_opt_str(&mut out, "  ", "user_short_name", Some(sn));
            }
        }
    }
    if let Some((att_id, att_name)) = attachment {
        out.push_str(":attachment:\n");
        let _ = writeln!(out, "  id: {att_id}");
        push_yaml_opt_str(&mut out, "  ", "display_name", att_name);
    }
    push_yaml_opt_str(&mut out, "", "context_short_name", Some(context_short_name));
    push_yaml_opt_str(&mut out, "", "user_short_name", extra.user_short_name.as_deref());
    out
}
