//! The part of `routes::speedgrader::json` other areas use; the rest is in
//! rust/crates/web-submissions/src/routes/speedgrader/json.rs.

use canvas_core::yaml;
use canvas_db::speedgrader_rows as db;
use chrono::NaiveDateTime;
use serde_json::{Map, Value, json};

use super::common::{json_f64, opt_time, yaml_to_json};

// ============================================================================
// Helpers for `SpeedGrader::Assignment#json`
// ============================================================================

pub fn avatar_path(encryption_key: &str, user_id: i64) -> String {
    if user_id == 0 {
        return "/images/users/0".to_string();
    }
    let id_str = user_id.to_string();
    let sig = hmac_sha1_hex_10(encryption_key.as_bytes(), id_str.as_bytes());
    format!("/images/users/{id_str}-{sig}")
}

pub fn hmac_sha1_hex_10(key: &[u8], data: &[u8]) -> String {
    fn sha1(data: &[u8]) -> [u8; 20] {
        let mut msg = data.to_vec();
        let bit_len = (data.len() as u64) * 8;
        msg.push(0x80);
        while msg.len() % 64 != 56 {
            msg.push(0);
        }
        msg.extend_from_slice(&bit_len.to_be_bytes());
        let mut h: [u32; 5] = [0x67452301, 0xefcdab89, 0x98badcfe, 0x10325476, 0xc3d2e1f0];
        for chunk in msg.chunks_exact(64) {
            let mut w = [0u32; 80];
            for i in 0..16 {
                w[i] = u32::from_be_bytes(chunk[4 * i..4 * i + 4].try_into().unwrap());
            }
            for i in 16..80 {
                w[i] = (w[i - 3] ^ w[i - 8] ^ w[i - 14] ^ w[i - 16]).rotate_left(1);
            }
            let (mut a, mut b, mut c, mut d, mut e) = (h[0], h[1], h[2], h[3], h[4]);
            for i in 0..80 {
                let (f, k) = match i {
                    0..=19 => ((b & c) | ((!b) & d), 0x5a827999u32),
                    20..=39 => (b ^ c ^ d, 0x6ed9eba1),
                    40..=59 => ((b & c) | (b & d) | (c & d), 0x8f1bbcdc),
                    _ => (b ^ c ^ d, 0xca62c1d6),
                };
                let temp = a
                    .rotate_left(5)
                    .wrapping_add(f)
                    .wrapping_add(e)
                    .wrapping_add(k)
                    .wrapping_add(w[i]);
                e = d;
                d = c;
                c = b.rotate_left(30);
                b = a;
                a = temp;
            }
            h[0] = h[0].wrapping_add(a);
            h[1] = h[1].wrapping_add(b);
            h[2] = h[2].wrapping_add(c);
            h[3] = h[3].wrapping_add(d);
            h[4] = h[4].wrapping_add(e);
        }
        let mut out = [0u8; 20];
        for i in 0..5 {
            out[4 * i..4 * i + 4].copy_from_slice(&h[i].to_be_bytes());
        }
        out
    }
    let mut k = [0u8; 64];
    if key.len() > 64 {
        k[..20].copy_from_slice(&sha1(key));
    } else {
        k[..key.len()].copy_from_slice(key);
    }
    let mut inner = Vec::with_capacity(64 + data.len());
    for b in k {
        inner.push(b ^ 0x36);
    }
    inner.extend_from_slice(data);
    let inner_hash = sha1(&inner);
    let mut outer = Vec::with_capacity(84);
    for b in k {
        outer.push(b ^ 0x5c);
    }
    outer.extend_from_slice(&inner_hash);
    let digest = sha1(&outer);
    let hex: String = digest.iter().map(|b| format!("{b:02x}")).collect();
    hex[..10].to_string()
}

pub fn decode_yaml_or(raw: Option<&str>, default: Value) -> Value {
    let Some(s) = raw.filter(|s| !s.trim().is_empty()) else {
        return default;
    };
    yaml::decode(s).map(|y| yaml_to_json(&y)).unwrap_or(default)
}

pub fn default_turnitin_settings() -> Value {
    json!({
        "originality_report_visibility": "immediate",
        "s_paper_check": "1",
        "internet_check": "1",
        "journal_check": "1",
        "exclude_biblio": "1",
        "exclude_quoted": "1",
        "exclude_type": "0",
        "exclude_value": "",
        "submit_papers_to": "1",
    })
}

pub fn assignment_base_as_json(a: &db::SgAssignment) -> Map<String, Value> {
    let mut m = Map::new();
    m.insert("id".into(), json!(a.id));
    m.insert("title".into(), json!(a.title));
    m.insert("description".into(), json!(a.description));
    m.insert("due_at".into(), opt_time(a.due_at));
    m.insert("unlock_at".into(), opt_time(a.unlock_at));
    m.insert("lock_at".into(), opt_time(a.lock_at));
    m.insert("points_possible".into(), a.points_possible.map_or(Value::Null, json_f64));
    m.insert("min_score".into(), a.min_score.map_or(Value::Null, json_f64));
    m.insert("max_score".into(), a.max_score.map_or(Value::Null, json_f64));
    m.insert("mastery_score".into(), a.mastery_score.map_or(Value::Null, json_f64));
    m.insert("grading_type".into(), json!(a.grading_type));
    m.insert("submission_types".into(), json!(a.submission_types));
    m.insert("workflow_state".into(), json!(a.workflow_state));
    m.insert("context_id".into(), json!(a.context_id));
    m.insert("context_type".into(), json!(a.context_type));
    m.insert("assignment_group_id".into(), json!(a.assignment_group_id));
    m.insert("grading_standard_id".into(), json!(a.grading_standard_id));
    m.insert("created_at".into(), opt_time(a.created_at));
    m.insert("updated_at".into(), opt_time(a.updated_at));
    m.insert("submissions_downloads".into(), json!(a.submissions_downloads));
    m.insert("peer_review_count".into(), json!(a.peer_review_count));
    m.insert("peer_reviews_due_at".into(), opt_time(a.peer_reviews_due_at));
    m.insert("peer_reviews_assigned".into(), json!(a.peer_reviews_assigned));
    m.insert("peer_reviews".into(), json!(a.peer_reviews));
    m.insert("automatic_peer_reviews".into(), json!(a.automatic_peer_reviews));
    m.insert("all_day".into(), json!(a.all_day));
    m.insert(
        "all_day_date".into(),
        a.all_day_date
            .map_or(Value::Null, |d| Value::String(d.format("%Y-%m-%d").to_string())),
    );
    m.insert("could_be_locked".into(), json!(a.could_be_locked));
    m.insert("cloned_item_id".into(), json!(a.cloned_item_id));
    m.insert("position".into(), json!(a.position));
    m.insert("migration_id".into(), json!(a.migration_id));
    m.insert("grade_group_students_individually".into(), json!(a.grade_group_students_individually));
    m.insert("anonymous_peer_reviews".into(), json!(a.anonymous_peer_reviews));
    m.insert(
        "time_zone_edited".into(),
        json!(a.time_zone_edited.as_deref().unwrap_or("")),
    );
    m.insert("turnitin_enabled".into(), json!(a.turnitin_enabled));
    m.insert(
        "allowed_extensions".into(),
        decode_yaml_or(a.allowed_extensions.as_deref(), Value::Array(vec![])),
    );
    let ts_val = match a.turnitin_settings.as_deref().filter(|s| !s.trim().is_empty()) {
        Some(raw) => decode_yaml_or(Some(raw), default_turnitin_settings()),
        None => default_turnitin_settings(),
    };
    m.insert("turnitin_settings".into(), ts_val);
    m.insert("muted".into(), json!(a.muted));
    m.insert("group_category_id".into(), json!(a.group_category_id));
    m.insert("freeze_on_copy".into(), json!(a.freeze_on_copy));
    m.insert("copied".into(), json!(a.copied));
    m.insert("only_visible_to_overrides".into(), json!(a.only_visible_to_overrides));
    m.insert("post_to_sis".into(), json!(a.post_to_sis));
    m.insert("integration_id".into(), json!(a.integration_id));
    m.insert(
        "integration_data".into(),
        decode_yaml_or(a.integration_data.as_deref(), Value::Object(Map::new())),
    );
    m.insert("turnitin_id".into(), json!(a.turnitin_id));
    m.insert("moderated_grading".into(), json!(a.moderated_grading));
    m.insert("grades_published_at".into(), opt_time(a.grades_published_at));
    m.insert("omit_from_final_grade".into(), json!(a.omit_from_final_grade));
    m.insert("vericite_enabled".into(), json!(a.vericite_enabled));
    m.insert("intra_group_peer_reviews".into(), json!(a.intra_group_peer_reviews));
    m.insert("lti_context_id".into(), json!(a.lti_context_id));
    m.insert("anonymous_instructor_annotations".into(), json!(a.anonymous_instructor_annotations));
    m.insert("duplicate_of_id".into(), json!(a.duplicate_of_id));
    m.insert("anonymous_grading".into(), json!(a.anonymous_grading));
    m.insert("graders_anonymous_to_graders".into(), json!(a.graders_anonymous_to_graders));
    m.insert("grader_count".into(), json!(a.grader_count));
    m.insert("grader_comments_visible_to_graders".into(), json!(a.grader_comments_visible_to_graders));
    m.insert("grader_section_id".into(), json!(a.grader_section_id));
    m.insert("final_grader_id".into(), json!(a.final_grader_id));
    m.insert("grader_names_visible_to_final_grader".into(), json!(a.grader_names_visible_to_final_grader));
    m.insert("duplication_started_at".into(), opt_time(a.duplication_started_at));
    m.insert("importing_started_at".into(), opt_time(a.importing_started_at));
    m.insert("allowed_attempts".into(), json!(a.allowed_attempts));
    m.insert("root_account_id".into(), json!(a.root_account_id));
    m.insert("sis_source_id".into(), json!(a.sis_source_id));
    m.insert("migrate_from_id".into(), json!(a.migrate_from_id));
    let settings_val = a
        .settings
        .as_deref()
        .and_then(|s| serde_json::from_str::<Value>(s).ok())
        .unwrap_or(Value::Null);
    m.insert("settings".into(), settings_val);
    m.insert("annotatable_attachment_id".into(), json!(a.annotatable_attachment_id));
    m.insert("important_dates".into(), json!(a.important_dates));
    m.insert("hide_in_gradebook".into(), json!(a.hide_in_gradebook));
    m.insert(
        "ab_guid".into(),
        Value::Array(
            a.ab_guid
                .as_deref()
                .unwrap_or(&[])
                .iter()
                .map(|s| Value::String(s.clone()))
                .collect(),
        ),
    );
    m.insert("parent_assignment_id".into(), json!(a.parent_assignment_id));
    m.insert("sub_assignment_tag".into(), json!(a.sub_assignment_tag));
    m.insert("has_sub_assignments".into(), json!(a.has_sub_assignments));
    m.insert("rubric_self_assessment_enabled".into(), json!(a.rubric_self_assessment_enabled));
    m.insert("suppress_assignment".into(), json!(a.suppress_assignment));
    m.insert("peer_review_submission_required".into(), json!(a.peer_review_submission_required));
    m.insert("peer_review_across_sections".into(), json!(a.peer_review_across_sections));
    m.insert("lti_resource_link_custom_params".into(), Value::Null);
    m.insert("lti_resource_link_lookup_uuid".into(), Value::Null);
    m.insert("lti_resource_link_url".into(), Value::Null);
    m.insert("lti_resource_link_title".into(), Value::Null);
    m.insert("line_item_resource_id".into(), Value::Null);
    m.insert("line_item_tag".into(), Value::Null);
    m
}

pub fn parse_version_time(v: &Value) -> Option<NaiveDateTime> {
    if let Some(s) = v.as_str() {
        return super::common::parse_ruby_time(s);
    }
    if let Some(m) = v.as_object() {
        if let Some(s) = m.get("utc").or_else(|| m.get("time")).and_then(Value::as_str) {
            return super::common::parse_ruby_time(s);
        }
    }
    None
}

pub fn submission_word_count_pub(sub: &db::SgSubmission, use_body_wc: bool) -> Option<i32> {
    submission_word_count(sub, use_body_wc)
}

pub fn submission_word_count(sub: &db::SgSubmission, use_body_wc: bool) -> Option<i32> {
    // Rails `get_word_count_from_body?`
    if sub.body.is_none()
        || matches!(sub.submission_type.as_deref(), Some("online_quiz") | Some("online_upload"))
    {
        return None;
    }
    if use_body_wc {
        if let Some(wc) = sub.body_word_count {
            return Some(wc);
        }
    }
    let body = sub.body.as_deref()?;
    let stripped = strip_html_tags(body);
    let count = stripped.split_whitespace().count() as i32;
    Some(count)
}

pub fn strip_html_tags(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut in_tag = false;
    for ch in s.chars() {
        match ch {
            '<' => {
                in_tag = true;
                out.push(' ');
            }
            '>' => in_tag = false,
            _ if !in_tag => out.push(ch),
            _ => {}
        }
    }
    out
}

pub fn parse_sub_attachment_ids(att_id: Option<i64>, att_ids: Option<&str>) -> Vec<i64> {
    let mut out = Vec::new();
    if let Some(raw) = att_ids {
        for part in raw.split(',') {
            let trimmed = part.trim();
            if trimmed.is_empty() {
                continue;
            }
            if let Ok(id) = trimmed.parse::<i64>() {
                if id != 0 && !out.contains(&id) {
                    out.push(id);
                }
            }
        }
    }
    if let Some(id) = att_id {
        if id != 0 && !out.contains(&id) {
            out.push(id);
        }
    }
    out
}

pub fn versioned_attachment_allowed(
    vsub: &db::SgSubmission,
    assignment_id: i64,
    att: &db::SgAttachmentRow,
    user_groups: &std::collections::HashSet<(i64, i64)>,
) -> bool {
    match att.context_type.as_deref() {
        Some("User") => att.context_id == Some(vsub.user_id) || att.user_id == Some(vsub.user_id),
        Some("Group") => {
            att.context_id.is_some_and(|gid| {
                vsub.group_id == Some(gid) || user_groups.contains(&(vsub.user_id, gid))
            })
        }
        Some("Assignment") => {
            att.context_id == Some(assignment_id)
                && att.file_state.as_deref().unwrap_or("available") == "available"
        }
        _ => false,
    }
}
