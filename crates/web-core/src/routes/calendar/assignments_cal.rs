//! The part of `routes::calendar::assignments_cal` other areas use; the rest is in
//! rust/crates/web-groups/src/routes/calendar/assignments_cal.rs.

use std::collections::HashMap;
use canvas_db::calendar_rows::CourseCalRow;
use canvas_db::serializer_assignment_rows as adb;
use canvas_flags::{Env, Target};
use canvas_policy::Policy;
use canvas_policy::coursework_facts::{self, CourseworkScope};
use canvas_policy::enrollment_facts::{GroupScope, load_groups};
use canvas_policy::facts::Facts;
use canvas_policy::ids::AccountId;
use canvas_serializers::assignment::{AssignmentArgs, AssignmentSubmission, AssignmentView};
use chrono::NaiveDateTime;
use serde_json::{Map, Value, json};

use super::json::{fmt_date, fmt_time, opt_str};
use super::{course_color, course_friendly_name};
use crate::api::{Call, Fallback};
use crate::policy_flags::PolicyFlags;

/// Policy loader with coursework facts for assignment serialization and permissions.
pub struct CwCalPerm<'a> {
    pub facts: Facts,
    pub flags: PolicyFlags<'a>,
    pub env: Env<'a>,
    pub now: NaiveDateTime,
    pub site_admin: i64,
}

impl<'a> CwCalPerm<'a> {
    pub async fn load(
        call: &'a Call,
        scope: &GroupScope,
        cw: &CourseworkScope,
    ) -> Result<CwCalPerm<'a>, Fallback> {
        let app = &call.ctx.app;
        let pool = app.db.default_pool();
        let site_admin = crate::site_admin::id(&call.ctx).await?;
        let mut scope = scope.clone();
        scope
            .accounts
            .extend([AccountId(site_admin), AccountId(call.ctx.domain_root_account.id)]);
        let mut facts = load_groups(pool, &scope).await?;
        coursework_facts::load(pool, &mut facts, cw).await?;
        Ok(CwCalPerm {
            facts,
            flags: PolicyFlags::new(&app.flags),
            env: Env {
                pool,
                registry: &app.flags,
                site_admin_id: Some(site_admin),
                domain_root_account_id: Some(call.ctx.domain_root_account.id),
                local: app.test_mode,
            },
            now: call.ctx.clock.now_naive(),
            site_admin,
        })
    }

    pub async fn ask<T>(&mut self, mut f: impl FnMut(&Policy) -> T) -> Result<T, Fallback> {
        let (facts, now) = (&self.facts, self.now);
        Ok(self
            .flags
            .settle(&self.env, |features| f(&Policy::new(facts, features, now)))
            .await?)
    }

    #[allow(dead_code)]
    pub async fn feature_enabled_account(
        &self,
        account_id: i64,
        flag: &str,
    ) -> Result<bool, Fallback> {
        let target = Target::account(&self.env, account_id).await?;
        Ok(self.env.feature_enabled(&target, flag).await?)
    }
}

pub use crate::security_yml::assignment_key as jwt_encryption_key;

pub fn encryption_key(call: &Call) -> Result<&str, Fallback> {
    Ok(call.ctx.app.encryption_keys.current())
}

/// Matches `AssignmentOverrideApplicator.assignment_with_overrides` date merging
/// (most lenient among equal-priority or first-priority override).
pub fn apply_overrides_to_assignment(
    base: &adb::Assignment,
    overrides: &[&adb::AssignmentOverride],
) -> adb::Assignment {
    let mut eff = base.clone();
    if overrides.is_empty() {
        return eff;
    }
    // Due date: first priority tier with `due_at_overridden`
    if let Some(ov) = overrides.iter().find(|o| o.due_at_overridden) {
        eff.due_at = ov.due_at.map(Into::into);
        eff.all_day = ov.all_day.unwrap_or(false);
        eff.all_day_date = ov.all_day_date.map(Into::into);
    }
    if let Some(ov) = overrides.iter().find(|o| o.unlock_at_overridden) {
        eff.unlock_at = ov.unlock_at.map(Into::into);
    }
    if let Some(ov) = overrides.iter().find(|o| o.lock_at_overridden) {
        eff.lock_at = ov.lock_at.map(Into::into);
    }
    eff
}

/// Inserts `"user_submitted"` right before `"is_quiz_assignment"` to match
/// `lib/api/v1/assignment.rb:201-205` key order verbatim (since `omit_from_final_grade`
/// and `hide_in_gradebook` are already in the base `api_json` hash).
pub fn insert_user_submitted(map: Map<String, Value>, user_submitted: bool) -> Map<String, Value> {
    let mut out = Map::with_capacity(map.len() + 1);
    let mut inserted = false;
    for (k, v) in map {
        if !inserted && k == "is_quiz_assignment" {
            out.insert("user_submitted".into(), Value::Bool(user_submitted));
            inserted = true;
        }
        out.insert(k, v);
    }
    if !inserted {
        out.insert("user_submitted".into(), Value::Bool(user_submitted));
    }
    out
}

/// `Api::V1::CalendarEvent#assignment_event_json`.
/// Shared with `dashboard/activity.rs` (`upcoming_events`).
#[allow(clippy::too_many_arguments)]
pub fn build_assignment_event_json(
    av: &AssignmentView<'_>,
    a: &adb::Assignment,
    applied_overrides: &[adb::AssignmentOverride],
    course_row: Option<&CourseCalRow>,
    nicknames: &HashMap<i64, String>,
    submission_id: Option<i64>,
    user_submitted: Option<bool>,
    peer_review_alloc_flag: bool,
    excludes: &[String],
    origin: &str,
    rewritten_descs: Option<&HashMap<i64, Result<String, Fallback>>>,
) -> Result<Value, Fallback> {
    let exclude_desc = excludes.iter().any(|e| e == "description");
    let exclude_asg = excludes.iter().any(|e| e == "assignment");

    let desc_val: Option<String> = if exclude_desc {
        None
    } else if let Some(res) = rewritten_descs.and_then(|m| m.get(&a.id)) {
        match res {
            Ok(s) => Some(s.clone()),
            Err(f) => return Err(f.clone()),
        }
    } else {
        a.description.as_deref().map(super::not_rewritten)
    };

    // `api_json(assignment, user, session, only: %w[created_at updated_at title all_day all_day_date workflow_state submission_types (description)])`
    // Exact key order matches `only:` list!
    let mut h = Map::new();
    h.insert("created_at".into(), fmt_time(a.created_at));
    h.insert("updated_at".into(), fmt_time(a.updated_at));
    h.insert("title".into(), opt_str(&a.title));
    h.insert("all_day".into(), Value::Bool(a.all_day));
    h.insert("all_day_date".into(), fmt_date(a.all_day_date));
    h.insert("workflow_state".into(), Value::String(a.workflow_state.clone()));
    h.insert("submission_types".into(), opt_str(&a.submission_types));
    if !exclude_desc {
        h.insert("description".into(), opt_str(&desc_val));
    }

    let synth_id = format!("assignment_{}", a.id);
    h.insert("id".into(), Value::String(synth_id.clone()));
    h.insert("type".into(), Value::String("assignment".into()));

    if exclude_asg {
        h.insert(
            "html_url".into(),
            Value::String(format!("{origin}/courses/{}/assignments/{}", a.context_id, a.id)),
        );
    } else {
        let mut aj = av
            .assignment_json_for(a, &AssignmentArgs {
                assignment: a.id,
                include_discussion_topic: true,
                override_dates: false,
                submission: submission_id.map(AssignmentSubmission::One),
                ..AssignmentArgs::default()
            })
            .map_err(Fallback::from)?;
        if let Some(us) = user_submitted {
            aj = insert_user_submitted(aj, us);
        }
        if !exclude_desc && aj.get("locked_for_user") == Some(&Value::Bool(true)) {
            h.insert("description".into(), Value::Null);
        }
        let html_url = aj.get("html_url").cloned();
        if a.peer_reviews && peer_review_alloc_flag {
            let pr_enabled = av.rows.peer_review_subs.contains_key(&a.id);
            aj.insert(
                "peer_review_sub_assignment_enabled".into(),
                Value::Bool(pr_enabled),
            );
        }
        h.insert("assignment".into(), Value::Object(aj));
        if let Some(u) = html_url {
            h.insert("html_url".into(), u);
        }
    }

    h.insert("context_code".into(), Value::String(format!("course_{}", a.context_id)));
    let context_name = course_row.and_then(|c| {
        course_friendly_name(c)
            .or_else(|| nicknames.get(&c.id).cloned())
            .or_else(|| c.name.clone())
    });
    h.insert("context_name".into(), opt_str(&context_name));
    let color = course_row.and_then(course_color);
    h.insert("context_color".into(), opt_str(&color));

    let due_val = fmt_time(a.due_at);
    h.insert("end_at".into(), due_val.clone());
    h.insert("start_at".into(), due_val);
    h.insert(
        "url".into(),
        Value::String(format!("{origin}/api/v1/calendar_events/{synth_id}")),
    );

    if !applied_overrides.is_empty() {
        let mut ov_objs: Vec<Map<String, Value>> = Vec::with_capacity(applied_overrides.len());
        for o in applied_overrides {
            ov_objs.push(
                av.assignment_override_json(o)
                    .map_err(Fallback::from)?,
            );
        }
        let filtered: Vec<Value> = if ov_objs.len() > 1 {
            ov_objs
                .into_iter()
                .filter(|m| m.get("context_module_id").is_none_or(Value::is_null))
                .map(Value::Object)
                .collect()
        } else {
            ov_objs.into_iter().map(Value::Object).collect()
        };
        h.insert("assignment_overrides".into(), Value::Array(filtered));
    }

    h.insert("important_dates".into(), Value::Bool(a.important_dates));
    Ok(Value::Object(h))
}

/// `Api::V1::CalendarEvent#sub_assignment_event_json`.
#[allow(clippy::too_many_arguments)]
pub fn build_sub_assignment_event_json(
    av: &AssignmentView<'_>,
    sub_a: &adb::Assignment,
    applied_overrides: &[adb::AssignmentOverride],
    course_row: Option<&CourseCalRow>,
    nicknames: &HashMap<i64, String>,
    submission_id: Option<i64>,
    user_submitted: Option<bool>,
    excludes: &[String],
    origin: &str,
    rewritten_descs: Option<&HashMap<i64, Result<String, Fallback>>>,
) -> Result<Value, Fallback> {
    // The loaders add every `parent_assignment_id`, so a parent is missing
    // only when no row has its id: `assignment_json(nil, ...)` raises
    let parent = sub_a
        .parent_assignment_id
        .and_then(|id| av.rows.assignments.get(&id))
        .ok_or_else(|| Fallback::nil_method("new_record?"))?;

    let exclude_desc = excludes.iter().any(|e| e == "description");
    let desc_val: Option<String> = if exclude_desc {
        None
    } else if let Some(res) = rewritten_descs.and_then(|m| m.get(&sub_a.id)) {
        match res {
            Ok(s) => Some(s.clone()),
            Err(f) => return Err(f.clone()),
        }
    } else {
        sub_a.description.as_deref().map(super::not_rewritten)
    };

    let parent_hash = av
        .assignment_json(&AssignmentArgs {
            assignment: parent.id,
            include_discussion_topic: true,
            override_dates: false,
            submission: submission_id.map(AssignmentSubmission::One),
            ..AssignmentArgs::default()
        })
        .map_err(Fallback::from)?;

    let mut sub_hash = av
        .assignment_json_for(sub_a, &AssignmentArgs {
            assignment: sub_a.id,
            include_discussion_topic: true,
            override_dates: false,
            submission: submission_id.map(AssignmentSubmission::One),
            ..AssignmentArgs::default()
        })
        .map_err(Fallback::from)?;
    if let Some(us) = user_submitted {
        sub_hash = insert_user_submitted(sub_hash, us);
    }

    // `SubAssignment#title_with_required_replies`
    let base_title = sub_a.title.clone().unwrap_or_default();
    let title = match sub_a.sub_assignment_tag.as_deref() {
        Some("reply_to_topic") => format!("{base_title} Reply to Topic"),
        Some("reply_to_entry") => {
            let required_replies = parent_hash
                .get("discussion_topic")
                .and_then(|dt| dt.get("reply_to_entry_required_count"))
                .and_then(Value::as_i64)
                .unwrap_or(1);
            format!("{base_title} Required Replies ({required_replies})")
        }
        _ => base_title,
    };

    let mut h = Map::new();
    h.insert("created_at".into(), fmt_time(sub_a.created_at));
    h.insert("updated_at".into(), fmt_time(sub_a.updated_at));
    h.insert("title".into(), Value::String(title.clone()));
    h.insert("all_day".into(), Value::Bool(sub_a.all_day));
    h.insert("all_day_date".into(), fmt_date(sub_a.all_day_date));
    h.insert("workflow_state".into(), Value::String(sub_a.workflow_state.clone()));
    h.insert("submission_types".into(), opt_str(&sub_a.submission_types));
    if !exclude_desc {
        h.insert("description".into(), opt_str(&desc_val));
    }

    h.insert("id".into(), Value::String(format!("sub_assignment_{}", sub_a.id)));
    h.insert("type".into(), Value::String("sub_assignment".into()));

    let html_url = format!("{origin}/courses/{}/assignments/{}", parent.context_id, parent.id);
    sub_hash.insert("name".into(), Value::String(title));
    sub_hash.insert("sub_assignment_tag".into(), opt_str(&sub_a.sub_assignment_tag));
    sub_hash.insert("parent_assignment_id".into(), json!(parent.id));
    sub_hash.insert(
        "discussion_topic".into(),
        parent_hash.get("discussion_topic").cloned().unwrap_or(Value::Null),
    );
    sub_hash.insert("html_url".into(), Value::String(html_url.clone()));
    sub_hash.insert(
        "submissions_download_url".into(),
        parent_hash
            .get("submissions_download_url")
            .cloned()
            .unwrap_or(Value::Null),
    );
    h.insert("sub_assignment".into(), Value::Object(sub_hash));
    h.insert("html_url".into(), Value::String(html_url));
    h.insert(
        "url".into(),
        Value::String(format!("{origin}/api/v1/calendar_events/assignment_{}", parent.id)),
    );

    h.insert(
        "context_code".into(),
        Value::String(format!("course_{}", sub_a.context_id)),
    );
    let context_name = course_row.and_then(|c| {
        course_friendly_name(c)
            .or_else(|| nicknames.get(&c.id).cloned())
            .or_else(|| c.name.clone())
    });
    h.insert("context_name".into(), opt_str(&context_name));
    let color = course_row.and_then(course_color);
    h.insert("context_color".into(), opt_str(&color));

    let due_val = fmt_time(sub_a.due_at);
    h.insert("end_at".into(), due_val.clone());
    h.insert("start_at".into(), due_val);

    if !applied_overrides.is_empty() {
        let mut ovs = Vec::with_capacity(applied_overrides.len());
        for o in applied_overrides {
            ovs.push(Value::Object(
                av.assignment_override_json(o)
                    .map_err(Fallback::from)?,
            ));
        }
        h.insert("sub_assignment_overrides".into(), Value::Array(ovs));
    }
    h.insert("important_dates".into(), Value::Bool(sub_a.important_dates));
    Ok(Value::Object(h))
}
