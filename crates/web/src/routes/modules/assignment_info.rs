//! `ContextModulesController` info endpoints:
//! - `GET /courses/:course_id/modules/items/assignment_info` (`content_tag_assignment_data`, 1,358 reqs)
//! - `GET /courses/:course_id/modules/items/estimated_duration_info` (`content_tag_estimated_duration_data`, 21 reqs)
//! - `GET /courses/:course_id/modules/items/master_course_info` (`content_tag_master_course_data`, 43 reqs)
//! - `GET /courses/:course_id/modules/:context_module_id/prerequisites/:code` (`content_tag_prerequisites_needing_finishing`, 14 reqs)

use std::collections::{HashMap, HashSet};

use axum::extract::{Path, Request, State};
use axum::http::StatusCode;
use axum::response::Response;
use canvas_db::modules_rows::{
    self as mdb, OverrideDetailRow, PeerReviewSubMeta, SubAssignmentMeta, uniq_i64,
};
use canvas_policy::enrollment_facts::GroupScope;
use canvas_policy::ids::{CourseId, UserId};
use canvas_serializers::locked_for::datetime_string_event;
use canvas_serializers::time;
use chrono::{Datelike, NaiveDateTime, Timelike};
use serde_json::{Map, Value, json};

use super::{
    ModPerm, Outcome, accept_language, check_english, find_course, module_items_visible_to,
    modules_visible_to, parse_id, web_json, web_status_json,
    web_unauthorized,
};
use crate::AppState;
use crate::api::{self, ApiError, Call, Fallback};

pub(crate) async fn assignment_info(
    State(app): State<AppState>,
    Path(course): Path<String>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve(app, req, move |call| assignment_info_action(call, course, lang)).await
}

pub(crate) async fn estimated_duration_info(
    State(app): State<AppState>,
    Path(course): Path<String>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve(app, req, move |call| {
        estimated_duration_info_action(call, course, lang)
    })
    .await
}

pub(crate) async fn master_course_info(
    State(app): State<AppState>,
    Path(course): Path<String>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve(app, req, move |call| {
        master_course_info_action(call, course, lang)
    })
    .await
}

pub(crate) async fn prerequisites_needing_finishing(
    State(app): State<AppState>,
    Path((course, module_id, code)): Path<(String, String, String)>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve(app, req, move |call| {
        prerequisites_action(call, course, module_id, code, lang)
    })
    .await
}

/// `ContextModulesController#content_tag_assignment_data` (1,358 reqs).
async fn assignment_info_action(call: Call, raw_course: String, lang: Option<String>) -> Outcome {
    let course = match find_course(&call, &raw_course).await? {
        Ok(c) => c,
        Err(res) => return Ok(res),
    };
    check_english(&call, lang.as_deref(), Some(&course)).await?;

    let pool = call.ctx.app.db.default_pool();
    let me = call.ctx.login.as_ref().map(|l| l.user.id);
    let scope = GroupScope {
        users: me.into_iter().map(UserId).collect(),
        courses: vec![CourseId(course.id)],
        ..Default::default()
    };
    let mut perm = ModPerm::load(&call, scope, None, &[], &[]).await?;
    let (can_read, user_is_admin) = perm
        .ask(|p| {
            let c = &p.facts.courses[&CourseId(course.id)];
            (
                p.grants(c, me.map(UserId), "read"),
                p.grants(c, me.map(UserId), "read_as_admin"),
            )
        })
        .await?;
    if !can_read {
        return web_unauthorized(&call, false);
    }

    let modules_perf = perm
        .account_feature_enabled(course.account_id, "modules_perf")
        .await?;

    let mut all_tags = module_items_visible_to(pool, &mut perm, &course, me).await?;
    if modules_perf {
        if let Some(raw_mid) = call.params.get("context_module_id") {
            let mid = parse_id(raw_mid, "non-numeric context_module_id")?;
            let vis_mods = modules_visible_to(pool, &mut perm, &course, me).await?;
            if !vis_mods.iter().any(|m| m.id == mid) {
                return Ok(web_status_json(&call, StatusCode::NOT_FOUND, json!({})));
            }
            all_tags.retain(|t| t.context_module_id == Some(mid));
        }
    }

    // Collect content IDs by type
    let mut asg_ids = Vec::new();
    let mut quiz_ids = Vec::new();
    let mut disc_ids = Vec::new();
    let mut wp_ids = Vec::new();

    for t in &all_tags {
        let Some(cid) = t.content_id else { continue };
        if cid <= 0 {
            continue;
        }
        match t.content_type_str() {
            "Assignment" => asg_ids.push(cid),
            "Quizzes::Quiz" | "Quiz" => quiz_ids.push(cid),
            "DiscussionTopic" => disc_ids.push(cid),
            "WikiPage" => wp_ids.push(cid),
            _ => {}
        }
    }

    let quizzes = mdb::quizzes_meta(pool, &uniq_i64(quiz_ids.clone())).await?;
    let discussions = mdb::discussions_meta(pool, &uniq_i64(disc_ids)).await?;
    let wiki_pages = mdb::wiki_pages_meta(pool, &uniq_i64(wp_ids)).await?;

    let mut all_asg_ids = asg_ids;
    for q in quizzes.values() {
        if let Some(aid) = q.assignment_id {
            all_asg_ids.push(aid);
        }
    }
    for d in discussions.values() {
        if let Some(aid) = d.assignment_id {
            all_asg_ids.push(aid);
        }
    }
    for w in wiki_pages.values() {
        if let Some(aid) = w.assignment_id {
            all_asg_ids.push(aid);
        }
    }
    all_asg_ids = uniq_i64(all_asg_ids);
    let assignments = mdb::assignments_basic_meta(pool, &all_asg_ids).await?;

    // Check feature flags
    let pr_enabled = perm
        .course_feature_enabled(course.id, "peer_review_allocation_and_grading")
        .await?;
    // `Course#discussion_checkpoints_enabled?` asks the course's account (Account flag).
    let checkpoints_enabled = perm
        .account_feature_enabled(course.account_id, "discussion_checkpoints")
        .await?;
    let deprioritize_nonactive = perm
        .ask(|p| {
            p.feature_enabled(
                p.site_admin(),
                "deprioritize_section_overrides_for_nonactive_enrollments",
            )
        })
        .await?;

    // Load peer review sub-assignments when peer_review_allocation_and_grading is enabled
    let pr_parent_ids: Vec<i64> = if pr_enabled && me.is_some() {
        assignments
            .values()
            .filter(|a| a.peer_reviews == Some(true))
            .map(|a| a.id)
            .collect()
    } else {
        vec![]
    };
    let pr_subs = mdb::peer_review_sub_assignments_for_parents(pool, &pr_parent_ids).await?;
    let mut pr_sub_by_parent: HashMap<i64, &PeerReviewSubMeta> = HashMap::new();
    for p in &pr_subs {
        pr_sub_by_parent.entry(p.parent_assignment_id).or_insert(p);
    }

    // Load sub_assignments for checkpointed parent assignments
    let checkpoint_parent_ids: Vec<i64> = if checkpoints_enabled && me.is_some() {
        assignments
            .values()
            .filter(|a| a.has_sub_assignments)
            .map(|a| a.id)
            .collect()
    } else {
        vec![]
    };
    let sub_asgs = mdb::sub_assignments_for_parents(pool, &checkpoint_parent_ids).await?;
    let mut subs_by_parent: HashMap<i64, Vec<&SubAssignmentMeta>> = HashMap::new();
    for s in &sub_asgs {
        subs_by_parent.entry(s.parent_assignment_id).or_default().push(s);
    }

    let plain_quiz_ids: Vec<i64> = quizzes
        .values()
        .filter(|q| q.assignment_id.is_none())
        .map(|q| q.id)
        .collect();

    // Map each assignment/quiz to its non-deleted module IDs from all_tags
    let mut asg_module_ids: HashMap<i64, Vec<i64>> = HashMap::new();
    let mut quiz_module_ids: HashMap<i64, Vec<i64>> = HashMap::new();
    let mut all_mod_ids_vec: Vec<i64> = Vec::new();
    for t in &all_tags {
        let Some(mid) = t.context_module_id else { continue };
        all_mod_ids_vec.push(mid);
        let Some(cid) = t.content_id else { continue };
        match t.content_type_str() {
            "Assignment" => asg_module_ids.entry(cid).or_default().push(mid),
            "DiscussionTopic" => {
                if let Some(aid) = discussions.get(&cid).and_then(|d| d.assignment_id) {
                    asg_module_ids.entry(aid).or_default().push(mid);
                }
            }
            "WikiPage" => {
                if let Some(aid) = wiki_pages.get(&cid).and_then(|w| w.assignment_id) {
                    asg_module_ids.entry(aid).or_default().push(mid);
                }
            }
            "Quizzes::Quiz" | "Quiz" => {
                if let Some(aid) = quizzes.get(&cid).and_then(|q| q.assignment_id) {
                    asg_module_ids.entry(aid).or_default().push(mid);
                } else {
                    quiz_module_ids.entry(cid).or_default().push(mid);
                }
            }
            _ => {}
        }
    }
    let all_mod_ids_uniq = uniq_i64(all_mod_ids_vec);
    let mut ov_asg_ids = all_asg_ids.clone();
    ov_asg_ids.extend(sub_asgs.iter().map(|s| s.id));
    ov_asg_ids.extend(pr_subs.iter().map(|p| p.id));
    let ov_asg_ids = uniq_i64(ov_asg_ids);

    // Load active overrides (direct + module) if logged in
    let active_ovs = if me.is_some() {
        mdb::active_overrides_for_tag_info(pool, &ov_asg_ids, &plain_quiz_ids, &all_mod_ids_uniq)
            .await?
    } else {
        vec![]
    };

    let has_any_overrides = !active_ovs.is_empty();
    let mut ov_by_asg: HashMap<i64, Vec<&OverrideDetailRow>> = HashMap::new();
    let mut ov_by_quiz: HashMap<i64, Vec<&OverrideDetailRow>> = HashMap::new();
    let mut ov_by_mod: HashMap<i64, Vec<&OverrideDetailRow>> = HashMap::new();
    for o in &active_ovs {
        if let Some(aid) = o.assignment_id {
            ov_by_asg.entry(aid).or_default().push(o);
        }
        if let Some(qid) = o.quiz_id {
            ov_by_quiz.entry(qid).or_default().push(o);
        }
        if let Some(mid) = o.context_module_id {
            ov_by_mod.entry(mid).or_default().push(o);
        }
    }

    // Load override helper data only when overrides actually exist
    let ov_ctx = if let (Some(uid), true) = (me, has_any_overrides) {
        let ov_ids: Vec<i64> = active_ovs.iter().map(|o| o.id).collect();
        let ov_students = mdb::active_override_students_map(pool, &ov_ids).await?;
        let current_invited_users = mdb::current_and_invited_course_user_ids(pool, course.id).await?;
        let user_enrs = mdb::course_enrollments_for_users(pool, course.id, &[uid]).await?;
        if user_enrs
            .iter()
            .any(|e| e.limit_privileges_to_course_section == Some(true))
        {
            return Err(Fallback("content_tag_assignment_data section-limited admin"));
        }
        let observed_ids: Vec<i64> = user_enrs
            .iter()
            .filter(|e| {
                e.enrollment_type == "ObserverEnrollment"
                    && matches!(e.workflow_state.as_str(), "active" | "invited" | "creation_pending")
            })
            .filter_map(|e| e.associated_user_id)
            .collect();
        let mut all_enr_users = vec![uid];
        all_enr_users.extend(observed_ids.iter().copied());
        let all_enr_users = uniq_i64(all_enr_users);
        let all_enrs = if all_enr_users.len() > 1 {
            mdb::course_enrollments_for_users(pool, course.id, &all_enr_users).await?
        } else {
            user_enrs
        };
        let groups_by_user = mdb::user_accepted_group_ids(pool, &all_enr_users).await?;
        let active_sections_count = mdb::active_course_sections_count(pool, course.id).await?;
        let user_tz = mdb::user_time_zone(pool, uid).await?;
        let root_tz = mdb::account_default_time_zone(pool, course.root_account_id).await?;
        let is_utc = is_utc_tz(user_tz.as_deref())
            && is_utc_tz(course.time_zone.as_deref())
            && is_utc_tz(root_tz.as_deref());
        Some(OverrideEvalCtx {
            uid,
            user_is_admin,
            deprioritize_nonactive,
            ov_students,
            current_invited_users,
            enrollments: all_enrs,
            groups_by_user,
            active_sections_count,
            is_utc,
        })
    } else {
        None
    };

    // Batch submissions / excused / external_data
    let mut sub_check_asg_ids = all_asg_ids.clone();
    sub_check_asg_ids.extend(pr_subs.iter().map(|p| p.id));
    let sub_check_asg_ids = uniq_i64(sub_check_asg_ids);
    let submitted_asgs: HashSet<i64> =
        if let (Some(uid), false) = (me, sub_check_asg_ids.is_empty()) {
            mdb::submitted_assignment_ids_for_user(pool, uid, &sub_check_asg_ids).await?
        } else {
            HashSet::new()
        };
    let excused_asgs: HashSet<i64> =
        if let (Some(uid), false) = (me, sub_check_asg_ids.is_empty()) {
            mdb::excused_assignment_ids_for_user(pool, uid, &sub_check_asg_ids).await?
        } else {
            HashSet::new()
        };
    let submitted_quizzes: HashSet<i64> =
        if let (Some(uid), false) = (me, plain_quiz_ids.is_empty()) {
            mdb::submitted_quiz_ids_for_user(pool, uid, &plain_quiz_ids).await?
        } else {
            HashSet::new()
        };
    let ext_data = mdb::assignment_external_data(pool, &all_asg_ids).await?;

    let now = call.ctx.clock.now_naive();
    let mut info = Map::new();

    for tag in &all_tags {
        let ct = tag.content_type_str();
        let cid = tag.content_id.unwrap_or(0);

        // Determine linked assignment, discussion, plain quiz & todo_date
        let (linked_asg, linked_disc, plain_quiz, todo_date) = match ct {
            "Assignment" => (assignments.get(&cid), None, None, None),
            "DiscussionTopic" => {
                let d = discussions.get(&cid);
                let a = d.and_then(|d| d.assignment_id).and_then(|aid| assignments.get(&aid));
                (a, d, None, d.and_then(|d| d.todo_date))
            }
            "WikiPage" => {
                let w = wiki_pages.get(&cid);
                let a = w.and_then(|w| w.assignment_id).and_then(|aid| assignments.get(&aid));
                (a, None, None, w.and_then(|w| w.todo_date))
            }
            "Quizzes::Quiz" | "Quiz" => {
                let q = quizzes.get(&cid);
                let a = q.and_then(|q| q.assignment_id).and_then(|aid| assignments.get(&aid));
                if a.is_some() {
                    (a, None, None, None)
                } else {
                    (None, None, q, None)
                }
            }
            _ => (None, None, None, None),
        };

        let mut entry = Map::new();
        if let Some(a) = linked_asg {
            if me.is_some() {
                let mod_ids = asg_module_ids.get(&a.id).map(Vec::as_slice).unwrap_or(&[]);
                let direct = ov_by_asg.get(&a.id).map(Vec::as_slice).unwrap_or(&[]);
                let is_pr_parent = a.peer_reviews == Some(true);
                let (mut hash, eff_due, eff_unlock, eff_lock) = eval_override_aware_due_date_hash(
                    ov_ctx.as_ref(),
                    LoTarget {
                        id: a.id,
                        selector_prefix: "assignment",
                        due_at: a.due_at,
                        unlock_at: a.unlock_at,
                        lock_at: a.lock_at,
                        only_visible_to_overrides: a.only_visible_to_overrides,
                        has_sub_assignments: a.has_sub_assignments,
                        include_availability_dates: is_pr_parent,
                    },
                    direct,
                    mod_ids,
                    &ov_by_mod,
                    now,
                )?;
                if let Some(due_at) = eff_due {
                    hash.insert("due_date".into(), time(Some(due_at)));
                    if is_pr_parent {
                        hash.insert("unlock_at".into(), time(eff_unlock));
                        hash.insert("lock_at".into(), time(eff_lock));
                    }
                }
                hash.insert("points_possible".into(), float_or_null(a.points_possible));
                if let Some(due_at) = eff_due {
                    if due_at < now
                        && expects_submission(a.submission_types.as_deref())
                        && !submitted_asgs.contains(&a.id)
                        && !excused_asgs.contains(&a.id)
                    {
                        hash.insert("past_due".into(), Value::Bool(true));
                    }
                }
                if checkpoints_enabled && a.has_sub_assignments {
                    let subs = subs_by_parent.get(&a.id).map(Vec::as_slice).unwrap_or(&[]);
                    if !subs.is_empty() {
                    let mut sub_arr = Vec::with_capacity(subs.len());
                    for sub in subs {
                        let sub_direct = ov_by_asg.get(&sub.id).map(Vec::as_slice).unwrap_or(&[]);
                        let (mut sub_map, sub_due, _, _) = eval_override_aware_due_date_hash(
                            ov_ctx.as_ref(),
                            LoTarget {
                                id: sub.id,
                                selector_prefix: "subassignment",
                                due_at: sub.due_at,
                                unlock_at: sub.unlock_at,
                                lock_at: sub.lock_at,
                                only_visible_to_overrides: sub.only_visible_to_overrides,
                                has_sub_assignments: false,
                                include_availability_dates: false,
                            },
                            sub_direct,
                            mod_ids,
                            &ov_by_mod,
                            now,
                        )?;
                        if let Some(dt) = sub_due {
                            sub_map.insert("due_date".into(), time(Some(dt)));
                        }
                        if let Some(ref stag) = sub.sub_assignment_tag {
                            sub_map.insert("sub_assignment_tag".into(), Value::String(stag.clone()));
                        }
                        if let Some(pp) = sub.points_possible {
                            sub_map.insert("points_possible".into(), float_or_null(Some(pp)));
                        }
                        if sub.sub_assignment_tag.as_deref() == Some("reply_to_entry") {
                            let req_cnt = linked_disc
                                .and_then(|d| d.reply_to_entry_required_count)
                                .map(Value::from)
                                .unwrap_or(Value::Null);
                            sub_map.insert("replies_required".into(), req_cnt);
                        }
                        sub_arr.push(Value::Object(sub_map));
                    }
                    hash.insert("sub_assignments".into(), Value::Array(sub_arr));
                    }
                }
                if pr_enabled && is_pr_parent {
                    if let Some(pr_sub) = pr_sub_by_parent.get(&a.id) {
                        let mut pr_info = Map::new();
                        pr_info.insert("id".into(), Value::from(pr_sub.id));
                        pr_info.insert(
                            "points_possible".into(),
                            float_or_null(pr_sub.points_possible),
                        );
                        pr_info.insert(
                            "peer_review_count".into(),
                            pr_sub
                                .peer_review_count
                                .map(Value::from)
                                .unwrap_or(Value::Null),
                        );
                        pr_info.insert(
                            "parent_assignment_html_url".into(),
                            Value::String(format!("/courses/{}/assignments/{}", course.id, a.id)),
                        );
                        let pr_direct =
                            ov_by_asg.get(&pr_sub.id).map(Vec::as_slice).unwrap_or(&[]);
                        let (pr_hash, pr_due, pr_unlock, pr_lock) =
                            eval_override_aware_due_date_hash(
                                ov_ctx.as_ref(),
                                LoTarget {
                                    id: pr_sub.id,
                                    selector_prefix: "peerreviewsubassignment",
                                    due_at: pr_sub.due_at,
                                    unlock_at: pr_sub.unlock_at,
                                    lock_at: pr_sub.lock_at,
                                    only_visible_to_overrides: pr_sub.only_visible_to_overrides,
                                    has_sub_assignments: false,
                                    include_availability_dates: true,
                                },
                                pr_direct,
                                &[],
                                &ov_by_mod,
                                now,
                            )?;
                        for (k, v) in pr_hash {
                            pr_info.insert(k, v);
                        }
                        if let Some(due_at) = pr_due {
                            if due_at < now
                                && expects_submission(pr_sub.submission_types.as_deref())
                                && !submitted_asgs.contains(&pr_sub.id)
                                && !excused_asgs.contains(&pr_sub.id)
                            {
                                pr_info.insert("past_due".into(), Value::Bool(true));
                            }
                            pr_info.insert("due_date".into(), time(Some(due_at)));
                            pr_info.insert("unlock_at".into(), time(pr_unlock));
                            pr_info.insert("lock_at".into(), time(pr_lock));
                        }
                        hash.insert("peer_review".into(), Value::Object(pr_info));
                    }
                }
                entry = hash;
            }
            entry.insert("todo_date".into(), time(todo_date));
            if let Some(raw_ed) = ext_data.get(&a.id) {
                if let Ok(v) = serde_json::from_str::<Value>(raw_ed) {
                    if v.get("key").and_then(|k| k.as_str())
                        == Some("https://canvas.instructure.com/lti/mastery_connect_assessment")
                    {
                        if let Some(obj) = v.get("objectives") {
                            entry.insert("mc_objectives".into(), obj.clone());
                        }
                    }
                }
            }
        } else if let Some(q) = plain_quiz {
            if me.is_some() {
                let mod_ids = quiz_module_ids.get(&q.id).map(Vec::as_slice).unwrap_or(&[]);
                let direct = ov_by_quiz.get(&q.id).map(Vec::as_slice).unwrap_or(&[]);
                let (mut hash, eff_due, _, _) = eval_override_aware_due_date_hash(
                    ov_ctx.as_ref(),
                    LoTarget {
                        id: q.id,
                        selector_prefix: "quiz",
                        due_at: q.due_at,
                        unlock_at: None,
                        lock_at: None,
                        only_visible_to_overrides: q.only_visible_to_overrides,
                        has_sub_assignments: false,
                        include_availability_dates: false,
                    },
                    direct,
                    mod_ids,
                    &ov_by_mod,
                    now,
                )?;
                if let Some(due_at) = eff_due {
                    hash.insert("due_date".into(), time(Some(due_at)));
                }
                if q.quiz_type.as_deref() != Some("survey") {
                    hash.insert("points_possible".into(), float_or_null(q.points_possible));
                }
                if let Some(due_at) = eff_due {
                    if due_at < now && !submitted_quizzes.contains(&q.id) {
                        hash.insert("past_due".into(), Value::Bool(true));
                    }
                }
                entry = hash;
            }
            entry.insert("todo_date".into(), Value::Null);
        } else {
            entry.insert("points_possible".into(), Value::Null);
            entry.insert("due_date".into(), Value::Null);
            entry.insert("todo_date".into(), time(todo_date));
        }

        info.insert(tag.id.to_string(), Value::Object(entry));
    }

    Ok(web_json(&call, Value::Object(info)))
}

struct OverrideEvalCtx {
    uid: i64,
    user_is_admin: bool,
    deprioritize_nonactive: bool,
    ov_students: HashMap<i64, Vec<i64>>,
    current_invited_users: HashSet<i64>,
    enrollments: Vec<mdb::CourseEnrollmentInfo>,
    groups_by_user: HashMap<i64, HashSet<i64>>,
    active_sections_count: i64,
    is_utc: bool,
}

struct LoTarget {
    id: i64,
    selector_prefix: &'static str,
    due_at: Option<NaiveDateTime>,
    unlock_at: Option<NaiveDateTime>,
    lock_at: Option<NaiveDateTime>,
    only_visible_to_overrides: bool,
    has_sub_assignments: bool,
    include_availability_dates: bool,
}

#[derive(Clone)]
struct DateEntry<'a> {
    id: Option<i64>,
    due_at: Option<NaiveDateTime>,
    unlock_at: Option<NaiveDateTime>,
    lock_at: Option<NaiveDateTime>,
    title: Option<String>,
    base: bool,
    set_type: Option<&'a str>,
    set_id: Option<i64>,
    context_module_id: Option<i64>,
    unassign_item: bool,
}

fn is_utc_tz(tz: Option<&str>) -> bool {
    matches!(tz, None | Some("") | Some("UTC") | Some("Etc/UTC") | Some("GMT"))
}

fn due_date_compare_value(dt: Option<NaiveDateTime>) -> Option<i64> {
    dt.map(|t| t.and_utc().timestamp().div_euclid(60))
}

impl OverrideEvalCtx {
    fn user_has_been_student(&self, uid: i64) -> bool {
        self.enrollments.iter().any(|e| {
            e.user_id == uid
                && matches!(
                    e.enrollment_type.as_str(),
                    "StudentEnrollment" | "StudentViewEnrollment"
                )
        })
    }

    fn user_has_been_admin(&self, uid: i64) -> bool {
        self.enrollments.iter().any(|e| {
            e.user_id == uid
                && matches!(
                    e.enrollment_type.as_str(),
                    "TeacherEnrollment" | "TaEnrollment" | "DesignerEnrollment"
                )
        })
    }

    fn user_has_been_observer(&self, uid: i64) -> bool {
        self.enrollments
            .iter()
            .any(|e| e.user_id == uid && e.enrollment_type == "ObserverEnrollment")
    }

    fn user_has_no_enrollments(&self, uid: i64) -> bool {
        !self.enrollments.iter().any(|e| e.user_id == uid)
    }

    fn observed_student_ids(&self, uid: i64) -> Vec<i64> {
        let mut out = Vec::new();
        for e in &self.enrollments {
            if e.user_id == uid
                && e.enrollment_type == "ObserverEnrollment"
                && matches!(e.workflow_state.as_str(), "active" | "invited" | "creation_pending")
            {
                if let Some(sid) = e.associated_user_id {
                    let student_ok = self.enrollments.iter().any(|se| {
                        se.user_id == sid
                            && matches!(
                                se.enrollment_type.as_str(),
                                "StudentEnrollment" | "StudentViewEnrollment"
                            )
                            && !matches!(
                                se.workflow_state.as_str(),
                                "rejected" | "completed" | "deleted" | "inactive"
                            )
                    });
                    if student_ok && !out.contains(&sid) {
                        out.push(sid);
                    }
                }
            }
        }
        out
    }

    fn overrides_for_user_direct<'a>(
        &self,
        uid: i64,
        all_ovs: &[&'a OverrideDetailRow],
    ) -> Vec<&'a OverrideDetailRow> {
        if self.user_has_been_admin(uid) || self.user_has_no_enrollments(uid) {
            return all_ovs.to_vec();
        }
        let user_sections: HashSet<i64> = self
            .enrollments
            .iter()
            .filter(|e| e.user_id == uid)
            .map(|e| e.course_section_id)
            .collect();
        let user_groups = self.groups_by_user.get(&uid);
        all_ovs
            .iter()
            .copied()
            .filter(|o| match o.set_type.as_str() {
                "Course" => true,
                "CourseSection" => o.set_id.is_some_and(|sid| user_sections.contains(&sid)),
                "Group" => o
                    .set_id
                    .is_some_and(|gid| user_groups.is_some_and(|gs| gs.contains(&gid))),
                "ADHOC" => self
                    .ov_students
                    .get(&o.id)
                    .is_some_and(|sids| sids.contains(&uid)),
                _ => false,
            })
            .collect()
    }

    fn overrides_for_user<'a>(
        &self,
        uid: i64,
        all_ovs: &[&'a OverrideDetailRow],
    ) -> Vec<&'a OverrideDetailRow> {
        if self.user_has_been_admin(uid) || self.user_has_no_enrollments(uid) {
            return all_ovs.to_vec();
        }
        let observed = self.observed_student_ids(uid);
        if !observed.is_empty() {
            let mut seen = HashSet::new();
            let mut out = Vec::new();
            for o in all_ovs {
                if o.set_type == "ADHOC"
                    && self
                        .ov_students
                        .get(&o.id)
                        .is_some_and(|sids| sids.contains(&uid))
                    && seen.insert(o.id)
                {
                    out.push(*o);
                }
            }
            for sid in observed {
                for o in self.overrides_for_user_direct(sid, all_ovs) {
                    if seen.insert(o.id) {
                        out.push(o);
                    }
                }
            }
            return out;
        }
        self.overrides_for_user_direct(uid, all_ovs)
    }

    fn select_date_pool<'a>(
        &self,
        uid: i64,
        lo: &LoTarget,
        date_ovs: Vec<&'a OverrideDetailRow>,
    ) -> Option<Vec<&'a OverrideDetailRow>> {
        if date_ovs.is_empty() {
            return None;
        }
        let is_nonactive = |o: &OverrideDetailRow| -> bool {
            if !self.deprioritize_nonactive || o.set_type != "CourseSection" {
                return false;
            }
            let Some(sec_id) = o.set_id else { return false };
            self.enrollments
                .iter()
                .filter(|e| e.user_id == uid && e.course_section_id == sec_id)
                .last()
                .map(|e| e.workflow_state.as_str())
                .is_some_and(|s| s != "active")
        };
        let (nonactive, active): (Vec<_>, Vec<_>) =
            date_ovs.into_iter().partition(|o| is_nonactive(o));
        if !active.is_empty() {
            Some(active)
        } else if lo.only_visible_to_overrides && !nonactive.is_empty() {
            Some(nonactive)
        } else {
            None
        }
    }

    fn overridden_due_at(
        &self,
        uid: i64,
        lo: &LoTarget,
        all_ovs: &[&OverrideDetailRow],
    ) -> Option<NaiveDateTime> {
        if all_ovs.is_empty() {
            return lo.due_at;
        }
        let ovs: Vec<&OverrideDetailRow> = self
            .overrides_for_user(uid, all_ovs)
            .into_iter()
            .take_while(|o| !o.unassign_item)
            .collect();
        let date_ovs: Vec<&OverrideDetailRow> = ovs
            .into_iter()
            .filter(|o| o.context_module_id.is_none() && o.due_at_overridden)
            .collect();
        let Some(pool) = self.select_date_pool(uid, lo, date_ovs) else {
            return lo.due_at;
        };
        if let Some(adhoc) = pool.iter().find(|o| o.set_type == "ADHOC") {
            return adhoc.due_at;
        }
        if pool.iter().any(|o| o.due_at.is_none()) {
            return None;
        }
        pool.iter().filter_map(|o| o.due_at).max()
    }

    fn overridden_unlock_at(
        &self,
        uid: i64,
        lo: &LoTarget,
        all_ovs: &[&OverrideDetailRow],
        now: NaiveDateTime,
    ) -> Option<NaiveDateTime> {
        if all_ovs.is_empty() {
            return lo.unlock_at;
        }
        let ovs: Vec<&OverrideDetailRow> = self
            .overrides_for_user(uid, all_ovs)
            .into_iter()
            .take_while(|o| !o.unassign_item)
            .collect();
        let date_ovs: Vec<&OverrideDetailRow> = ovs
            .into_iter()
            .filter(|o| {
                o.context_module_id.is_none()
                    && o.unlock_at_overridden
                    && !o.lock_at.is_some_and(|l| l < now)
            })
            .collect();
        let Some(pool) = self.select_date_pool(uid, lo, date_ovs) else {
            return lo.unlock_at;
        };
        if let Some(adhoc) = pool.iter().find(|o| o.set_type == "ADHOC") {
            return adhoc.unlock_at;
        }
        if pool.iter().any(|o| o.unlock_at.is_none()) {
            return None;
        }
        pool.iter().filter_map(|o| o.unlock_at).min()
    }

    fn overridden_lock_at(
        &self,
        uid: i64,
        lo: &LoTarget,
        all_ovs: &[&OverrideDetailRow],
    ) -> Option<NaiveDateTime> {
        if all_ovs.is_empty() {
            return lo.lock_at;
        }
        let ovs: Vec<&OverrideDetailRow> = self
            .overrides_for_user(uid, all_ovs)
            .into_iter()
            .take_while(|o| !o.unassign_item)
            .collect();
        let date_ovs: Vec<&OverrideDetailRow> = ovs
            .into_iter()
            .filter(|o| o.context_module_id.is_none() && o.lock_at_overridden)
            .collect();
        let Some(pool) = self.select_date_pool(uid, lo, date_ovs) else {
            return lo.lock_at;
        };
        if let Some(adhoc) = pool.iter().find(|o| o.set_type == "ADHOC") {
            return adhoc.lock_at;
        }
        if pool.iter().any(|o| o.lock_at.is_none()) {
            return None;
        }
        pool.iter().filter_map(|o| o.lock_at).max()
    }
}

pub(super) async fn overridden_due_ats_for_student(
    pool: &canvas_db::PgPool,
    course_id: i64,
    uid: i64,
    deprioritize_nonactive: bool,
    cps: &[&canvas_db::modules_html_rows::SubAssignmentRow],
) -> Result<HashMap<i64, Option<NaiveDateTime>>, Fallback> {
    let cp_ids: Vec<i64> = cps.iter().map(|c| c.id).collect();
    let active_ovs = mdb::active_overrides_for_tag_info(pool, &cp_ids, &[], &[]).await?;
    if active_ovs.is_empty() {
        return Ok(HashMap::new());
    }
    let ov_ids: Vec<i64> = active_ovs.iter().map(|o| o.id).collect();
    let ov_students = mdb::active_override_students_map(pool, &ov_ids).await?;
    let enrollments = mdb::course_enrollments_for_users(pool, course_id, &[uid]).await?;
    let groups_by_user = mdb::user_accepted_group_ids(pool, &[uid]).await?;
    let ctx = OverrideEvalCtx {
        uid,
        user_is_admin: false,
        deprioritize_nonactive,
        ov_students,
        current_invited_users: HashSet::new(),
        enrollments,
        groups_by_user,
        active_sections_count: 0,
        is_utc: true,
    };
    let mut ov_by_asg: HashMap<i64, Vec<&OverrideDetailRow>> = HashMap::new();
    for o in &active_ovs {
        if let Some(aid) = o.assignment_id {
            ov_by_asg.entry(aid).or_default().push(o);
        }
    }
    let mut out = HashMap::with_capacity(cps.len());
    for cp in cps {
        let direct = ov_by_asg.get(&cp.id).map(Vec::as_slice).unwrap_or(&[]);
        let lo = LoTarget {
            id: cp.id,
            selector_prefix: "subassignment",
            due_at: cp.due_at,
            unlock_at: None,
            lock_at: None,
            only_visible_to_overrides: cp.only_visible_to_overrides,
            has_sub_assignments: false,
            include_availability_dates: false,
        };
        out.insert(cp.id, ctx.overridden_due_at(uid, &lo, direct));
    }
    Ok(out)
}

fn eval_override_aware_due_date_hash(
    ov_ctx: Option<&OverrideEvalCtx>,
    lo: LoTarget,
    direct_ovs: &[&OverrideDetailRow],
    module_ids: &[i64],
    ov_by_mod: &HashMap<i64, Vec<&OverrideDetailRow>>,
    now: NaiveDateTime,
) -> Result<
    (
        Map<String, Value>,
        Option<NaiveDateTime>,
        Option<NaiveDateTime>,
        Option<NaiveDateTime>,
    ),
    Fallback,
> {
    let mut hash = Map::new();

    // Fast path: no direct overrides and no module overrides on this item's modules
    let mut mod_ovs: Vec<&OverrideDetailRow> = Vec::new();
    for &mid in module_ids {
        if let Some(list) = ov_by_mod.get(&mid) {
            mod_ovs.extend(list.iter().copied());
        }
    }
    if direct_ovs.is_empty() && mod_ovs.is_empty() {
        return Ok((hash, lo.due_at, lo.unlock_at, lo.lock_at));
    }
    let Some(ctx) = ov_ctx else {
        return Ok((hash, lo.due_at, lo.unlock_at, lo.lock_at));
    };

    // ALL_DATES_LIMIT = 25
    if ctx.user_is_admin && direct_ovs.len() > 25 && !lo.has_sub_assignments {
        hash.insert("has_many_overrides".into(), Value::Bool(true));
        return Ok((hash, None, None, None));
    }

    let mut all_ovs: Vec<&OverrideDetailRow> =
        Vec::with_capacity(direct_ovs.len() + mod_ovs.len());
    all_ovs.extend_from_slice(direct_ovs);
    all_ovs.extend_from_slice(&mod_ovs);

    // Check group overrides for non-admin users (need group read check)
    if !ctx.user_is_admin && all_ovs.iter().any(|o| o.set_type == "Group") {
        return Err(Fallback("content_tag_assignment_data group override"));
    }

    let course_overrides = direct_ovs.iter().any(|o| o.set_type == "Course");
    let mods_with_ovs: HashSet<i64> = mod_ovs
        .iter()
        .filter_map(|o| o.context_module_id)
        .collect();
    let modules_without_overrides = module_ids.iter().any(|mid| !mods_with_ovs.contains(mid));
    let visible_to_everyone = course_overrides
        || (!lo.only_visible_to_overrides && (module_ids.is_empty() || modules_without_overrides));
    let da_applies = !visible_to_everyone;

    fn make_entry(o: &OverrideDetailRow) -> DateEntry<'_> {
        DateEntry {
            id: Some(o.id),
            due_at: o.due_at,
            unlock_at: o.unlock_at,
            lock_at: o.lock_at,
            title: o.title.clone(),
            base: false,
            set_type: Some(o.set_type.as_str()),
            set_id: o.set_id,
            context_module_id: o.context_module_id,
            unassign_item: o.unassign_item,
        }
    }
    let base_entry = || -> DateEntry<'_> {
        DateEntry {
            id: None,
            due_at: lo.due_at,
            unlock_at: lo.unlock_at,
            lock_at: lo.lock_at,
            title: None,
            base: true,
            set_type: None,
            set_id: None,
            context_module_id: None,
            unassign_item: false,
        }
    };

    let all_due_dates = || -> Vec<DateEntry<'_>> {
        let mut dates: Vec<DateEntry<'_>> = all_ovs.iter().map(|o| make_entry(o)).collect();
        if !da_applies {
            dates.push(base_entry());
        }
        dates
    };

    let all_dates_visible_to = |uid: i64, include_mod_ovs: bool| -> Vec<DateEntry<'_>> {
        let observed = ctx.observed_student_ids(uid);
        if !observed.is_empty() && !ctx.user_has_been_admin(uid) {
            let mut combined = Vec::new();
            for sid in observed {
                let mut ovs = ctx.overrides_for_user(sid, &all_ovs);
                if !include_mod_ovs {
                    ovs.retain(|o| o.context_module_id.is_none());
                }
                let mut d: Vec<DateEntry<'_>> = ovs.iter().map(|o| make_entry(o)).collect();
                if !da_applies && d.is_empty() {
                    d.push(base_entry());
                }
                combined.extend(d);
            }
            return combined;
        }
        if ctx.user_has_been_student(uid)
            || ctx.user_has_been_admin(uid)
            || ctx.user_has_been_observer(uid)
        {
            let mut ovs = ctx.overrides_for_user(uid, &all_ovs);
            if !include_mod_ovs {
                ovs.retain(|o| o.context_module_id.is_none());
            }
            let mut d: Vec<DateEntry<'_>> = ovs.iter().map(|o| make_entry(o)).collect();
            if !da_applies && (d.is_empty() || ctx.user_has_been_admin(uid)) {
                d.push(base_entry());
            }
            d
        } else {
            all_due_dates()
        }
    };

    // multiple_due_dates_apply_to?(user)
    let is_student = ctx.user_has_been_student(ctx.uid);
    let is_observer = ctx.user_has_been_observer(ctx.uid);
    let is_admin = ctx.user_has_been_admin(ctx.uid);
    let no_enr = ctx.user_has_no_enrollments(ctx.uid);

    let multiple = if is_student {
        false
    } else if is_observer {
        let observed = ctx.observed_student_ids(ctx.uid);
        if observed.is_empty() {
            false
        } else {
            let mut combined = Vec::new();
            for sid in observed {
                let ovs = ctx.overrides_for_user_direct(sid, &all_ovs);
                let mut d: Vec<DateEntry<'_>> = ovs.iter().map(|o| make_entry(o)).collect();
                if !da_applies && d.is_empty() {
                    d.push(base_entry());
                }
                combined.extend(d);
            }
            let uniq: HashSet<(Option<i64>, Option<NaiveDateTime>, bool)> = combined
                .iter()
                .map(|d| (d.id, d.due_at, d.base))
                .collect();
            uniq.len() > 1
        }
    } else if is_admin {
        let dates = all_dates_visible_to(ctx.uid, false);
        let uniq: HashSet<Option<i64>> =
            dates.iter().map(|d| due_date_compare_value(d.due_at)).collect();
        uniq.len() > 1
    } else if no_enr {
        all_due_dates().len() > 1
    } else {
        false
    };

    if multiple {
        if !ctx.is_utc {
            return Err(Fallback("content_tag_assignment_data non-UTC time_zone"));
        }
        let raw_dates = all_dates_visible_to(ctx.uid, true);

        // Compute overridden targets if any module overrides are present
        let has_mod_ovs_in_dates = raw_dates.iter().any(|d| d.context_module_id.is_some());
        let (dup_sections, dup_groups, dup_students) = if has_mod_ovs_in_dates {
            let mut sec_counts: HashMap<i64, usize> = HashMap::new();
            let mut grp_counts: HashMap<i64, usize> = HashMap::new();
            let mut stu_counts: HashMap<i64, usize> = HashMap::new();
            for d in &raw_dates {
                match d.set_type {
                    Some("CourseSection") => {
                        if let Some(sid) = d.set_id {
                            *sec_counts.entry(sid).or_insert(0) += 1;
                        }
                    }
                    Some("Group") => {
                        if let Some(gid) = d.set_id {
                            *grp_counts.entry(gid).or_insert(0) += 1;
                        }
                    }
                    Some("ADHOC") => {
                        if let Some(oid) = d.id {
                            if let Some(sids) = ctx.ov_students.get(&oid) {
                                for &s in sids {
                                    *stu_counts.entry(s).or_insert(0) += 1;
                                }
                            }
                        }
                    }
                    _ => {}
                }
            }
            (
                sec_counts
                    .into_iter()
                    .filter(|(_, c)| *c > 1)
                    .map(|(k, _)| k)
                    .collect::<HashSet<i64>>(),
                grp_counts
                    .into_iter()
                    .filter(|(_, c)| *c > 1)
                    .map(|(k, _)| k)
                    .collect::<HashSet<i64>>(),
                stu_counts
                    .into_iter()
                    .filter(|(_, c)| *c > 1)
                    .map(|(k, _)| k)
                    .collect::<HashSet<i64>>(),
            )
        } else {
            (HashSet::new(), HashSet::new(), HashSet::new())
        };

        let mut everyone_ovs: Vec<DateEntry<'_>> = Vec::new();
        let mut section_ov_ids: Vec<i64> = Vec::new();
        let mut result: Vec<DateEntry<'_>> = Vec::new();

        for mut d in raw_dates {
            if d.unassign_item {
                continue;
            }
            if d.context_module_id.is_some() {
                match d.set_type {
                    Some("CourseSection") => {
                        if d.set_id.is_some_and(|sid| dup_sections.contains(&sid)) {
                            continue;
                        }
                    }
                    Some("Group") => {
                        if d.set_id.is_some_and(|gid| dup_groups.contains(&gid)) {
                            continue;
                        }
                    }
                    Some("ADHOC") => {
                        if let Some(oid) = d.id {
                            let mut sids = ctx
                                .ov_students
                                .get(&oid)
                                .cloned()
                                .unwrap_or_default();
                            if !dup_students.is_empty() {
                                sids.retain(|s| !dup_students.contains(s));
                                if sids.is_empty() {
                                    continue;
                                }
                            }
                            if !sids.is_empty() {
                                d.title = Some(format!("{} students", sids.len()));
                            }
                        }
                    }
                    _ => {}
                }
            }
            if d.set_type == Some("CourseSection") {
                if let Some(sid) = d.set_id {
                    section_ov_ids.push(sid);
                }
            }
            if d.set_type == Some("Course") || d.base {
                everyone_ovs.push(d);
                continue;
            }
            result.push(d);
        }

        let include_everyone = if ctx.active_sections_count > 0 {
            !everyone_ovs.is_empty()
                && (section_ov_ids.len() as i64) != ctx.active_sections_count
        } else {
            !everyone_ovs.is_empty()
        };

        if include_everyone {
            if everyone_ovs.len() > 1 {
                everyone_ovs.retain(|o| !o.base);
            }
            if let Some(mut ev) = everyone_ovs.into_iter().next() {
                ev.title = Some(if result.is_empty() {
                    "Everyone".into()
                } else {
                    "Everyone else".into()
                });
                result.push(ev);
            }
        }

        // Sort: non-nil due_at ascending first, then nil due_at
        result.sort_by_key(|d| (d.due_at.is_none(), d.due_at));

        // Build adhoc_current_override_count_hash for direct overrides on this assignment
        let mut adhoc_counts: HashMap<i64, usize> = HashMap::new();
        for o in direct_ovs {
            if let Some(sids) = ctx.ov_students.get(&o.id) {
                let cnt = sids
                    .iter()
                    .filter(|s| ctx.current_invited_users.contains(s))
                    .count();
                if cnt > 0 {
                    adhoc_counts.insert(o.id, cnt);
                }
            }
        }

        let has_active_direct = !direct_ovs.is_empty();
        let max_dates = 10usize;
        let total = result.len();
        let visible = total.min(max_dates);
        let hidden = total - visible;

        let due_dates_json: Vec<Value> = result[..visible]
            .iter()
            .map(|d| {
                let due_for = if let Some(cnt) = d.id.and_then(|id| adhoc_counts.get(&id).copied())
                {
                    if cnt == 1 {
                        "1 student".to_string()
                    } else {
                        format!("{cnt} students")
                    }
                } else if let Some(ref t) = d.title {
                    t.clone()
                } else if has_active_direct {
                    "Everyone else".to_string()
                } else {
                    "Everyone".to_string()
                };
                let due_at_str = format_vdd_due_at(d.due_at, now);
                let mut row = Map::new();
                row.insert("due_for".into(), Value::String(due_for));
                row.insert("due_at".into(), Value::String(due_at_str));
                if lo.include_availability_dates {
                    row.insert(
                        "unlock_at".into(),
                        Value::String(format_vdd_datetime(d.unlock_at, now)),
                    );
                    row.insert(
                        "lock_at".into(),
                        Value::String(format_vdd_datetime(d.lock_at, now)),
                    );
                }
                Value::Object(row)
            })
            .collect();

        let more_message = if hidden > 0 {
            format!("and {hidden} more...")
        } else {
            String::new()
        };

        hash.insert(
            "vdd_tooltip".into(),
            json!({
                "selector": format!("{}_{}", lo.selector_prefix, lo.id),
                "link_text": "Multiple Due Dates",
                "link_href": null,
                "due_dates": due_dates_json,
                "more_message": more_message,
            }),
        );
        return Ok((hash, None, None, None));
    }

    // Single due date path: `overridden_for(user).due_at || (user_is_admin && all_due_dates[0][:due_at])`
    let first_entry = all_due_dates().into_iter().next();
    let overridden_due = ctx.overridden_due_at(ctx.uid, &lo, &all_ovs);
    let first_due = first_entry.as_ref().and_then(|d| d.due_at);
    let eff_due = overridden_due.or_else(|| if ctx.user_is_admin { first_due } else { None });
    let (eff_unlock, eff_lock) = if lo.include_availability_dates && eff_due.is_some() {
        let ov_u = ctx.overridden_unlock_at(ctx.uid, &lo, &all_ovs, now);
        let ov_l = ctx.overridden_lock_at(ctx.uid, &lo, &all_ovs);
        (
            ov_u.or_else(|| first_entry.as_ref().and_then(|d| d.unlock_at)),
            ov_l.or_else(|| first_entry.as_ref().and_then(|d| d.lock_at)),
        )
    } else {
        (None, None)
    };
    Ok((hash, eff_due, eff_unlock, eff_lock))
}

fn format_vdd_datetime(dt: Option<NaiveDateTime>, now: NaiveDateTime) -> String {
    match dt {
        Some(t) => datetime_string_event(t, now),
        None => "-".into(),
    }
}

fn format_vdd_due_at(dt: Option<NaiveDateTime>, now: NaiveDateTime) -> String {
    let Some(dt) = dt else {
        return "-".into();
    };
    if dt.hour() == 23 && dt.minute() == 59 {
        const MONTHS: [&str; 12] = [
            "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
        ];
        let mon = MONTHS[(dt.month() - 1) as usize];
        let day = dt.day();
        if dt.year() == now.year() {
            format!("{mon} {day}")
        } else {
            format!("{mon} {day}, {}", dt.year())
        }
    } else {
        datetime_string_event(dt, now)
    }
}

/// `ContextModulesController#content_tag_estimated_duration_data` (21 reqs).
async fn estimated_duration_info_action(
    call: Call,
    raw_course: String,
    lang: Option<String>,
) -> Outcome {
    super::require_web_user(&call)?;
    let course = match find_course(&call, &raw_course).await? {
        Ok(c) => c,
        Err(res) => return Ok(res),
    };
    check_english(&call, lang.as_deref(), Some(&course)).await?;

    let pool = call.ctx.app.db.default_pool();
    let me = call.ctx.login.as_ref().map(|l| l.user.id);
    let scope = GroupScope {
        users: me.into_iter().map(UserId).collect(),
        courses: vec![CourseId(course.id)],
        ..Default::default()
    };
    let mut perm = ModPerm::load(&call, scope, None, &[], &[]).await?;
    let can_read = perm
        .ask(|p| p.grants(&p.facts.courses[&CourseId(course.id)], me.map(UserId), "read"))
        .await?;
    if !can_read {
        return web_unauthorized(&call, false);
    }

    let modules_perf = perm
        .account_feature_enabled(course.account_id, "modules_perf")
        .await?;
    let mut all_tags = module_items_visible_to(pool, &mut perm, &course, me).await?;
    if modules_perf {
        if let Some(raw_mid) = call.params.get("context_module_id") {
            let mid = parse_id(raw_mid, "non-numeric context_module_id")?;
            let vis_mods = modules_visible_to(pool, &mut perm, &course, me).await?;
            if !vis_mods.iter().any(|m| m.id == mid) {
                return Ok(web_status_json(&call, StatusCode::NOT_FOUND, json!({})));
            }
            all_tags.retain(|t| t.context_module_id == Some(mid));
        }
    }

    let tag_ids: Vec<i64> = all_tags.iter().map(|t| t.id).collect();
    let mut asg_ids = Vec::new();
    let mut att_ids = Vec::new();
    let mut wp_ids = Vec::new();
    let mut disc_ids = Vec::new();
    let mut quiz_ids = Vec::new();
    for t in &all_tags {
        let Some(cid) = t.content_id else { continue };
        match t.content_type_str() {
            "Assignment" => asg_ids.push(cid),
            "Attachment" => att_ids.push(cid),
            "WikiPage" => wp_ids.push(cid),
            "DiscussionTopic" => disc_ids.push(cid),
            "Quizzes::Quiz" | "Quiz" => quiz_ids.push(cid),
            _ => {}
        }
    }
    let durs = mdb::estimated_durations_batch(
        pool,
        &tag_ids,
        &uniq_i64(asg_ids),
        &uniq_i64(att_ids),
        &uniq_i64(wp_ids),
        &uniq_i64(disc_ids),
        &uniq_i64(quiz_ids),
    )
    .await?;

    let mut tag_durs: HashMap<i64, i64> = HashMap::new();
    let mut content_durs: HashMap<(&'static str, i64), i64> = HashMap::new();
    for d in durs {
        if d.has_ym {
            return Err(Fallback("estimated_duration year/month interval"));
        }
        let secs = d.duration_secs.unwrap_or(0);
        if let Some(id) = d.content_tag_id {
            tag_durs.insert(id, secs);
        }
        if let Some(id) = d.assignment_id {
            content_durs.insert(("Assignment", id), secs);
        }
        if let Some(id) = d.attachment_id {
            content_durs.insert(("Attachment", id), secs);
        }
        if let Some(id) = d.wiki_page_id {
            content_durs.insert(("WikiPage", id), secs);
        }
        if let Some(id) = d.discussion_topic_id {
            content_durs.insert(("DiscussionTopic", id), secs);
        }
        if let Some(id) = d.quiz_id {
            content_durs.insert(("Quizzes::Quiz", id), secs);
        }
    }

    let mut info: Map<String, Value> = Map::new();
    for t in &all_tags {
        let Some(mid) = t.context_module_id else { continue };
        let ct = t.content_type_str();
        let secs = match ct {
            "Attachment" | "Assignment" | "WikiPage" | "Quizzes::Quiz" | "DiscussionTopic" => t
                .content_id
                .and_then(|cid| content_durs.get(&(ct, cid)).copied())
                .or_else(|| tag_durs.get(&t.id).copied())
                .unwrap_or(0),
            _ => tag_durs.get(&t.id).copied().unwrap_or(0),
        };
        let mins = secs / 60;
        let mod_entry = info
            .entry(mid.to_string())
            .or_insert_with(|| Value::Object(Map::new()));
        if let Value::Object(m) = mod_entry {
            m.insert(
                t.id.to_string(),
                json!({
                    "estimated_duration_minutes": mins,
                    "can_set_estimated_duration": t.can_set_estimated_duration()
                }),
            );
        }
    }

    Ok(web_json(&call, Value::Object(info)))
}

/// `ContextModulesController#content_tag_master_course_data` (43 reqs).
async fn master_course_info_action(
    call: Call,
    raw_course: String,
    lang: Option<String>,
) -> Outcome {
    super::require_web_user(&call)?;
    let course = match find_course(&call, &raw_course).await? {
        Ok(c) => c,
        Err(res) => return Ok(res),
    };
    check_english(&call, lang.as_deref(), Some(&course)).await?;

    let pool = call.ctx.app.db.default_pool();
    let me = call.ctx.login.as_ref().map(|l| l.user.id);
    let scope = GroupScope {
        users: me.into_iter().map(UserId).collect(),
        courses: vec![CourseId(course.id)],
        ..Default::default()
    };
    let mut perm = ModPerm::load(&call, scope, None, &[], &[]).await?;
    let can_read_admin = perm
        .ask(|p| {
            p.grants(
                &p.facts.courses[&CourseId(course.id)],
                me.map(UserId),
                "read_as_admin",
            )
        })
        .await?;
    if !can_read_admin {
        return web_unauthorized(&call, false);
    }

    let is_child = mdb::is_child_course(pool, course.id).await?;
    let is_master = mdb::is_master_course(pool, course.id).await?;
    if !is_child && !is_master {
        return Ok(web_json(&call, json!({})));
    }

    let modules_perf = perm
        .account_feature_enabled(course.account_id, "modules_perf")
        .await?;
    let mut all_tags = module_items_visible_to(pool, &mut perm, &course, me).await?;
    if modules_perf {
        if let Some(raw_mid) = call.params.get("context_module_id") {
            let mid = parse_id(raw_mid, "non-numeric context_module_id")?;
            let vis_mods = modules_visible_to(pool, &mut perm, &course, me).await?;
            if !vis_mods.iter().any(|m| m.id == mid) {
                return Ok(web_status_json(
                    &call,
                    StatusCode::NOT_FOUND,
                    json!({ "tag_restrictions": {} }),
                ));
            }
            all_tags.retain(|t| t.context_module_id == Some(mid));
        }
    }

    all_tags.retain(|t| {
        matches!(
            t.content_type_str(),
            "Assignment" | "Attachment" | "DiscussionTopic" | "Quizzes::Quiz" | "WikiPage"
        )
    });
    if let Some(raw_tid) = call.params.get("tag_id") {
        let tid = parse_id(raw_tid, "non-numeric tag_id")?;
        all_tags.retain(|t| t.id == tid);
    }

    let tag_ids: Vec<i64> = all_tags.iter().map(|t| t.id).collect();
    let mut restrictions = Map::new();
    if !tag_ids.is_empty() {
        let rows = if is_child {
            mdb::fetch_module_item_restrictions_for_child(pool, &tag_ids).await?
        } else {
            mdb::fetch_module_item_restrictions_for_master(pool, &tag_ids).await?
        };
        let mut seen = HashSet::new();
        for (tid, raw) in rows {
            seen.insert(tid);
            let parsed = parse_restrictions_yaml(raw.as_deref())?;
            restrictions.insert(tid.to_string(), parsed);
        }
        if !is_child {
            for tid in &tag_ids {
                if !seen.contains(tid) {
                    restrictions.insert(tid.to_string(), Value::Object(Map::new()));
                }
            }
        }
    }

    Ok(web_json(&call, json!({ "tag_restrictions": restrictions })))
}

fn parse_restrictions_yaml(raw: Option<&str>) -> Result<Value, Fallback> {
    let Some(text) = raw.filter(|s| !s.trim().is_empty()) else {
        return Ok(Value::Object(Map::new()));
    };
    let val = canvas_core::yaml::decode(text)
        .map_err(|_| Fallback("master_course restrictions yaml"))?;
    match val {
        canvas_core::yaml::Value::Nil => Ok(Value::Object(Map::new())),
        canvas_core::yaml::Value::Hash(pairs)
        | canvas_core::yaml::Value::HashWithIndifferentAccess(pairs) => {
            let mut m = Map::new();
            for (k, v) in pairs {
                let ks = match k {
                    canvas_core::yaml::Value::Symbol(s) | canvas_core::yaml::Value::Str(s) => s,
                    _ => return Err(Fallback("master_course restriction non-string key")),
                };
                let jv = match v {
                    canvas_core::yaml::Value::Bool(b) => Value::Bool(b),
                    canvas_core::yaml::Value::Nil => Value::Null,
                    canvas_core::yaml::Value::Str(s) => Value::String(s),
                    canvas_core::yaml::Value::Int(n) => Value::from(n),
                    _ => return Err(Fallback("master_course restriction value type")),
                };
                m.insert(ks, jv);
            }
            Ok(Value::Object(m))
        }
        _ => Err(Fallback("master_course restrictions not a hash")),
    }
}

/// `ContextModulesController#content_tag_prerequisites_needing_finishing` (14 reqs).
async fn prerequisites_action(
    call: Call,
    raw_course: String,
    raw_module: String,
    code: String,
    lang: Option<String>,
) -> Outcome {
    super::require_web_user(&call)?;
    let course = match find_course(&call, &raw_course).await? {
        Ok(c) => c,
        Err(res) => return Ok(res),
    };
    check_english(&call, lang.as_deref(), Some(&course)).await?;
    let module_id = parse_id(&raw_module, "non-numeric context_module_id")?;

    let (asset_type, asset_id) = parse_asset_string(&code)?;
    if asset_id == 0 {
        return Ok(call.error(ApiError::NotFound));
    }

    let pool = call.ctx.app.db.default_pool();
    let me = call.ctx.login.as_ref().map(|l| l.user.id);
    let active_mods = mdb::course_modules(pool, course.id, false).await?;
    let Some(cm) = active_mods.iter().find(|m| m.id == module_id) else {
        return Ok(call.error(ApiError::NotFound));
    };

    let Some(uid) = me else {
        return Ok(web_json(&call, json!({})));
    };
    let all_mod_ids: Vec<i64> = active_mods.iter().map(|m| m.id).collect();
    let scope = GroupScope {
        users: vec![UserId(uid)],
        courses: vec![CourseId(course.id)],
        ..Default::default()
    };
    let mut perm = ModPerm::load(&call, scope, None, &all_mod_ids, &[]).await?;
    let now = call.ctx.clock.now_naive();
    let Some(prog) = super::progression::evaluate_for(pool, &mut perm, &course, cm, uid, now).await?
    else {
        return Ok(web_json(&call, json!({})));
    };

    let active_tags = mdb::context_module_tags_for_modules(pool, &all_mod_ids, false).await?;
    let tag = if asset_type == "ContentTag" {
        active_tags.iter().find(|t| t.id == asset_id)
    } else {
        active_tags.iter().find(|t| {
            t.context_module_id == Some(module_id)
                && t.content_id == Some(asset_id)
                && t.content_type_str() == asset_type
        })
    };

    let cur_pos = prog.current_position.unwrap_or(0);
    if prog.workflow_state == "locked" {
        // Walk prerequisite chain of active modules with lower position
        let mut prev_mods: Vec<&mdb::ContextModuleRow> = active_mods
            .iter()
            .filter(|m| m.position.unwrap_or(0) < cm.position.unwrap_or(0))
            .collect();
        prev_mods.reverse();
        let mut prereq_ids: Vec<i64> = mdb::parse_prerequisites(cm.prerequisites.as_deref())
            .map_err(|_| Fallback("prerequisites yaml"))?
            .into_iter()
            .filter(|p| p.kind == "context_module")
            .map(|p| p.id)
            .collect();
        let mut valid_prev = Vec::new();
        for m in prev_mods {
            if prereq_ids.contains(&m.id) {
                valid_prev.push(m);
                let mp = mdb::parse_prerequisites(m.prerequisites.as_deref())
                    .map_err(|_| Fallback("prerequisites yaml"))?;
                prereq_ids.extend(
                    mp.into_iter()
                        .filter(|p| p.kind == "context_module")
                        .map(|p| p.id),
                );
            }
        }
        valid_prev.reverse();
        let mut out_mods = Vec::new();
        for m in valid_prev {
            let Some(mp) =
                super::progression::evaluate_for(pool, &mut perm, &course, m, uid, now).await?
            else {
                continue;
            };
            if mp.workflow_state == "completed" {
                continue;
            }
            let pres = prereqs_needing_finishing(course.id, m, &mp, &active_tags, None)?;
            out_mods.push(json!({
                "id": m.id,
                "name": m.name,
                "prerequisites": pres,
                "locked": mp.workflow_state == "locked",
            }));
        }
        return Ok(web_json(&call, json!({ "locked": true, "modules": out_mods })));
    }

    if cm.require_sequential_progress == Some(true)
        && tag.and_then(|t| t.position).is_some_and(|tp| cur_pos < tp)
    {
        let pres = prereqs_needing_finishing(course.id, cm, &prog, &active_tags, tag)?;
        return Ok(web_json(&call, json!({
            "locked": true,
            "modules": [{
                "id": cm.id,
                "name": cm.name,
                "prerequisites": pres,
                "locked": false,
            }]
        })));
    }

    Ok(web_json(&call, json!({ "locked": false })))
}

fn prereqs_needing_finishing(
    course_id: i64,
    cm: &mdb::ContextModuleRow,
    prog: &mdb::ProgressionRow,
    all_tags: &[mdb::ContentTagRow],
    before_tag: Option<&mdb::ContentTagRow>,
) -> Result<Vec<Value>, Fallback> {
    let reqs = mdb::parse_completion_requirements(cm.completion_requirements.as_deref())
        .map_err(|_| Fallback("completion_requirements yaml"))?;
    let met = mdb::parse_requirements_met(prog.requirements_met.as_deref())
        .map_err(|_| Fallback("requirements_met yaml"))?;
    let cur_pos = prog.current_position.unwrap_or(0);
    let mut out = Vec::new();
    for tag in all_tags.iter().filter(|t| t.context_module_id == Some(cm.id)) {
        let Some(req) = reqs.iter().find(|r| r.id == tag.id) else {
            continue;
        };
        if met.iter().any(|m| m.id == req.id && m.kind == req.kind) {
            continue;
        }
        if let Some(bt) = before_tag {
            if tag.position.unwrap_or(0) > bt.position.unwrap_or(0) {
                continue;
            }
        }
        let mut req_map = Map::new();
        req_map.insert("id".into(), req.id.into());
        req_map.insert("type".into(), req.kind.clone().into());
        if let Some(ms) = req.min_score {
            req_map.insert("min_score".into(), float_or_null(Some(ms)));
        }
        if let Some(mp) = req.min_percentage {
            req_map.insert("min_percentage".into(), float_or_null(Some(mp)));
        }
        let desc = requirement_description(req);
        let available = prog.workflow_state != "locked"
            && (cm.require_sequential_progress != Some(true)
                || tag.position.unwrap_or(0) <= cur_pos);
        out.push(json!({
            "url": format!("/courses/{}/modules/items/{}", course_id, tag.id),
            "id": tag.id,
            "context_module_id": cm.id,
            "title": tag.title,
            "requirement": Value::Object(req_map),
            "requirement_description": desc,
            "available": available,
        }));
    }
    Ok(out)
}

fn requirement_description(req: &mdb::CompletionRequirement) -> Value {
    match req.kind.as_str() {
        "must_view" => Value::String("must view the page".into()),
        "must_mark_done" => Value::String("must mark as done".into()),
        "must_contribute" => Value::String("must contribute to the page".into()),
        "must_submit" => Value::String("must submit the assignment".into()),
        "min_score" => {
            let s = req.min_score.map(format_ruby_float).unwrap_or_default();
            Value::String(format!("must score at least a {s}"))
        }
        "min_percentage" => {
            let s = req.min_score.map(format_ruby_float).unwrap_or_default();
            Value::String(format!("must score at least a {s}%"))
        }
        _ => Value::Null,
    }
}

fn format_ruby_float(f: f64) -> String {
    if f.fract() == 0.0 {
        format!("{f:.1}")
    } else {
        format!("{f}")
    }
}

fn parse_asset_string(code: &str) -> Result<(&'static str, i64), Fallback> {
    let Some(idx) = code.rfind('_') else {
        return Err(Fallback("invalid asset_string"));
    };
    let (prefix, id_str) = (&code[..idx], &code[idx + 1..]);
    let id: i64 = id_str.parse().unwrap_or(0);
    let typ = match prefix {
        "content_tag" => "ContentTag",
        "assignment" => "Assignment",
        "attachment" => "Attachment",
        "wiki_page" => "WikiPage",
        "discussion_topic" => "DiscussionTopic",
        "quizzes:quiz" | "quiz" => "Quizzes::Quiz",
        _ => return Err(Fallback("unknown asset_string type")),
    };
    Ok((typ, id))
}

fn expects_submission(submission_types: Option<&str>) -> bool {
    let Some(st) = submission_types else {
        return false;
    };
    let types: Vec<&str> = st.split(',').filter(|s| !s.is_empty()).collect();
    if types.is_empty() {
        return false;
    }
    !types
        .iter()
        .all(|t| matches!(*t, "none" | "not_graded" | "on_paper" | "wiki_page"))
}

fn float_or_null(v: Option<f64>) -> Value {
    match v {
        Some(f) => serde_json::Number::from_f64(f)
            .map(Value::Number)
            .unwrap_or(Value::Null),
        None => Value::Null,
    }
}
