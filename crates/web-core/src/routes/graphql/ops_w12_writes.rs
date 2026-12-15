//! The part of `routes::graphql::ops_w12_writes` other areas use; the rest is in
//! rust/crates/web-graphql/src/routes/graphql/ops_w12_writes.rs.

use super::raised::db_err;
use chrono::NaiveDateTime;
use canvas_db::graphql_w12_writes as wdb;
use serde_json::{Map, Value, json};

use crate::api::Fallback;
use super::helpers::date_time_input;

/// `prepare_dates!` passes the coerced DateTime to REST as an ISO string,
/// without subseconds.
pub fn graded_iso(v: Option<&Value>) -> Value {
    super::helpers::opt_iso8601(date_time_input(v))
}

/// Graded IDs have already been prepared. Ungraded overrides go
/// directly to the batch API.
pub fn override_params(o: &Value) -> Value {
    let Value::Object(m) = o else { return Value::Null };
    let mut out = Map::new();
    for (k, v) in m {
        let key = match k.as_str() {
            "id" => {
                if v.is_null() || v.as_str().is_some_and(|s| s.trim().is_empty()) {
                    continue;
                }
                "id"
            }
            "dueAt" => "due_at",
            "lockAt" => "lock_at",
            "unlockAt" => "unlock_at",
            "unassignItem" => "unassign_item",
            "groupId" => "group_id",
            "courseSectionId" | "sectionId" => {
                if v.is_null() {
                    if !out.contains_key("course_section_id") {
                        out.insert("course_section_id".into(), Value::Null);
                    }
                    continue;
                }
                "course_section_id"
            }
            "courseId" => "course_id",
            "studentIds" => "student_ids",
            "noopId" => "noop_id",
            "title" => "title",
            _ => continue,
        };
        let v = match (key, v) {
            ("student_ids", v) if !v.is_null() => Value::Array(
                super::helpers::list_items(Some(v)).iter().map(|id| match id {
                    Value::Number(n) => Value::String(n.to_string()),
                    other => other.clone(),
                }).collect(),
            ),
            ("due_at" | "lock_at" | "unlock_at", v) => graded_iso(Some(v)),
            (_, Value::Number(n)) => Value::String(n.to_string()),
            (_, v) => v.clone(),
        };
        out.insert(key.into(), v);
    }
    Value::Object(out)
}

/// `Mutations::AssignmentBase#prepare_input_params!` for an `AssignmentCreate`
/// or `AssignmentUpdate` input, as API params.
pub fn map_assignment_input(input: &Map<String, Value>, create: bool) -> Map<String, Value> {
    let mut ap = Map::new();
    for (k, v) in input {
        match k.as_str() {
            // `CreateAssignment`'s own keys: the course is the topic's, the name its title
            "courseId" if create => {}
            "name" if create => {
                ap.insert("name".into(), v.clone());
            }
            // The topic mutation handles removal and checkpoint creation.
            "setAssignment" | "forCheckpoints" => {}
            // `update_api_assignment` only reads it for a new record
            "secureParams" | "intraReviews" => {}
            "abGuid" => {
                ap.insert("ab_guid".into(), v.clone());
            }
            // The discussion owns the category. The mutation checks for a
            // conflicting assignment category before removing this key.
            "groupCategoryId" => {}
            "suppressAssignment" => {
                ap.insert("suppress_from_gradebook".into(), v.clone());
            }
            "assetProcessors" if v.is_null() => {}
            "assetProcessors" => {
                ap.insert("asset_processors".into(), Value::Array(super::helpers::list_items(Some(v)).to_vec()));
            }
            "peerReviews" => match v {
                Value::Null => {
                    ap.insert("peer_reviews".into(), Value::Null);
                }
                Value::Object(pr) => {
                    let keys = [
                        ("enabled", "peer_reviews"),
                        ("count", "peer_review_count"),
                        ("anonymousReviews", "anonymous_peer_reviews"),
                        ("automaticReviews", "automatic_peer_reviews"),
                    ];
                    for (gk, rk) in keys {
                        // `present?`: false and nil are skipped
                        match pr.get(gk) {
                            None | Some(Value::Null) | Some(Value::Bool(false)) => {}
                            Some(x) => {
                                ap.insert(rk.into(), x.clone());
                            }
                        }
                    }
                    for (gk, rk) in [
                        ("intraReviews", "intra_group_peer_reviews"),
                        ("submissionRequired", "peer_review_submission_required"),
                        ("acrossSections", "peer_review_across_sections"),
                    ] {
                        if let Some(x) = pr.get(gk) {
                            ap.insert(rk.into(), x.clone());
                        }
                    }
                    ap.insert("peer_reviews_assign_at".into(), graded_iso(pr.get("dueAt")));
                }
                // GraphQL has already validated the nested input object.
                _ => continue,
            },
            "assignmentGroupId" => {
                ap.insert("assignment_group_id".into(), v.clone());
            }
            "assignmentOverrides" => {
                // `overrides = [] if !overrides && assignment_params.key?(:assignment_overrides)`
                let v = Value::Array(
                    super::helpers::list_items(Some(v)).iter().map(override_params).collect(),
                );
                ap.insert("assignment_overrides".into(), v);
            }
            "dueAt" | "lockAt" | "unlockAt" => {
                let key = match k.as_str() {
                    "dueAt" => "due_at",
                    "lockAt" => "lock_at",
                    _ => "unlock_at",
                };
                ap.insert(key.into(), graded_iso(Some(v)));
            }
            "postToSis" => {
                ap.insert("post_to_sis".into(), v.clone());
            }
            "gradingType" => {
                ap.insert("grading_type".into(), v.clone());
            }
            "importantDates" => {
                ap.insert("important_dates".into(), v.clone());
            }
            "onlyVisibleToOverrides" => {
                ap.insert("only_visible_to_overrides".into(), v.clone());
            }
            "gradingStandardId" => {
                let v = match v {
                    Value::Number(n) => Value::String(n.to_string()),
                    other => other.clone(),
                };
                ap.insert("grading_standard_id".into(), v);
            }
            "pointsPossible" => {
                ap.insert("points_possible".into(), v.clone());
            }
            // Unknown input fields are rejected by the schema coercer.
            _ => continue,
        }
    }
    ap
}

// ---- UpdateDiscussionTopic removing the assignment (`setAssignment: false`) ----

/// `set_discussion_assignment_association` with `set_assignment: false`: the
/// topic's early save syncs, `assignment.destroy`, then `UpdateAssignment`
/// still applies the input (including any override batch) to the deleted row.
pub struct GradedRemovePlan {
    pub validation: Vec<(&'static str, &'static str)>,
    pub points_before: Option<f64>,
    pub reset_group: bool,
    pub changes: Map<String, Value>,
    pub asg_id: i64,
    pub dates: Option<RemovedAssignmentDates>,
    pub course_id: i64,
    pub group_id: Option<i64>,
    pub root_account_id: Option<i64>,
    pub pre: canvas_db::assignment_versions::AssignmentAttrs,
    /// `DiscussionCheckpointDeleterService` runs before the destroy
    pub checkpointed: bool,
    pub override_plan: Option<crate::routes::assignments::PreparedOverrideSync>,
    pub override_errors: Option<Value>,
}

/// UpdateAssignment still assigns the dates after DiscussionTopic has
/// destroyed its assignment. The earlier sync and destroy versions keep
/// the original dates.
pub struct RemovedAssignmentDates {
    pub due: Option<NaiveDateTime>,
    pub unlock: Option<NaiveDateTime>,
    pub lock: Option<NaiveDateTime>,
    pub all_day: bool,
    pub all_day_date: Option<chrono::NaiveDate>,
    pub only_visible: bool,
    pub zone_name: Option<String>,
    pub zone: crate::routes::calendar::tz::CalTz,
}

pub async fn plan_graded_remove(
    call: &crate::api::Call,
    input: &Map<String, Value>,
    assignment_id: i64,
    topic_id: i64,
) -> Result<GradedRemovePlan, Fallback> {
    use canvas_core::yaml::Value as Y;
    use canvas_db::assignment_versions as av;
    let pool = call.ctx.app.db.default_pool();
    let fb = |r: &'static str| Fallback(r);
    let a = wdb::topic_assignment(pool, assignment_id)
        .await
        .map_err(db_err)?
        .ok_or(fb("graphql: UpdateDiscussionTopic remove assignment type"))?;
    if a.workflow_state == "deleted" {
        return Err(fb("graphql: UpdateDiscussionTopic remove assignment state"));
    }
    let checkpointed = a.has_sub_assignments;
    let mut rest = input.clone();
    rest.remove("setAssignment");
    let mut ap = map_assignment_input(&rest, false);
    if ap.get("points_possible").is_some_and(Value::is_null) {
        ap.insert("points_possible".into(), json!(0));
    }
    // An unknown group clears the association. ensure_assignment_group
    // sets it back to the first active group during the save. Only handle
    // this here when there is no move between groups.
    let mut reset_group = false;
    if let Some(id) = ap.get("assignment_group_id").and_then(Value::as_str).and_then(|s| s.parse::<i64>().ok())
        && Some(id) != a.assignment_group_id
        && canvas_db::assignments_store::find_active_assignment_group(pool, a.context_id, id).await.map_err(db_err)?.is_none()
    {
        let groups = canvas_db::serializer_assignment_rows::course_active_assignment_group_ids(pool, a.context_id)
            .await.map_err(db_err)?;
        if groups.first().copied() == a.assignment_group_id && a.assignment_group_id.is_some() {
            reset_group = true;
            ap.remove("assignment_group_id");
        }
    }
    // A missing standard leaves the previous grading scheme intact.
    if let Some(id) = ap.get("grading_standard_id").and_then(Value::as_str).and_then(|s| s.parse::<i64>().ok())
        && canvas_db::assignments_store::edit_grading_standard(pool, id).await.map_err(db_err)?.is_none()
    {
        ap.remove("grading_standard_id");
    }
    let has_ov_batch = !checkpointed && ap.contains_key("assignment_overrides");
    let remove_blocked = if has_ov_batch {
        wdb::assignment_remove_blockers_besides_overrides(pool, assignment_id).await.map_err(db_err)?
    } else {
        wdb::assignment_remove_blockers(pool, assignment_id).await.map_err(db_err)?
    };
    if remove_blocked
        || canvas_db::assignments_store::assignment_has_submittables_besides(pool, assignment_id, topic_id, checkpointed)
            .await
            .map_err(db_err)?
    {
        return Err(fb("graphql: UpdateDiscussionTopic remove assignment cascade"));
    }
    let slm_blocked = if checkpointed {
        if wdb::topic_has_entries(pool, topic_id).await.map_err(db_err)? {
            return Err(fb("graphql: UpdateDiscussionTopic remove checkpoints with replies"));
        }
        crate::routes::assignments::checkpoints::check_checkpoints_supported(pool, a.context_id).await?;
        wdb::slm_blockers_besides_checkpoints(pool, a.context_id, assignment_id).await.map_err(db_err)?
    } else {
        canvas_db::modules_rows::module_slm_blockers(pool, a.context_id, &[assignment_id]).await.map_err(db_err)?
    };
    if slm_blocked {
        return Err(fb("graphql: UpdateDiscussionTopic remove assignment SLM edge case"));
    }
    let pre = av::load_attrs(pool, assignment_id).await?;
    let Some(asg_meta) = canvas_db::assignments_store::find_active_assignment_meta(pool, a.context_id, assignment_id)
        .await.map_err(db_err)?
    else {
        return Err(fb("graphql: UpdateDiscussionTopic remove assignment state"));
    };
    let dates = if ["due_at", "unlock_at", "lock_at", "only_visible_to_overrides"].iter().any(|k| ap.contains_key(*k)) {
        use crate::routes::assignments::{self, api_crud};
        let (zone, name) = assignments::assignment_zone(call).await?;
        let assigned = |key: &str, current, fancy| {
            let input = ap.get(key).map_or(current, |v| date_time_input(Some(v)));
            api_crud::assigned_date(&zone, input, current, fancy)
        };
        let due = assigned("due_at", asg_meta.due_at, true);
        let unlock = assigned("unlock_at", asg_meta.unlock_at, false);
        let lock = assigned("lock_at", asg_meta.lock_at, true);
        let (all_day, all_day_date) = assignments::all_day_interpretation(
            due.map(|t| zone.utc_to_local(t)), asg_meta.due_at.map(|t| zone.utc_to_local(t)),
            asg_meta.all_day, asg_meta.all_day_date,
        );
        let only_visible = ap.get("only_visible_to_overrides").and_then(Value::as_bool)
            .unwrap_or(asg_meta.only_visible_to_overrides);
        let zone_name = (ap.contains_key("due_at") && due.is_some()).then_some(name);
        Some(RemovedAssignmentDates { due, unlock, lock, all_day, all_day_date, only_visible, zone_name, zone })
    } else {
        None
    };
    let invalid_dates = dates.as_ref().is_some_and(|d| {
        crate::routes::assignments::api_crud::due_outside_availability(d.due, d.unlock, d.lock)
    });
    let mut validation = Vec::new();
    if ap.get("points_possible").and_then(Value::as_f64).is_some_and(|n| n < 0.0) {
        validation.push(("points_possible", "The value of possible points for this assignment must be zero or greater."));
    }
    if invalid_dates {
        validation.push(("due_at", "must be between availability dates"));
    }
    for (k, v) in &ap {
        let ok = match k.as_str() {
            "points_possible" => v.is_number(),
            "grading_type" => matches!(v.as_str(), Some("points" | "percent" | "pass_fail" | "letter_grade" | "gpa_scale")),
            "assignment_group_id" => v.as_str().and_then(|s| s.parse::<i64>().ok()) == a.assignment_group_id,
            "post_to_sis" | "important_dates" => v.is_boolean(),
            "due_at" | "lock_at" | "unlock_at" | "only_visible_to_overrides" => true,
            "suppress_from_gradebook" => v.is_boolean(),
            "grading_standard_id" => v.is_null() && matches!(pre.get(k), Some(Y::Nil)),
            "peer_reviews" => v.is_null() && !a.peer_reviews,
            "asset_processors" => v.as_array().is_some_and(Vec::is_empty),
            "assignment_overrides" => v.is_array() && (!checkpointed || v.as_array().is_some_and(Vec::is_empty)),
            _ => false,
        };
        if !ok {
            return Err(fb("graphql: UpdateDiscussionTopic remove assignment with changes"));
        }
    }
    // UpdateAssignment validates the record before checking override rows.
    let (override_plan, override_errors, root_account_id) = if has_ov_batch && validation.is_empty() {
        let me = call.ctx.login.as_ref().ok_or(Fallback::UNAUTHORIZED)?.user.id;
        let sec_ids = canvas_db::assignments_store::active_course_section_ids(pool, a.context_id)
            .await
            .map_err(db_err)?;
        let scope = canvas_policy::enrollment_facts::GroupScope {
            users: vec![canvas_policy::ids::UserId(me)],
            courses: vec![canvas_policy::ids::CourseId(a.context_id)],
            course_sections: sec_ids,
            ..Default::default()
        };
        let mut perm = crate::routes::assignments::CwPerm::load(
            call,
            &scope,
            &canvas_policy::coursework_facts::CourseworkScope::default(),
        )
        .await?;
        let mut ov_map = Map::new();
        ov_map.insert("assignment_overrides".into(), ap.get("assignment_overrides").cloned().unwrap_or(Value::Array(vec![])));
        let ov_params = crate::api::Params::from_query("").with_json(ov_map);
        let plan = crate::routes::assignments::prepare_sync_assignment_overrides(
            pool,
            a.context_id,
            &asg_meta,
            asg_meta.group_category_id,
            false,
            ov_params.value("assignment_overrides"),
            &mut perm,
            me,
            &crate::routes::assignments::ZoneNow::of(&call.ctx).await?,
        )
        .await?;
        match plan {
            Ok(plan) => (Some(plan), None, asg_meta.root_account_id),
            Err(errors) => (None, Some(errors), asg_meta.root_account_id),
        }
    } else {
        (None, None, None)
    };
    Ok(GradedRemovePlan {
        validation,
        override_errors,
        points_before: a.points_possible,
        reset_group,
        changes: ap,
        dates,
        asg_id: assignment_id,
        course_id: a.context_id,
        group_id: a.assignment_group_id,
        root_account_id,
        pre,
        checkpointed,
        override_plan,
    })
}

/// `update_assignment_version`: GraphQL's `UpdateAssignment` saves the
/// deleted row again (and applies any override batch to it); REST's
/// `apply_assignment_parameters` does not.
pub async fn finish_graded_remove(
    call: &crate::api::Call,
    plan: &GradedRemovePlan,
    topic_id: i64,
    root_account_id: i64,
    title: &str,
    message: Option<&str>,
    update_assignment_version: bool,
    now: NaiveDateTime,
) -> Result<(), Fallback> {
    use canvas_core::yaml::Value as Y;
    use canvas_db::assignment_versions as av;
    let pool = call.ctx.app.db.default_pool();
    // On validation failure Rails only destroyed the assignment.
    // The topic's unlink and sync are still dirty in memory.
    if plan.override_errors.is_none() && plan.validation.is_empty() {
        wdb::unlink_topic_assignment(pool, topic_id).await.map_err(db_err)?;
        wdb::sync_removed_topic_assignment(pool, plan.asg_id, title, message, now).await.map_err(db_err)?;
        let mut synced = plan.pre.clone();
        let mut changed = false;
        for (k, v) in [("title", Y::Str(title.to_string())), ("description", message.map_or(Y::Nil, |m| Y::Str(m.to_string())))] {
            if synced.get(k) != Some(&v) {
                changed = true;
                synced.set(k, v);
            }
        }
        if changed {
            synced.set("updated_at", av::yaml_time(now));
            av::insert_version_now(pool, plan.asg_id, &synced.version_yaml(&[]), now).await.map_err(db_err)?;
        }
    }
    // the deleter runs after the topic's sync save
    if plan.checkpointed {
        crate::routes::assignments::checkpoints::delete_discussion_checkpoints(
            call,
            plan.course_id,
            root_account_id,
            plan.asg_id,
            topic_id,
            &[],
            now,
        )
        .await
        .map_err(crate::api::Fallback::after_write)?;
    }
    crate::routes::assignments::destroy_assignment_saves(
        call,
        plan.course_id,
        root_account_id,
        plan.asg_id,
        plan.group_id,
        &[],
        now,
    )
    .await
    .map_err(crate::api::Fallback::after_write)?;
    if !update_assignment_version {
        return Ok(());
    }
    // `UpdateAssignment`'s save of the deleted row
    let destroyed = av::load_attrs(pool, plan.asg_id).await.map_err(Fallback::after_write)?;
    let changes = &plan.changes;
    if ["points_possible", "grading_type", "important_dates", "post_to_sis", "suppress_from_gradebook"].iter().any(|k| changes.contains_key(*k)) {
        wdb::removed_assignment_grading(
            pool, plan.asg_id, changes.get("points_possible").and_then(Value::as_f64),
            changes.get("grading_type").and_then(Value::as_str),
            changes.get("important_dates").and_then(Value::as_bool),
            changes.get("post_to_sis").and_then(Value::as_bool),
            changes.get("suppress_from_gradebook").and_then(Value::as_bool),
        ).await.map_err(db_err)?;
    }
    if changes.get("points_possible").and_then(Value::as_f64).is_some_and(|n| Some(n) != plan.points_before) {
        crate::routes::assignments::api_crud::points_changed_on_destroy(
            call, plan.course_id, plan.asg_id, plan.points_before, now,
        ).await.map_err(Fallback::after_write)?;
    }
    if let Some(dates) = &plan.dates {
        use crate::routes::assignments::micros;
        canvas_db::assignments_store::update_assignment_dates_only(
            pool, plan.asg_id, dates.due.map(micros), dates.unlock.map(micros), dates.lock.map(micros),
            dates.all_day, dates.all_day_date, dates.only_visible, now,
        ).await.map_err(Fallback::after_write)?;
        if let Some(zone) = &dates.zone_name {
            canvas_db::assignments_store::set_assignment_time_zone_edited(pool, plan.asg_id, zone)
                .await.map_err(Fallback::after_write)?;
        }
    }
    let mut post = av::load_attrs(pool, plan.asg_id)
        .await
        .map_err(crate::api::Fallback::after_write)?;
    if let Some(dates) = &plan.dates {
        for (k, v) in crate::routes::assignments::api_crud::precise_times(&[
            ("due_at", dates.due), ("unlock_at", dates.unlock), ("lock_at", dates.lock),
        ]) {
            post.set(k, v);
        }
        post.in_zone(&dates.zone.iana, |t| dates.zone.utc_to_local(t));
    }
    // simply_versioned skips a no-op save. The group and peer review
    // writers can dirty the model before defaults restore the same value.
    if plan.reset_group || changes.contains_key("peer_reviews") || !post.same_except_updated_at(&destroyed) {
        av::insert_version_now(pool, plan.asg_id, &post.version_yaml(&["only_visible_to_overrides", "due_at"]), now)
            .await
            .map_err(db_err)?;
    }
    canvas_db::assignments_store::touch_assignment_group_of(pool, plan.asg_id, now)
        .await
        .map_err(db_err)?;
    if let Some(ov_plan) = &plan.override_plan {
        if ov_plan.affected_count() > 0 {
            let pre_overrides = av::override_stamps(pool, plan.asg_id).await.map_err(db_err)?;
            let version = av::max_version_number(pool, "Assignment", plan.asg_id).await.map_err(db_err)?;
            crate::routes::assignments::apply_sync_assignment_overrides(
                pool,
                root_account_id,
                plan.asg_id,
                version,
                plan.root_account_id,
                ov_plan,
                now,
            )
            .await?;
            for (id, stamp) in av::override_stamps(pool, plan.asg_id).await.map_err(db_err)? {
                let before = pre_overrides.iter().find(|(pid, _)| *pid == id);
                if before.is_some_and(|(_, s)| *s == stamp) {
                    continue;
                }
                canvas_db::assignments_store::set_override_assignment_version(pool, id, version)
                    .await
                    .map_err(db_err)?;
                let attrs = av::load_override_attrs(pool, id)
                    .await
                    .map_err(crate::api::Fallback::after_write)?;
                let body = if before.is_none() {
                    attrs.new_record_version_yaml()
                } else {
                    let adhoc = matches!(attrs.get("set_type"), Some(Y::Str(t)) if t == "ADHOC");
                    let mut lead = vec!["assignment_id", "workflow_state", "assignment_version", "quiz_id"];
                    if !adhoc && !matches!(attrs.get("set_id"), None | Some(Y::Nil)) {
                        lead.push("title");
                    }
                    attrs.version_yaml(&lead)
                };
                let mut tx = pool.begin().await.map_err(db_err)?;
                av::insert_typed_version(&mut tx, "AssignmentOverride", id, &body, av::OVERRIDE_KEEP, now)
                    .await
                    .map_err(db_err)?;
                tx.commit().await.map_err(db_err)?;
            }
        }
    }
    Ok(())
}
