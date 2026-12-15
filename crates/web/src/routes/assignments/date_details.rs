//! `LearningObjectDatesController#{show,update,convert_tag_overrides_to_adhoc_overrides}`
//! for assignments, wiki pages, discussion topics, and quizzes.

use std::collections::{HashMap, HashSet};

use axum::extract::{Path, Request, State};
use axum::http::StatusCode;
use axum::response::Response;
use canvas_db::assignments_store as store;
use canvas_db::serializer_assignment_rows as adb;
use canvas_policy::coursework_facts::CourseworkScope;
use canvas_policy::enrollment_facts::GroupScope;
use canvas_policy::ids::{AccountId, CourseId, UserId};
use canvas_policy::wiki_page::{WikiScope, load_wiki};
use canvas_policy::Policy;
use canvas_serializers::assignment::{AssignmentNeed, AssignmentRows, AssignmentView};
use chrono::NaiveDateTime;
use serde_json::{Map, Value, json};

use super::super::courses::{
    Outcome, accept_language, english, english_context, find_course, require_user, ruby_array, unauthorized, view,
};
use super::{
    CwPerm, all_day_interpretation, encryption_key, fancy_midnight, has_str, jwt_encryption_key,
    param_to_bool, parse_id, strip_json,
};
use crate::AppState;
use crate::api::{self, ApiError, Call, Fallback, Page, Param};

pub async fn show_assignment(
    State(app): State<AppState>,
    Path((course, asg)): Path<(String, String)>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve(app, req, move |call| async move {
        let locale = crate::api::locale::course_locale_for(&call, &course).await?;
        let res = show_assignment_action(call, course, asg, lang).await?;
        crate::api::locale::localized(res, locale.as_deref()).await
    })
    .await
}

pub async fn show_page(
    State(app): State<AppState>,
    Path((course, url_or_id)): Path<(String, String)>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve(app, req, move |call| show_page_action(call, course, url_or_id, lang)).await
}

pub async fn show_discussion(
    State(app): State<AppState>,
    Path((course, topic)): Path<(String, String)>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve(app, req, move |call| show_discussion_action(call, course, topic, lang)).await
}

pub async fn show_quiz(
    State(app): State<AppState>,
    Path((course, quiz)): Path<(String, String)>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve(app, req, move |call| show_quiz_action(call, course, quiz, lang)).await
}

pub async fn update_assignment(
    State(app): State<AppState>,
    Path((course, asg)): Path<(String, String)>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve_json(app, req, move |call| update_assignment_action(call, course, asg, lang)).await
}

pub async fn update_page(
    State(app): State<AppState>,
    Path((course, url_or_id)): Path<(String, String)>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve_json(app, req, move |call| update_page_action(call, course, url_or_id, lang)).await
}

pub async fn update_discussion(
    State(app): State<AppState>,
    Path((course, topic)): Path<(String, String)>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve_json(app, req, move |call| update_discussion_action(call, course, topic, lang, DiscussionAction::Rest)).await
}

/// `update_ungraded_discussion`: the date details update for a topic with only
/// `assignment_overrides` in its params.
pub(crate) async fn update_discussion_overrides(call: Call, course_id: i64, topic_id: i64) -> Outcome {
    update_discussion_action(call, course_id.to_string(), topic_id.to_string(), None, DiscussionAction::SaveTopic).await
}

/// GraphQL saves the topic and overrides in a single transaction. Check
/// the override batch before any writes to preserve rollback on failure.
pub(crate) async fn validate_discussion_overrides(call: Call, course_id: i64, topic_id: i64) -> Outcome {
    update_discussion_action(call, course_id.to_string(), topic_id.to_string(), None, DiscussionAction::ValidateTopic).await
}

/// The checks `update_discussion_overrides` makes on its `assignment_overrides`,
/// for a topic not created yet: nothing is written.
pub(crate) async fn check_new_topic_overrides(
    call: &Call,
    course_id: i64,
) -> Result<(), Fallback> {
    let pool = call.ctx.app.db.default_pool();
    let me = call.ctx.login.as_ref().expect("require_user").user.id;
    let sec_ids = store::active_course_section_ids(pool, course_id).await?;
    let scope = GroupScope {
        users: vec![UserId(me)],
        courses: vec![CourseId(course_id)],
        course_sections: sec_ids,
        ..Default::default()
    };
    let mut perm = CwPerm::load(call, &scope, &CourseworkScope::default()).await?;
    super::overrides::try_prepare_sync_object_overrides(
        pool,
        course_id,
        vec![],
        None,
        false,
        false,
        call.params.value("assignment_overrides"),
        &mut perm,
        me,
        &super::overrides::ZoneNow::of(&call.ctx).await?,
    )
    .await?
    .map_err(|_| Fallback("graphql topic sync_overrides validation"))?;
    Ok(())
}

/// `quiz[assignment_overrides]` for `Quizzes::QuizzesController#update`: planned
/// before the quiz saves (`prepare_assignment_overrides_for_batch_update`) and
/// applied after it (`perform_batch_update_assignment_overrides`).
pub(crate) struct QuizOverrideBatch(super::overrides::PreparedOverrideSync);

impl QuizOverrideBatch {
    pub(crate) async fn closed_grading_period_error(
        &self,
        pool: &canvas_db::PgPool,
        periods: &[canvas_db::quizzes_store::GradingPeriodRow],
        now: NaiveDateTime,
    ) -> Result<Option<&'static str>, Fallback> {
        self.0.closed_grading_period_error(pool, periods, now).await
    }


    /// `@overrides_affected`
    pub(crate) fn affected_count(&self) -> usize {
        self.0.affected_count()
    }

    /// `assignment_overrides_due_date_ok?(prepared_batch)` once a due date is
    /// required: no batch row, and no other override of the assignment that is
    /// not deleted, overrides the due date to blank.
    pub(crate) async fn sis_due_dates_ok(&self, pool: &canvas_db::PgPool, assignment_id: i64) -> Result<bool, Fallback> {
        let (ids, rows) = self.0.sis_due_rows();
        if rows.iter().any(|(overridden, due)| *overridden && due.is_none()) {
            return Ok(false);
        }
        Ok(!store::assignment_has_blank_due_override(pool, assignment_id, &ids).await?)
    }
}

pub(crate) async fn prepare_quiz_override_batch(
    call: &Call,
    course_id: i64,
    quiz_id: i64,
    group_category_id: Option<i64>,
    raw: Option<&Param>,
) -> Result<QuizOverrideBatch, Fallback> {
    let pool = call.ctx.app.db.default_pool();
    let me = call.ctx.login.as_ref().expect("require_user").user.id;
    let sec_ids = store::active_course_section_ids(pool, course_id).await?;
    let scope = GroupScope {
        users: vec![UserId(me)],
        courses: vec![CourseId(course_id)],
        course_sections: sec_ids,
        ..Default::default()
    };
    let mut perm = CwPerm::load(call, &scope, &CourseworkScope::default()).await?;
    let module_ids = store::context_module_ids_for_content(pool, "Quizzes::Quiz", quiz_id).await?;
    let existing = store::active_overrides_for_object_with_modules(pool, "quiz_id", quiz_id, &module_ids).await?;
    let plan = super::overrides::try_prepare_sync_object_overrides(
        pool, course_id, existing, group_category_id, true, false, raw, &mut perm, me,
        &super::overrides::ZoneNow::of(&call.ctx).await?,
    )
    .await?
    .map_err(|_| Fallback("quizzes sync_overrides validation"))?;
    Ok(QuizOverrideBatch(plan))
}

/// `update_quiz_and_assignment_versions` then the batch: the overrides carry
/// the saved quiz's and assignment's version numbers.
pub(crate) async fn apply_quiz_override_batch(
    pool: &canvas_db::PgPool,
    course_id: i64,
    root_account_id: i64,
    quiz_id: i64,
    batch: &QuizOverrideBatch,
    now: NaiveDateTime,
) -> Result<usize, Fallback> {
    let quiz = store::find_course_quiz(pool, course_id, quiz_id).await?.ok_or(Fallback("quiz override batch quiz"))?;
    let asg = match quiz.assignment_id {
        Some(aid) => store::find_active_assignment_meta(pool, course_id, aid).await?,
        None => None,
    };
    let target = store::OverrideObjectTarget::Quiz {
        id: quiz.id,
        version: quiz.version_number.unwrap_or(0),
        assignment_id: quiz.assignment_id,
        assignment_version: asg.as_ref().map(|a| a.version_number.unwrap_or(0)),
    };
    let (applied, saves) = super::overrides::apply_sync_object_overrides(pool, Some(root_account_id), target, &batch.0, now).await?;
    // `default_values` restamps both versions on every save, updates and
    // destroys included
    let saved: Vec<i64> = batch.0.to_update.iter().map(|(id, _, _)| *id).chain(batch.0.to_delete.iter().copied()).collect();
    store::stamp_override_versions(
        pool,
        &saved,
        quiz.version_number.unwrap_or(0),
        asg.as_ref().map(|a| a.version_number.unwrap_or(0)),
    )
    .await?;
    super::overrides::write_override_versions(pool, &saves, now).await?;
    if let Some(asg) = asg.filter(|_| !saves.is_empty()) {
        let overrides = canvas_db::quizzes_store::active_overrides_for_quizzes(pool, &[quiz_id], &[asg.id]).await?;
        for save in saves {
            let due = overrides.iter().find(|ov| ov.id == save.id).and_then(|ov| ov.due_at);
            if let Some(d) = due.filter(|d| *d > now && asg.workflow_state == "published") {
                canvas_db::checkpoint_writes::upsert_override_smart_alert(pool, save.id, d, root_account_id, now).await?;
            } else {
                canvas_db::checkpoint_writes::delete_override_smart_alert(pool, save.id).await?;
            }
        }
    }
    Ok(applied)
}

pub async fn update_quiz(
    State(app): State<AppState>,
    Path((course, quiz)): Path<(String, String)>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve_json(app, req, move |call| update_quiz_action(call, course, quiz, lang)).await
}

pub async fn convert_tag_overrides_assignment(
    State(app): State<AppState>,
    Path((course, asg)): Path<(String, String)>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve_json(app, req, move |call| {
        convert_tag_overrides_assignment_action(call, course, asg, lang)
    })
    .await
}

pub async fn convert_tag_overrides_discussion(
    State(app): State<AppState>,
    Path((course, topic)): Path<(String, String)>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve_json(app, req, move |call| {
        convert_tag_overrides_discussion_action(call, course, topic, lang)
    })
    .await
}

pub async fn convert_tag_overrides_page(
    State(app): State<AppState>,
    Path((course, url_or_id)): Path<(String, String)>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve_json(app, req, move |call| {
        convert_tag_overrides_page_action(call, course, url_or_id, lang)
    })
    .await
}

pub async fn convert_tag_overrides_quiz(
    State(app): State<AppState>,
    Path((course, quiz)): Path<(String, String)>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve_json(app, req, move |call| {
        convert_tag_overrides_quiz_action(call, course, quiz, lang)
    })
    .await
}

fn fmt_time(dt: Option<NaiveDateTime>) -> Value {
    match dt {
        Some(t) => Value::String(t.format("%Y-%m-%dT%H:%M:%SZ").to_string()),
        None => Value::Null,
    }
}

async fn check_wiki_page_manage_assign_to(
    call: &Call,
    course_id: i64,
    wiki_id: i64,
    page_id: i64,
    me: Option<i64>,
) -> Result<bool, Fallback> {
    let app = &call.ctx.app;
    let pool = app.db.default_pool();
    let site_admin = crate::site_admin::id(&call.ctx).await?;
    let wscope = WikiScope {
        users: me.map(UserId).into_iter().collect(),
        accounts: vec![AccountId(site_admin), AccountId(call.ctx.domain_root_account.id)],
        courses: vec![CourseId(course_id)],
        wikis: vec![wiki_id],
        wiki_pages: vec![page_id],
        ..Default::default()
    };
    let facts = load_wiki(pool, &wscope).await?;
    let mut flags = crate::policy_flags::PolicyFlags::new(&app.flags);
    let env = canvas_flags::Env {
        pool,
        registry: &app.flags,
        site_admin_id: Some(site_admin),
        domain_root_account_id: Some(call.ctx.domain_root_account.id),
        local: app.test_mode,
    };
    let now = call.ctx.clock.now_naive();
    let allowed = flags
        .settle(&env, |features| {
            let p = Policy::new(&facts, features, now);
            facts
                .wiki
                .wiki_pages
                .get(&page_id)
                .is_some_and(|wp| p.grants(wp, me.map(UserId), "manage_assign_to"))
        })
        .await?;
    Ok(allowed)
}

/// Parse blueprint child content restrictions for `due_dates` and `availability_dates`.
fn blueprint_date_locks(raw_restrictions: Option<&str>) -> Vec<Value> {
    let Some(raw) = raw_restrictions else {
        return vec![];
    };
    let Ok(pairs) = adb::parse_yaml_hash(Some(raw)) else {
        return vec![];
    };
    let mut locks = Vec::new();
    for (k, v) in pairs {
        let key = k.trim_start_matches(':');
        if matches!(key, "due_dates" | "availability_dates") {
            if matches!(v, adb::SimpleVal::Bool(true)) {
                locks.push(Value::String(key.to_string()));
            }
        }
    }
    locks
}

/// Match `Api::V1::LearningObjectDates#blueprint_date_locks_json(learning_object)`.
/// Emits `Some(vec)` (possibly empty) whenever `learning_object.is_child_content?` is true.
async fn blueprint_date_locks_for_migration_id(
    pool: &canvas_db::PgPool,
    migration_id: Option<&str>,
) -> Result<Option<Vec<Value>>, Fallback> {
    let Some(mid) = migration_id.filter(|m| m.starts_with("mastercourse_")) else {
        return Ok(None);
    };
    let raw = store::master_course_restrictions_by_migration_id(pool, mid).await?;
    Ok(Some(blueprint_date_locks(raw.as_deref())))
}

/// `DatesOverridable#visible_to_everyone`:
/// `course_overrides? || (!only_visible_to_overrides && !is_section_specific && (module_ids.empty? || modules_without_overrides?))`.
fn compute_visible_to_everyone(
    only_visible_to_overrides: bool,
    is_section_specific: bool,
    module_ids: &[i64],
    overrides: &[adb::AssignmentOverride],
) -> bool {
    let has_course_override = overrides.iter().any(|o| {
        o.workflow_state == "active"
            && o.context_module_id.is_none()
            && o.set_type.as_deref() == Some("Course")
    });
    if has_course_override {
        return true;
    }
    if only_visible_to_overrides || is_section_specific {
        return false;
    }
    if module_ids.is_empty() {
        return true;
    }
    let mods_with_ov: HashSet<i64> = overrides
        .iter()
        .filter(|o| o.workflow_state == "active")
        .filter_map(|o| o.context_module_id)
        .collect();
    module_ids.iter().any(|mid| !mods_with_ov.contains(mid))
}

/// Serialize a list of `AssignmentOverride` rows with `include_names: true` plus optional
/// `sub_assignment_due_dates` and `peer_review_dates`, matching `LearningObjectDatesController#show`.
async fn render_date_details_overrides(
    call: &Call,
    course_id: i64,
    overrides: &[adb::AssignmentOverride],
    visible_users: &HashSet<i64>,
    perm: &mut CwPerm<'_>,
    me: Option<i64>,
    include_names: bool,
    include_child_due_dates: bool,
    include_child_peer_review_dates: bool,
) -> Result<Vec<Value>, Fallback> {
    let pool = call.ctx.app.db.default_pool();
    if overrides.is_empty() {
        return Ok(vec![]);
    }

    let ov_ids: Vec<i64> = overrides.iter().map(|o| o.id).collect();
    let ov_students = adb::override_students(pool, &ov_ids).await?;
    let mut students_by_ov: HashMap<i64, Vec<i64>> = HashMap::new();
    let mut all_sids: Vec<i64> = Vec::new();
    for os in ov_students {
        if visible_users.contains(&os.user_id) {
            students_by_ov.entry(os.assignment_override_id).or_default().push(os.user_id);
            all_sids.push(os.user_id);
        }
    }
    all_sids.sort();
    all_sids.dedup();
    let user_names: HashMap<i64, Option<String>> = if include_names {
        store::user_names_by_ids(pool, &all_sids)
            .await?
            .into_iter()
            .collect()
    } else {
        HashMap::new()
    };

    let mod_ids: Vec<i64> = if include_names {
        overrides.iter().filter_map(|o| o.context_module_id).collect()
    } else {
        vec![]
    };
    let mod_names: HashMap<i64, Option<String>> = if include_names {
        store::context_module_names_by_ids(pool, &mod_ids)
            .await?
            .into_iter()
            .collect()
    } else {
        HashMap::new()
    };

    let sec_ids: Vec<i64> = overrides
        .iter()
        .filter(|o| o.set_type.as_deref() == Some("CourseSection"))
        .filter_map(|o| o.set_id)
        .collect();
    let sec_names: HashMap<i64, String> = store::section_names_by_ids(pool, &sec_ids)
        .await?
        .into_iter()
        .collect();

    let grp_ids: Vec<i64> = overrides
        .iter()
        .filter(|o| o.set_type.as_deref() == Some("Group"))
        .filter_map(|o| o.set_id)
        .collect();
    let groups: HashMap<i64, store::GroupLookup> = store::groups_by_ids(pool, &grp_ids)
        .await?
        .into_iter()
        .map(|g| (g.id, g))
        .collect();

    let children = if include_child_due_dates || include_child_peer_review_dates {
        store::child_overrides_for_parents(pool, &ov_ids).await?
    } else {
        vec![]
    };
    let mut children_by_parent: HashMap<i64, Vec<&store::ChildOverrideInfo>> = HashMap::new();
    for ch in &children {
        children_by_parent.entry(ch.parent_override_id).or_default().push(ch);
    }

    // Check non-collaborative group read permissions if any exist.
    let mut readable_non_collab: HashSet<i64> = HashSet::new();
    let non_collab_ids: Vec<i64> = groups
        .values()
        .filter(|g| g.non_collaborative)
        .map(|g| g.id)
        .collect();
    if !non_collab_ids.is_empty() {
        let gscope = GroupScope {
            users: me.map(UserId).into_iter().collect(),
            courses: vec![CourseId(course_id)],
            groups: non_collab_ids.clone(),
            ..Default::default()
        };
        let mut gperm = CwPerm::load(call, &gscope, &CourseworkScope::default()).await?;
        readable_non_collab = gperm
            .ask(|p| {
                non_collab_ids
                    .iter()
                    .copied()
                    .filter(|gid| {
                        p.facts
                            .group_facts
                            .groups
                            .get(gid)
                            .is_some_and(|pg| p.grants(pg, me.map(UserId), "read"))
                    })
                    .collect()
            })
            .await?;
    }
    let _ = perm;

    let mut out = Vec::with_capacity(overrides.len());
    for o in overrides {
        let mut m = Map::new();
        m.insert("id".into(), o.id.into());
        m.insert("title".into(), o.title.clone().into());
        m.insert("unassign_item".into(), o.unassign_item.into());
        if let Some(pid) = o.parent_override_id {
            m.insert("parent_override_id".into(), pid.into());
        }
        if let Some(aid) = o.assignment_id {
            m.insert("assignment_id".into(), aid.into());
        }
        if let Some(qid) = o.quiz_id {
            m.insert("quiz_id".into(), qid.into());
        }
        if let Some(cmid) = o.context_module_id {
            m.insert("context_module_id".into(), cmid.into());
        }
        if let Some(dtid) = o.discussion_topic_id {
            m.insert("discussion_topic_id".into(), dtid.into());
        }
        if let Some(wpid) = o.wiki_page_id {
            m.insert("wiki_page_id".into(), wpid.into());
        }
        if let Some(attid) = o.attachment_id {
            m.insert("attachment_id".into(), attid.into());
        }
        if o.due_at_overridden {
            m.insert("due_at".into(), fmt_time(o.due_at));
            m.insert("all_day".into(), o.all_day.map_or(Value::Null, Value::Bool));
            m.insert(
                "all_day_date".into(),
                o.all_day_date
                    .map_or(Value::Null, |d| Value::String(d.format("%Y-%m-%d").to_string())),
            );
        }
        if o.unlock_at_overridden {
            m.insert("unlock_at".into(), fmt_time(o.unlock_at));
        }
        if o.lock_at_overridden {
            m.insert("lock_at".into(), fmt_time(o.lock_at));
        }
        if include_names {
            if let Some(cmid) = o.context_module_id {
                if let Some(name) = mod_names.get(&cmid) {
                    m.insert(
                        "context_module_name".into(),
                        name.clone().map_or(Value::Null, Value::String),
                    );
                }
            }
        }

        match o.set_type.as_deref() {
            Some("ADHOC") => {
                let sids = students_by_ov.get(&o.id).cloned().unwrap_or_default();
                let students: Option<Vec<Value>> = if include_names {
                    Some(
                        sids.iter()
                            .map(|uid| {
                                json!({
                                    "id": uid,
                                    "name": user_names.get(uid).and_then(|n| n.as_deref()),
                                })
                            })
                            .collect(),
                    )
                } else {
                    None
                };
                m.insert(
                    "student_ids".into(),
                    Value::Array(sids.into_iter().map(Value::from).collect()),
                );
                if let Some(students) = students {
                    m.insert("students".into(), Value::Array(students));
                }
            }
            Some("Group") => {
                let Some(gid) = o.set_id else {
                    return Err(Fallback::nil_method("non_collaborative?"));
                };
                let Some(g) = groups.get(&gid) else {
                    return Err(Fallback::nil_method("non_collaborative?"));
                };
                m.insert("group_id".into(), gid.into());
                m.insert("non_collaborative".into(), g.non_collaborative.into());
                m.insert(
                    "group_category_id".into(),
                    g.group_category_id.map_or(Value::Null, Value::from),
                );
                m.insert("title".into(), g.name.clone().map_or(Value::Null, Value::String));
                if g.non_collaborative && !readable_non_collab.contains(&gid) {
                    m.shift_remove("title");
                }
            }
            Some("CourseSection") => {
                let Some(sid) = o.set_id else {
                    return Err(Fallback::nil_method("name"));
                };
                let Some(sname) = sec_names.get(&sid) else {
                    return Err(Fallback::nil_method("name"));
                };
                m.insert("course_section_id".into(), sid.into());
                m.insert("title".into(), sname.clone().into());
            }
            Some("Course") => {
                m.insert("course_id".into(), o.set_id.into());
            }
            Some("Noop") => {
                m.insert("noop_id".into(), o.set_id.into());
            }
            _ => {}
        }

        if include_child_due_dates {
            let subs: Vec<Value> = children_by_parent
                .get(&o.id)
                .map(|list| {
                    list.iter()
                        .map(|ch| {
                            json!({
                                "sub_assignment_tag": ch.sub_assignment_tag,
                                "due_at": fmt_time(ch.due_at),
                            })
                        })
                        .collect()
                })
                .unwrap_or_default();
            m.insert("sub_assignment_due_dates".into(), Value::Array(subs));
        }

        if include_child_peer_review_dates {
            // Rails `.index_by(&:parent_override_id)` keeps the last active child override for parent_override_id.
            let pr_ov = children_by_parent.get(&o.id).and_then(|list| list.last().copied());
            let pr_val = match pr_ov {
                Some(ch) => json!({
                    "id": ch.id,
                    "due_at": fmt_time(ch.due_at),
                    "unlock_at": fmt_time(ch.unlock_at),
                    "lock_at": fmt_time(ch.lock_at),
                }),
                None => Value::Null,
            };
            m.insert("peer_review_dates".into(), pr_val);
        }

        out.push(Value::Object(m));
    }
    Ok(out)
}

async fn load_visible_users_for_course(
    call: &Call,
    course_id: i64,
    me: Option<i64>,
    now: NaiveDateTime,
) -> Result<HashSet<i64>, Fallback> {
    let Some(uid) = me else {
        return Ok(HashSet::new());
    };
    let pool = call.ctx.app.db.default_pool();
    let need = AssignmentNeed {
        course: Some(course_id),
        viewer: Some(uid),
        ..AssignmentNeed::default()
    };
    let rows = AssignmentRows::load(pool, &need, call.ctx.domain_root_account.id, now).await?;
    let (gscope, cw_scope) = rows.policy_scopes(Some(uid), call.ctx.domain_root_account.id);
    let mut perm = CwPerm::load(call, &gscope, &cw_scope).await?;
    let enc_key = encryption_key(call)?.to_string();
    let jwt_key = jwt_encryption_key()?;
    let vis = perm
        .ask(|p| {
            let v = view(call, p, &rows.base);
            let av = AssignmentView {
                view: &v,
                rows: &rows,
                encryption_key: &enc_key,
                jwt_key,
            };
            super::overrides::visible_user_ids_for(&av, course_id, uid)
        })
        .await?;
    Ok(vis)
}

async fn build_assignment_date_details_response(
    call: &Call,
    course: &canvas_db::serializer_rows::Course,
    asset_id: i64,
    asset_content_type: &str,
    asset_migration_id: Option<&str>,
    asg_id: i64,
    extra_group_category_id: Option<i64>,
    graded: bool,
    route_url: &str,
) -> Outcome {
    let pool = call.ctx.app.db.default_pool();
    let me = call.ctx.login.as_ref().map(|l| l.user.id);
    let now = call.ctx.clock.now_naive();

    let Some(asg) = store::find_active_assignment_meta(pool, course.id, asg_id).await? else {
        return Ok(call.error(ApiError::NotFound));
    };

    let module_ids = if asset_content_type == "Assignment" {
        store::assignment_context_module_ids(pool, asg_id).await?
    } else {
        // Matches ActiveRecord `inverse_of`: when `overridable = asset.assignment`,
        // `assignment.discussion_topic` (or `wiki_page`) is already bound to `asset`.
        store::context_module_ids_for_content(pool, asset_content_type, asset_id).await?
    };
    let all_ovs =
        store::active_overrides_for_object_with_modules(pool, "assignment_id", asg_id, &module_ids).await?;
    let page = Page::from_params(&call.params, all_ovs.len()).ok_or(Fallback::INVALID_PAGE)?;
    let page_ovs = page.slice(&all_ovs);
    let link = page.link_header(route_url, &call.params);

    let includes = ruby_array(&call.params, "include").unwrap_or_default();
    let excludes = ruby_array(&call.params, "exclude").unwrap_or_default();

    let scope = GroupScope {
        users: me.map(UserId).into_iter().collect(),
        courses: vec![CourseId(course.id)],
        ..Default::default()
    };
    let mut perm = CwPerm::load(call, &scope, &CourseworkScope::default()).await?;
    let checkpoints_enabled = perm
        .ask(|p| p.feature_enabled(AccountId(course.account_id), "discussion_checkpoints"))
        .await?;
    let peer_review_flag =
        super::api_crud::course_feature_enabled(call, course.id, "peer_review_allocation_and_grading").await?;

    let include_child_due_dates = checkpoints_enabled && !has_str(&excludes, "child_override_due_dates");
    let include_child_pr_dates = has_str(&includes, "child_peer_review_override_dates");
    let include_peer_review = has_str(&includes, "peer_review");
    let exclude_pr_overrides = has_str(&excludes, "peer_review_overrides");

    let visible_users = load_visible_users_for_course(call, course.id, me, now).await?;
    let overrides_json = render_date_details_overrides(
        call,
        course.id,
        page_ovs,
        &visible_users,
        &mut perm,
        me,
        true,
        include_child_due_dates,
        include_child_pr_dates,
    )
    .await?;

    let mut hash = Map::new();
    hash.insert("id".into(), asset_id.into());
    hash.insert("due_at".into(), fmt_time(asg.due_at));
    hash.insert("unlock_at".into(), fmt_time(asg.unlock_at));
    hash.insert("lock_at".into(), fmt_time(asg.lock_at));
    hash.insert("only_visible_to_overrides".into(), asg.only_visible_to_overrides.into());
    hash.insert(
        "visible_to_everyone".into(),
        compute_visible_to_everyone(asg.only_visible_to_overrides, false, &module_ids, &all_ovs).into(),
    );
    let gc_id = asg.group_category_id.or(extra_group_category_id);
    hash.insert("group_category_id".into(), gc_id.map_or(Value::Null, Value::from));
    hash.insert("graded".into(), graded.into());

    if checkpoints_enabled && asg.has_sub_assignments {
        let subs = store::sub_assignments_for_parent(pool, asg_id).await?;
        let sub_ids: Vec<i64> = subs.iter().map(|s| s.id).collect();
        let can_update_subs: HashSet<i64> = if !sub_ids.is_empty() {
            let sub_cw = CourseworkScope {
                assignments: sub_ids.clone(),
                ..Default::default()
            };
            let mut sub_perm = CwPerm::load(call, &scope, &sub_cw).await?;
            sub_perm
                .ask(|p| {
                    sub_ids
                        .iter()
                        .copied()
                        .filter(|sid| {
                            p.facts
                                .coursework
                                .assignments
                                .get(sid)
                                .is_some_and(|a| p.grants(a, me.map(UserId), "update"))
                        })
                        .collect()
                })
                .await?
        } else {
            HashSet::new()
        };
        let mut cps = Vec::with_capacity(subs.len());
        for sub in subs {
            let sub_ov_json: Vec<Value> = if can_update_subs.contains(&sub.id) {
                let sub_ovs = store::direct_active_overrides_for_assignment(pool, sub.id).await?;
                render_date_details_overrides(
                    call,
                    course.id,
                    &sub_ovs,
                    &visible_users,
                    &mut perm,
                    me,
                    false,
                    false,
                    false,
                )
                .await?
            } else {
                vec![]
            };
            // `Checkpoint#overrides` serializes without a `@current_user`,
            // so a differentiation tag's title is never readable
            let sub_ov_json: Vec<Value> = sub_ov_json
                .into_iter()
                .map(|mut o| {
                    if let Some(m) = o.as_object_mut() {
                        if m.get("non_collaborative") == Some(&Value::Bool(true)) {
                            m.shift_remove("title");
                        }
                    }
                    o
                })
                .collect();
            let mut cp = Map::new();
            cp.insert("name".into(), sub.title.map_or(Value::Null, Value::String));
            cp.insert("tag".into(), sub.sub_assignment_tag.map_or(Value::Null, Value::String));
            cp.insert("points_possible".into(), json!(sub.points_possible));
            cp.insert("due_at".into(), fmt_time(sub.due_at));
            cp.insert("only_visible_to_overrides".into(), json!(sub.only_visible_to_overrides));
            cp.insert("overrides".into(), Value::Array(sub_ov_json));
            cp.insert("unlock_at".into(), fmt_time(sub.unlock_at));
            cp.insert("lock_at".into(), fmt_time(sub.lock_at));
            cps.push(Value::Object(cp));
        }
        hash.insert("checkpoints".into(), Value::Array(cps));
    }

    if include_peer_review && asg.peer_reviews && peer_review_flag && asg.submission_types.as_deref() != Some("discussion_topic") {
        if let Some(pr_sub) = store::peer_review_sub_for_parent(pool, asg_id).await? {
            let pr_all_ovs = store::all_active_overrides_for_assignment(pool, pr_sub.id).await?;
            let mut pr_obj = Map::new();
            pr_obj.insert("id".into(), pr_sub.id.into());
            pr_obj.insert("due_at".into(), fmt_time(pr_sub.due_at));
            pr_obj.insert("unlock_at".into(), fmt_time(pr_sub.unlock_at));
            pr_obj.insert("lock_at".into(), fmt_time(pr_sub.lock_at));
            pr_obj.insert("only_visible_to_overrides".into(), pr_sub.only_visible_to_overrides.into());
            pr_obj.insert(
                "visible_to_everyone".into(),
                compute_visible_to_everyone(pr_sub.only_visible_to_overrides, false, &[], &pr_all_ovs).into(),
            );
            if !exclude_pr_overrides {
                let pr_ov_json = render_date_details_overrides(
                    call,
                    course.id,
                    &pr_all_ovs,
                    &visible_users,
                    &mut perm,
                    me,
                    true,
                    false,
                    false,
                )
                .await?;
                pr_obj.insert("overrides".into(), Value::Array(pr_ov_json));
            }
            hash.insert("peer_review_sub_assignment".into(), Value::Object(pr_obj));
        }
    }

    let eff_mid = if asset_content_type == "Assignment" {
        asg.migration_id.as_deref()
    } else {
        asset_migration_id
    };
    if let Some(locks) = blueprint_date_locks_for_migration_id(pool, eff_mid).await? {
        hash.insert("blueprint_date_locks".into(), Value::Array(locks));
    }

    hash.insert("overrides".into(), Value::Array(overrides_json));
    Ok(api::with_link(call.json(Value::Object(hash)), &link))
}

async fn show_assignment_action(
    call: Call,
    raw_course: String,
    raw_asg: String,
    lang: Option<String>,
) -> Outcome {
    // the date details JSON has no translated text, so a course locale that
    // wins `infer_locale` answers as English
    let wins = crate::api::locale::course_locale_wins_for(&call, &raw_course).await?;
    if !wins {
        english(&call, lang.as_deref()).await?;
    }
    if let Some(res) = require_user(&call)? {
        return Ok(res);
    }
    let course = match find_course(&call, &raw_course).await? {
        Ok(c) => c,
        Err(res) => return Ok(res),
    };
    if !wins {
        english_context(&call, &course).await?;
    }

    let asg_id = parse_id(strip_json(&raw_asg), "assignment_id")?;
    let pool = call.ctx.app.db.default_pool();
    if store::find_active_assignment_id(pool, course.id, asg_id).await?.is_none() {
        return Ok(call.error(ApiError::NotFound));
    }

    let me = call.ctx.login.as_ref().map(|l| l.user.id);
    let now = call.ctx.clock.now_naive();
    let need = AssignmentNeed {
        course: Some(course.id),
        assignments: vec![asg_id],
        viewer: me,
        ..AssignmentNeed::default()
    };
    let rows = AssignmentRows::load(pool, &need, call.ctx.domain_root_account.id, now).await?;
    let (gscope, cw_scope) = rows.policy_scopes(me, call.ctx.domain_root_account.id);
    let mut perm = CwPerm::load(&call, &gscope, &cw_scope).await?;
    let allowed = perm
        .ask(|p| p.grants(&p.facts.coursework.assignments[&asg_id], me.map(UserId), "manage_assign_to"))
        .await?;
    if !allowed {
        return Ok(unauthorized(&call));
    }

    let route = format!("{}/api/v1/courses/{}/assignments/{}/date_details", call.origin, course.id, asg_id);
    build_assignment_date_details_response(
        &call,
        &course,
        asg_id,
        "Assignment",
        None,
        asg_id,
        None,
        true,
        &route,
    )
    .await
}

async fn show_page_action(
    call: Call,
    raw_course: String,
    raw_url: String,
    lang: Option<String>,
) -> Outcome {
    english(&call, lang.as_deref()).await?;
    if let Some(res) = require_user(&call)? {
        return Ok(res);
    }
    let course = match find_course(&call, &raw_course).await? {
        Ok(c) => c,
        Err(res) => return Ok(res),
    };
    english_context(&call, &course).await?;

    let pool = call.ctx.app.db.default_pool();
    let url_or_id = strip_json(&raw_url);
    let Some(page) = store::find_course_wiki_page(pool, course.id, url_or_id).await? else {
        return Ok(call.error(ApiError::NotFound));
    };

    let me = call.ctx.login.as_ref().map(|l| l.user.id);
    let now = call.ctx.clock.now_naive();
    let allowed = check_wiki_page_manage_assign_to(&call, course.id, page.wiki_id, page.id, me).await?;
    if !allowed {
        return Ok(unauthorized(&call));
    }
    let scope = GroupScope {
        users: me.map(UserId).into_iter().collect(),
        courses: vec![CourseId(course.id)],
        ..Default::default()
    };
    let mut perm = CwPerm::load(&call, &scope, &CourseworkScope::default()).await?;

    let page_slug = page.url.as_deref().unwrap_or(url_or_id);
    let route = format!("{}/api/v1/courses/{}/pages/{}/date_details", call.origin, course.id, page_slug);

    if let Some(asg_id) = page.assignment_id {
        // WikiPage with an associated assignment (Mastery Paths): overridable is `asset.assignment`,
        // but `graded?` is STILL `false` for `WikiPage`.
        return build_assignment_date_details_response(
            &call,
            &course,
            page.id,
            "WikiPage",
            page.migration_id.as_deref(),
            asg_id,
            None,
            false,
            &route,
        )
        .await;
    }

    let module_ids = store::context_module_ids_for_content(pool, "WikiPage", page.id).await?;
    let all_ovs =
        store::active_overrides_for_object_with_modules(pool, "wiki_page_id", page.id, &module_ids).await?;
    let pager = Page::from_params(&call.params, all_ovs.len()).ok_or(Fallback::INVALID_PAGE)?;
    let page_ovs = pager.slice(&all_ovs);
    let link = pager.link_header(&route, &call.params);

    let includes = ruby_array(&call.params, "include").unwrap_or_default();
    let excludes = ruby_array(&call.params, "exclude").unwrap_or_default();
    let checkpoints_enabled = perm
        .ask(|p| p.feature_enabled(AccountId(course.account_id), "discussion_checkpoints"))
        .await?;
    let include_child_due_dates = checkpoints_enabled && !has_str(&excludes, "child_override_due_dates");
    let include_child_pr_dates = has_str(&includes, "child_peer_review_override_dates");

    let visible_users = load_visible_users_for_course(&call, course.id, me, now).await?;
    let overrides_json = render_date_details_overrides(
        &call,
        course.id,
        page_ovs,
        &visible_users,
        &mut perm,
        me,
        true,
        include_child_due_dates,
        include_child_pr_dates,
    )
    .await?;

    let mut hash = Map::new();
    hash.insert("id".into(), page.id.into());
    hash.insert("unlock_at".into(), fmt_time(page.unlock_at));
    hash.insert("lock_at".into(), fmt_time(page.lock_at));
    hash.insert("only_visible_to_overrides".into(), page.only_visible_to_overrides.into());
    hash.insert(
        "visible_to_everyone".into(),
        compute_visible_to_everyone(page.only_visible_to_overrides, false, &module_ids, &all_ovs).into(),
    );
    hash.insert("graded".into(), false.into());
    if let Some(locks) = blueprint_date_locks_for_migration_id(pool, page.migration_id.as_deref()).await? {
        hash.insert("blueprint_date_locks".into(), Value::Array(locks));
    }
    hash.insert("overrides".into(), Value::Array(overrides_json));
    Ok(api::with_link(call.json(Value::Object(hash)), &link))
}

async fn show_discussion_action(
    call: Call,
    raw_course: String,
    raw_topic: String,
    lang: Option<String>,
) -> Outcome {
    english(&call, lang.as_deref()).await?;
    if let Some(res) = require_user(&call)? {
        return Ok(res);
    }
    let course = match find_course(&call, &raw_course).await? {
        Ok(c) => c,
        Err(res) => return Ok(res),
    };
    english_context(&call, &course).await?;

    let topic_id = parse_id(strip_json(&raw_topic), "discussion_topic_id")?;
    let pool = call.ctx.app.db.default_pool();
    let Some(topic) = store::find_course_discussion_topic(pool, course.id, topic_id).await? else {
        return Ok(call.error(ApiError::NotFound));
    };

    let me = call.ctx.login.as_ref().map(|l| l.user.id);
    let now = call.ctx.clock.now_naive();
    let scope = GroupScope {
        users: me.map(UserId).into_iter().collect(),
        courses: vec![CourseId(course.id)],
        ..Default::default()
    };
    let cw = CourseworkScope {
        discussion_topics: vec![topic.id],
        assignments: topic.assignment_id.into_iter().collect(),
        ..Default::default()
    };
    let mut perm = CwPerm::load(&call, &scope, &cw).await?;
    let allowed = perm
        .ask(|p| {
            p.facts
                .coursework
                .discussion_topics
                .get(&topic.id)
                .is_some_and(|dt| p.grants(dt, me.map(UserId), "manage_assign_to"))
        })
        .await?;
    if !allowed {
        return Ok(unauthorized(&call));
    }

    let route = format!(
        "{}/api/v1/courses/{}/discussion_topics/{}/date_details",
        call.origin, course.id, topic.id
    );
    if let Some(asg_id) = topic.assignment_id {
        return build_assignment_date_details_response(
            &call,
            &course,
            topic.id,
            "DiscussionTopic",
            topic.migration_id.as_deref(),
            asg_id,
            topic.group_category_id,
            true,
            &route,
        )
        .await;
    }

    // Ungraded discussion topic.
    let module_ids = store::context_module_ids_for_content(pool, "DiscussionTopic", topic.id).await?;
    let all_ovs =
        store::active_overrides_for_object_with_modules(pool, "discussion_topic_id", topic.id, &module_ids).await?;
    let pager = Page::from_params(&call.params, all_ovs.len()).ok_or(Fallback::INVALID_PAGE)?;
    let page_ovs = pager.slice(&all_ovs);
    let link = pager.link_header(&route, &call.params);

    let includes = ruby_array(&call.params, "include").unwrap_or_default();
    let excludes = ruby_array(&call.params, "exclude").unwrap_or_default();
    let checkpoints_enabled = perm
        .ask(|p| p.feature_enabled(AccountId(course.account_id), "discussion_checkpoints"))
        .await?;
    let include_child_due_dates = checkpoints_enabled && !has_str(&excludes, "child_override_due_dates");
    let include_child_pr_dates = has_str(&includes, "child_peer_review_override_dates");

    let visible_users = load_visible_users_for_course(&call, course.id, me, now).await?;
    let mut overrides_json = render_date_details_overrides(
        &call,
        course.id,
        page_ovs,
        &visible_users,
        &mut perm,
        me,
        true,
        include_child_due_dates,
        include_child_pr_dates,
    )
    .await?;

    if topic.is_section_specific {
        let covered: Vec<i64> = all_ovs
            .iter()
            .filter(|o| o.set_type.as_deref() == Some("CourseSection"))
            .filter_map(|o| o.set_id)
            .collect();
        let vis_rows = store::discussion_section_visibilities(pool, topic.id, &covered).await?;
        let eff_unlock = topic.unlock_at.or(topic.delayed_post_at);
        for sv in vis_rows {
            let mut m = Map::new();
            m.insert("discussion_topic_id".into(), sv.discussion_topic_id.into());
            m.insert("course_section_id".into(), sv.course_section_id.into());
            if let Some(u) = eff_unlock {
                m.insert("unlock_at".into(), fmt_time(Some(u)));
            }
            if let Some(l) = topic.lock_at {
                m.insert("lock_at".into(), fmt_time(Some(l)));
            }
            m.insert("unassign_item".into(), false.into());
            overrides_json.push(Value::Object(m));
        }
    }

    let mut hash = Map::new();
    hash.insert("id".into(), topic.id.into());
    hash.insert("unlock_at".into(), fmt_time(topic.unlock_at.or(topic.delayed_post_at)));
    hash.insert("lock_at".into(), fmt_time(topic.lock_at));
    hash.insert("only_visible_to_overrides".into(), topic.only_visible_to_overrides.into());
    hash.insert(
        "visible_to_everyone".into(),
        compute_visible_to_everyone(
            topic.only_visible_to_overrides,
            topic.is_section_specific,
            &module_ids,
            &all_ovs,
        )
        .into(),
    );
    hash.insert(
        "group_category_id".into(),
        topic.group_category_id.map_or(Value::Null, Value::from),
    );
    hash.insert("graded".into(), false.into());
    if let Some(locks) = blueprint_date_locks_for_migration_id(pool, topic.migration_id.as_deref()).await? {
        hash.insert("blueprint_date_locks".into(), Value::Array(locks));
    }
    hash.insert("overrides".into(), Value::Array(overrides_json));
    Ok(api::with_link(call.json(Value::Object(hash)), &link))
}

async fn show_quiz_action(
    call: Call,
    raw_course: String,
    raw_quiz: String,
    lang: Option<String>,
) -> Outcome {
    english(&call, lang.as_deref()).await?;
    if let Some(res) = require_user(&call)? {
        return Ok(res);
    }
    let course = match find_course(&call, &raw_course).await? {
        Ok(c) => c,
        Err(res) => return Ok(res),
    };
    english_context(&call, &course).await?;

    let quiz_id = parse_id(strip_json(&raw_quiz), "quiz_id")?;
    let pool = call.ctx.app.db.default_pool();
    let Some(quiz) = store::find_course_quiz(pool, course.id, quiz_id).await? else {
        return Ok(call.error(ApiError::NotFound));
    };

    let me = call.ctx.login.as_ref().map(|l| l.user.id);
    let now = call.ctx.clock.now_naive();
    let scope = GroupScope {
        users: me.map(UserId).into_iter().collect(),
        courses: vec![CourseId(course.id)],
        ..Default::default()
    };
    let mut perm = CwPerm::load(&call, &scope, &CourseworkScope::default()).await?;
    // `Quizzes::Quiz` policy for `:manage_assign_to`:
    // `user && context.grants_right?(user, session, :manage_assignments_edit)`.
    let allowed = perm
        .ask(|p| {
            me.is_some()
                && p.grants(
                    &p.facts.courses[&CourseId(course.id)],
                    me.map(UserId),
                    "manage_assignments_edit",
                )
        })
        .await?;
    if !allowed {
        return Ok(unauthorized(&call));
    }

    let route = format!("{}/api/v1/courses/{}/quizzes/{}/date_details", call.origin, course.id, quiz.id);
    let module_ids = store::context_module_ids_for_content(pool, "Quizzes::Quiz", quiz.id).await?;
    let all_ovs =
        store::active_overrides_for_object_with_modules(pool, "quiz_id", quiz.id, &module_ids).await?;
    let pager = Page::from_params(&call.params, all_ovs.len()).ok_or(Fallback::INVALID_PAGE)?;
    let page_ovs = pager.slice(&all_ovs);
    let link = pager.link_header(&route, &call.params);

    let includes = ruby_array(&call.params, "include").unwrap_or_default();
    let excludes = ruby_array(&call.params, "exclude").unwrap_or_default();
    let checkpoints_enabled = perm
        .ask(|p| p.feature_enabled(AccountId(course.account_id), "discussion_checkpoints"))
        .await?;
    let include_child_due_dates = checkpoints_enabled && !has_str(&excludes, "child_override_due_dates");
    let include_child_pr_dates = has_str(&includes, "child_peer_review_override_dates");

    let visible_users = load_visible_users_for_course(&call, course.id, me, now).await?;
    let overrides_json = render_date_details_overrides(
        &call,
        course.id,
        page_ovs,
        &visible_users,
        &mut perm,
        me,
        true,
        include_child_due_dates,
        include_child_pr_dates,
    )
    .await?;

    let mut hash = Map::new();
    hash.insert("id".into(), quiz.id.into());
    hash.insert("due_at".into(), fmt_time(quiz.due_at));
    hash.insert("unlock_at".into(), fmt_time(quiz.unlock_at));
    hash.insert("lock_at".into(), fmt_time(quiz.lock_at));
    hash.insert("only_visible_to_overrides".into(), quiz.only_visible_to_overrides.into());
    hash.insert(
        "visible_to_everyone".into(),
        compute_visible_to_everyone(quiz.only_visible_to_overrides, false, &module_ids, &all_ovs).into(),
    );
    let gc_id = if let Some(aid) = quiz.assignment_id {
        store::find_active_assignment_meta(pool, course.id, aid)
            .await?
            .and_then(|a| a.group_category_id)
    } else {
        None
    };
    hash.insert("group_category_id".into(), gc_id.map_or(Value::Null, Value::from));
    hash.insert("graded".into(), true.into());
    if let Some(locks) = blueprint_date_locks_for_migration_id(pool, quiz.migration_id.as_deref()).await? {
        hash.insert("blueprint_date_locks".into(), Value::Array(locks));
    }
    hash.insert("overrides".into(), Value::Array(overrides_json));
    Ok(api::with_link(call.json(Value::Object(hash)), &link))
}

fn no_content_response() -> Response {
    let mut res = Response::new(axum::body::Body::empty());
    *res.status_mut() = StatusCode::NO_CONTENT;
    res
}

/// `LearningObjectDatesController#update` blueprint date lock check.
/// Returns `true` if the request updates a blueprint-locked date field on child content
/// and Rails would respond with `render_unauthorized_action`.
pub(super) async fn lod_blueprint_date_lock_blocks(
    call: &Call,
    pool: &canvas_db::PgPool,
    model: canvas_db::master_courses::RestrictedModel,
    content_type: &str,
    content_id: i64,
) -> Result<bool, Fallback> {
    let mid = canvas_db::master_courses::content_migration_id(pool, content_type, content_id).await?;
    if !canvas_db::master_courses::is_child_content(mid.as_deref()) {
        return Ok(false);
    }
    let mut updating_due_dates = call.params.has("due_at")
        || call.params.has("reply_to_topic_due_at")
        || call.params.has("required_replies_due_at");
    let mut updating_availability_dates =
        call.params.has("unlock_at") || call.params.has("lock_at");
    if let Some(Param::List(list)) = call.params.value("assignment_overrides") {
        for item in list {
            if let Param::Hash(h) = item {
                if h.contains_key("due_at")
                    || h.contains_key("reply_to_topic_due_at")
                    || h.contains_key("required_replies_due_at")
                {
                    updating_due_dates = true;
                }
                if h.contains_key("unlock_at") || h.contains_key("lock_at") {
                    updating_availability_dates = true;
                }
            }
        }
    }
    if updating_due_dates
        && crate::master_courses::is_editing_restricted(
            pool,
            mid.as_deref(),
            model,
            canvas_db::master_courses::EditType::Only(canvas_db::master_courses::LockType::DueDates),
        )
        .await?
    {
        return Ok(true);
    }
    if updating_availability_dates
        && crate::master_courses::is_editing_restricted(
            pool,
            mid.as_deref(),
            model,
            canvas_db::master_courses::EditType::Only(
                canvas_db::master_courses::LockType::AvailabilityDates,
            ),
        )
        .await?
    {
        return Ok(true);
    }
    Ok(false)
}

#[derive(PartialEq)]
enum DateTarget { Assignment, Linked, ReloadedPage }

async fn update_assignment_inner(
    call: &Call,
    course: &canvas_db::serializer_rows::Course,
    asg_id: i64,
    target: DateTarget,
) -> Result<(Response, Option<NaiveDateTime>, Option<NaiveDateTime>), Fallback> {
    let pool = call.ctx.app.db.default_pool();
    let Some(existing) = store::find_active_assignment_meta(pool, course.id, asg_id).await? else {
        return Ok((call.error(ApiError::NotFound), None, None));
    };

    let me = call.ctx.login.as_ref().map(|l| l.user.id);
    let now = call.ctx.clock.now_naive();
    let need = AssignmentNeed {
        course: Some(course.id),
        assignments: vec![asg_id],
        viewer: me,
        ..AssignmentNeed::default()
    };
    let rows = AssignmentRows::load(pool, &need, call.ctx.domain_root_account.id, now).await?;
    let (gscope, cw_scope) = rows.policy_scopes(me, call.ctx.domain_root_account.id);
    let mut perm = CwPerm::load(call, &gscope, &cw_scope).await?;
    if target == DateTarget::Assignment {
        let allowed = perm
            .ask(|p| p.grants(&p.facts.coursework.assignments[&asg_id], me.map(UserId), "manage_assign_to"))
            .await?;
        if !allowed {
            return Ok((unauthorized(call), None, None));
        }
    }

    let has_non_null_param = |k: &str| {
        call.params
            .value(k)
            .is_some_and(|v| !matches!(v, Param::Null) && v.text() != Some(""))
    };
    let cmeta = store::course_write_meta(pool, course.id).await?;
    // Only a DiscussionTopic asset invokes the checkpoint updater. A
    // direct Assignment update ignores the two reply-specific due dates.
    let peer_review_flag =
        super::api_crud::course_feature_enabled(call, course.id, "peer_review_allocation_and_grading").await?;
    let allow_peer_review_param =
        existing.peer_reviews && peer_review_flag && has_non_null_param("peer_review");
    let grading_periods = store::course_has_grading_periods(pool, course.id, cmeta.enrollment_term_id).await?;
    if lod_blueprint_date_lock_blocks(
        call,
        pool,
        canvas_db::master_courses::RestrictedModel::Assignment,
        "Assignment",
        asg_id,
    )
    .await?
    {
        return Ok((unauthorized(call), None, None));
    }
    let notifications_exist = store::any_notifications_exist(pool).await?;
    // `update_api_assignment`: `fancy_midnight`, `infer_all_day` and
    // `time_zone_edited` read `Time.zone`
    let (zone, zone_name) = super::assignment_zone(call).await?;
    // `update_api_assignment`'s first check: `grading_periods_allow_submittable_update?`
    let mut gp_constrained = false;
    if grading_periods {
        let admin = perm
            .ask(|p| {
                p.facts.courses.get(&CourseId(course.id)).is_some_and(|c| {
                    me.is_some_and(|u| {
                        crate::routes::speedgrader::common::course_account_membership_allows(p, c, UserId(u), None)
                    })
                })
            })
            .await?;
        let was = super::grading_periods::Was {
            submission_types: existing.submission_types.as_deref(),
            due_at: existing.due_at,
            only_visible_to_overrides: existing.only_visible_to_overrides,
        };
        let params = super::grading_periods::UpdateParams {
            only_visible_to_overrides: call.params.value("only_visible_to_overrides"),
            due_at: call.params.has("due_at").then(|| call.params.value("due_at")),
        };
        if let Some(res) = super::grading_periods::allow_update(call, course.id, params, &was, true, admin, &zone, now).await? {
            return Ok((res, None, None));
        }
        gp_constrained = !admin;
    }
    // `update_parameters_valid?`'s `assignment_dates_valid?` (the keys
    // `object_update_params` permits); `render json: assignment.errors`
    if let Some(errors) = super::invalid_assignment_dates(|k| call.params.value(k), &["due_at", "lock_at", "unlock_at"])
    {
        return Ok((call.enc.render(StatusCode::BAD_REQUEST, errors), None, None));
    }
    let parse_dt = |key: &str, cur: Option<NaiveDateTime>| -> Result<Option<NaiveDateTime>, Fallback> {
        if !call.params.has(key) {
            return Ok(cur);
        }
        match call.params.value(key) {
            None | Some(Param::Null) => Ok(None),
            Some(p) => match p.text() {
                None | Some("") => Ok(None),
                Some(s) => Ok(super::parse_api_time(&zone, s, now)),
            },
        }
    };
    // a changed value at midnight in `Time.zone` becomes `fancy_midnight`;
    // the columns keep microseconds
    let assigned = |mem: Option<NaiveDateTime>, cur: Option<NaiveDateTime>, fancy: bool| {
        if mem.map(super::micros) == cur {
            cur
        } else if fancy {
            mem.map(|d| zone.local_to_utc(super::fancy_midnight_mem(zone.utc_to_local(d))))
        } else {
            mem
        }
    };
    let due_mem = assigned(parse_dt("due_at", existing.due_at)?, existing.due_at, true);
    let unlock_mem = assigned(parse_dt("unlock_at", existing.unlock_at)?, existing.unlock_at, false);
    let lock_mem = assigned(parse_dt("lock_at", existing.lock_at)?, existing.lock_at, true);
    let (new_due, new_unlock, new_lock) = (due_mem.map(super::micros), unlock_mem.map(super::micros), lock_mem.map(super::micros));
    // `assignment_editable_fields_valid?`: of the permitted dates, a constrained
    // user can't move the availability of an assignment due in a closed grading period
    let gradeable = !matches!(existing.submission_types.as_deref().unwrap_or("none"), "not_graded" | "wiki_page");
    if gp_constrained
        && gradeable
        && !canvas_db::serializer_assignment_rows::assignments_in_closed_grading_period(pool, course.id, &[asg_id], now)
            .await?
            .is_empty()
    {
        let changed: Vec<&str> = [("unlock_at", new_unlock != existing.unlock_at), ("lock_at", new_lock != existing.lock_at)]
            .into_iter()
            .filter(|c| c.1)
            .map(|c| c.0)
            .collect();
        if let Some(body) = super::grading_periods::closed_period_field_errors(pool, &changed).await? {
            return Ok((call.enc.render(StatusCode::BAD_REQUEST, body), None, None));
        }
    }
    // `due_date_ok?` runs BEFORE `perform_batch_update_assignment_overrides` and is
    // skipped only when the assignment already has active overrides in DB.
    if super::api_crud::due_outside_availability(new_due, new_unlock, new_lock)
        && !store::any_override_row(pool, asg_id).await?
    {
        return Ok((call.enc.render(StatusCode::BAD_REQUEST, super::api_crud::due_at_range_errors(true)), None, None));
    }
    let mut new_ov = call
        .params
        .value("only_visible_to_overrides")
        .map(param_to_bool)
        .unwrap_or(existing.only_visible_to_overrides);
    if call
        .params
        .value("due_at")
        .and_then(Param::text)
        .is_some_and(|s| !s.is_empty())
        && existing.only_visible_to_overrides
    {
        let dates_unchanged = new_due == existing.due_at;
        let param_ov = call
            .params
            .value("only_visible_to_overrides")
            .is_some_and(param_to_bool);
        let vis_unchanged = param_ov == existing.only_visible_to_overrides;
        if !vis_unchanged || (!dates_unchanged && !param_ov) {
            new_ov = false;
        }
    }
    let vis_changed = new_ov != existing.only_visible_to_overrides;

    // Validate & plan `assignment_overrides` BEFORE mutating anything.
    let ov_plan = if call.params.has("assignment_overrides") {
        let uid = me.expect("require_user");
        match super::overrides::try_prepare_sync_assignment_overrides(
            pool,
            course.id,
            &existing,
            existing.group_category_id,
            peer_review_flag,
            call.params.value("assignment_overrides"),
            &mut perm,
            uid,
            &super::overrides::ZoneNow::of(&call.ctx).await?,
        )
        .await?
        {
            Ok(plan) => Some(plan),
            Err(err_json) => {
                let body = super::overrides::invalid_record_errors_from_override_json(&err_json);
                return Ok((call.enc.render(StatusCode::BAD_REQUEST, body), None, None));
            }
        }
    } else {
        None
    };
    let overrides_affected = ov_plan.as_ref().map_or(0, |p| p.affected_count());
    // `update_api_assignment_with_overrides`: `grading_periods_allow_assignment_overrides_batch_update?`
    if gp_constrained {
        if let Some(plan) = &ov_plan {
            let periods = canvas_db::quizzes_store::course_grading_periods(pool, course.id).await?;
            if let Some(msg) = plan.closed_grading_period_error(pool, &periods, now).await? {
                return Ok((super::grading_periods::forbidden(call, "due_at", msg), None, None));
            }
        }
    }

    let existing_pr_sub = if allow_peer_review_param {
        store::find_peer_review_sub_full(pool, asg_id).await?
    } else {
        None
    };
    let pr_plan = if allow_peer_review_param {
        let parsed_pr = match super::peer_review_crud::parse_peer_review_params(call.params.value("peer_review")) {
            Ok(p) => p,
            Err(super::peer_review_crud::PrPlanError::Invalid(msg)) => {
                let m = format!("Peer Review: {msg}");
                return Ok((
                    call.enc.render(StatusCode::BAD_REQUEST, json!({ "errors": { "base": [{ "attribute": Value::Null, "message": m, "type": m }] } })),
                    None,
                    None,
                ));
            }
            Err(super::peer_review_crud::PrPlanError::ModelInvalid(msg)) => {
                let inv = format!("Validation failed: {msg}");
                return Ok((
                    call.enc.render(StatusCode::BAD_REQUEST, json!({ "errors": { "invalid_record": [{ "attribute": "invalid_record", "message": inv, "type": inv }] } })),
                    None,
                    None,
                ));
            }
            Err(super::peer_review_crud::PrPlanError::NotFound) => return Err(Fallback::NOT_FOUND),
            Err(super::peer_review_crud::PrPlanError::Raised(k, m)) => return Err(Fallback::raised(k, m)),
            Err(super::peer_review_crud::PrPlanError::Db(f)) => return Err(f),
        };
        let parent_ovs_after = if let Some(ref p) = ov_plan {
            p.planned_parent_overrides(pool).await?
        } else {
            let cur_ovs = store::all_active_overrides_for_assignment(pool, asg_id).await?;
            let adhoc_ids: Vec<i64> = cur_ovs
                .iter()
                .filter(|o| o.set_type.as_deref() == Some("ADHOC"))
                .map(|o| o.id)
                .collect();
            let mut sids_map: HashMap<i64, Vec<i64>> = HashMap::new();
            if !adhoc_ids.is_empty() {
                for row in adb::override_students(pool, &adhoc_ids).await? {
                    sids_map.entry(row.assignment_override_id).or_default().push(row.user_id);
                }
                for list in sids_map.values_mut() {
                    list.sort();
                    list.dedup();
                }
            }
            cur_ovs
                .into_iter()
                .map(|o| super::overrides::PlannedParentOverride {
                    set_type: o.set_type.clone().unwrap_or_default(),
                    set_id: o.set_id,
                    student_ids: sids_map.remove(&o.id).unwrap_or_default(),
                    due_at: if o.due_at_overridden { o.due_at } else { None },
                    unlock_at: if o.unlock_at_overridden { o.unlock_at } else { None },
                    lock_at: if o.lock_at_overridden { o.lock_at } else { None },
                })
                .collect()
        };
        match super::peer_review_crud::plan_peer_review_sync(
            pool,
            &super::peer_review_crud::ParentSnapshotForPr {
                course_id: course.id,
                account_id: course.account_id,
                submission_types: existing.submission_types.as_deref().unwrap_or(""),
                group_category_id: existing.group_category_id,
                due_at: new_due,
                unlock_at: new_unlock,
                lock_at: new_lock,
            },
            existing_pr_sub.clone(),
            &parsed_pr,
            &parent_ovs_after,
        )
        .await
        {
            Ok(plan) => Some(plan),
            Err(super::peer_review_crud::PrPlanError::Invalid(msg)) => {
                let m = format!("Peer Review: {msg}");
                return Ok((
                    call.enc.render(StatusCode::BAD_REQUEST, json!({ "errors": { "base": [{ "attribute": Value::Null, "message": m, "type": m }] } })),
                    None,
                    None,
                ));
            }
            Err(super::peer_review_crud::PrPlanError::ModelInvalid(msg)) => {
                let inv = format!("Validation failed: {msg}");
                return Ok((
                    call.enc.render(StatusCode::BAD_REQUEST, json!({ "errors": { "invalid_record": [{ "attribute": "invalid_record", "message": inv, "type": inv }] } })),
                    None,
                    None,
                ));
            }
            Err(super::peer_review_crud::PrPlanError::NotFound) => return Err(Fallback::NOT_FOUND),
            Err(super::peer_review_crud::PrPlanError::Raised(k, m)) => return Err(Fallback::raised(k, m)),
            Err(super::peer_review_crud::PrPlanError::Db(f)) => return Err(f),
        }
    } else {
        None
    };

    // `Assignment`'s broadcast policy on the save. Only dates change here, so
    // only `Assignment Due Date Changed` can fire; overrides broadcast their own.
    let broadcast = if notifications_exist {
        if ov_plan.is_some() || existing.only_visible_to_overrides || new_ov {
            return Err(Fallback("learning_object_dates update assignment override notifications"));
        }
        // `context_sendable?`; `plan_assignment` skips a concluded course
        if cmeta.workflow_state == "available"
            && existing.workflow_state == "published"
            && existing.due_at.map(|d| d.and_utc().timestamp().div_euclid(60))
                != new_due.map(|d| d.and_utc().timestamp().div_euclid(60))
            && canvas_db::quizzes_store::course_active_now(pool, course.id, now).await?
        {
            // `participants_with_overridden_due_at` hear from their overrides
            let excluded = canvas_db::assignment_slm::participants_with_overridden_due_at(pool, course.id, asg_id).await?;
            crate::notifications::plan_assignment_excluding(
                pool,
                crate::notifications::AssignmentNote::DueDateChanged,
                course.id,
                course.root_account_id,
                &excluded,
                now,
            )
            .await?
        } else {
            None
        }
    } else {
        None
    };

    // `update_api_assignment` records `Time.zone.name` with an ISO 8601 `due_at`
    let due_given = call.params.value("due_at").and_then(Param::text).is_some_and(|s| !s.trim().is_empty());
    // `infer_all_day` in the zone of `time_zone_edited` after the update, else `Time.zone`
    let edited_zone = if due_given {
        zone.clone()
    } else {
        match store::assignment_time_zone_edited(pool, asg_id).await? {
            Some(name) if !name.is_empty() => crate::routes::calendar::tz::CalTz::resolve(Some(&name))?,
            _ => zone.clone(),
        }
    };
    // `SubmissionLifecycleManager.recompute` runs inline in test mode
    // (`delay_if_production`), as the API update's does
    let needs_slm = store::course_has_student_enrollments(pool, course.id).await?
        || store::assignment_has_any_submissions(pool, asg_id).await?;
    // `@overrides_affected > 0 || cached_due_dates_changed`
    let rails_slm = vis_changed || overrides_affected > 0 || new_due != existing.due_at;
    let inline_slm = needs_slm && call.ctx.app.test_mode && rails_slm;
    let checkpoints = inline_slm && super::slm::checkpoints(call, course.id, &[asg_id]).await?;
    let deprioritize_nonactive = if inline_slm {
        perm.ask(|p| p.feature_enabled(p.site_admin(), "deprioritize_section_overrides_for_nonactive_enrollments"))
            .await?
    } else {
        false
    };
    // `update_api_assignment` versions the assignment and the overrides it saves
    let pre_attrs = canvas_db::assignment_versions::load_attrs(pool, asg_id)
        .await?;
    let pre_override_stamps = canvas_db::assignment_versions::override_stamps(pool, asg_id).await?;
    let (all_day, all_day_date) = all_day_interpretation(
        new_due.map(|d| edited_zone.utc_to_local(d)),
        existing.due_at.map(|d| edited_zone.utc_to_local(d)),
        existing.all_day,
        existing.all_day_date,
    );
    // `updating_user` is set: an auditable assignment's `create_assignment_updated_audit_event!`
    let audited_before = if (existing.anonymous_grading || existing.moderated_grading) && me.is_some() {
        Some(super::moderation::audited(pool, asg_id).await?)
    } else {
        None
    };
    store::update_assignment_dates_only(
        pool,
        asg_id,
        new_due,
        new_unlock,
        new_lock,
        all_day,
        all_day_date,
        new_ov,
        now,
    )
    .await?;
    if due_given {
        store::set_assignment_time_zone_edited(pool, asg_id, &zone_name).await?;
    }
    if let Some(before) = &audited_before {
        super::moderation::audit(pool, asg_id, me, Some(before), now).await.map_err(Fallback::after_write)?;
    }
    // `update_grading_period_grades`
    if grading_periods && new_due != existing.due_at {
        super::grading_periods::update_grading_period_grades(call, course.id, existing.due_at, new_due, vis_changed, now)
            .await
            .map_err(Fallback::after_write)?;
    }
    // `mark_module_progressions_outdated` when `update_cached_due_dates?`
    if new_due != existing.due_at || new_ov != existing.only_visible_to_overrides {
        store::mark_course_progressions_outdated(pool, course.id).await?;
    }

    if let Some(ref plan) = ov_plan {
        super::overrides::apply_sync_assignment_overrides(
            pool,
            course.root_account_id,
            asg_id,
            existing.version_number.unwrap_or(0),
            existing.root_account_id,
            plan,
            now,
        )
        .await?;
    }
    if let Some(ref plan) = pr_plan {
        let pr_parent = super::peer_review_crud::ParentRowForPrSync {
            id: asg_id,
            course_id: course.id,
            root_account_id: existing.root_account_id.unwrap_or(course.root_account_id),
            assignment_group_id: existing.assignment_group_id,
            title: existing.title.as_deref().unwrap_or(""),
            description: existing.description.as_deref(),
            workflow_state: &existing.workflow_state,
            omit_from_final_grade: existing.omit_from_final_grade,
            peer_reviews: existing.peer_reviews,
            automatic_peer_reviews: existing.automatic_peer_reviews,
            peer_review_count: existing.peer_review_count,
            peer_reviews_due_at: existing.peer_reviews_due_at,
            peer_reviews_assigned: existing.peer_reviews_assigned,
            intra_group_peer_reviews: existing.intra_group_peer_reviews,
            anonymous_peer_reviews: existing.anonymous_peer_reviews,
            peer_review_submission_required: existing.peer_review_submission_required,
            peer_review_across_sections: existing.peer_review_across_sections,
            group_category_id: existing.group_category_id,
        };
        super::peer_review_crud::apply_peer_review_sync(pool, &pr_parent, plan, now)
            .await
            .map_err(Fallback::after_write)?;
    }
    // the version holds the times as Ruby assigned them, in `Time.zone`
    let precise = super::api_crud::precise_times(&[("due_at", due_mem), ("unlock_at", unlock_mem), ("lock_at", lock_mem)]);
    super::api_crud::write_update_versions_in(
        pool,
        super::api_crud::UpdateCaller::Rest,
        asg_id,
        &pre_attrs,
        &pre_override_stamps,
        (!zone.is_utc()).then_some(&zone),
        &precise,
        if target == DateTarget::ReloadedPage {
            super::api_crud::RestLead::ReloadedPage
        } else if call.params.has("due_at") {
            super::api_crud::RestLead::DatesDueAssigned
        } else {
            super::api_crud::RestLead::Plain { due_at: !call.params.has("assignment_overrides") }
        },
        &[],
        now,
    )
    .await
    .map_err(crate::api::Fallback::after_write)?;

    if existing.has_sub_assignments {
        super::checkpoints::sync_from_parent(
            pool,
            &existing,
            &existing.workflow_state,
            existing.grading_type.as_deref().unwrap_or("points"),
            new_unlock,
            new_lock,
            now,
        )
        .await
        .map_err(Fallback::after_write)?;
    }

    let mut mc_changed: Vec<&'static str> = Vec::new();
    if new_due != existing.due_at {
        mc_changed.push("due_at");
    }
    if new_unlock != existing.unlock_at {
        mc_changed.push("unlock_at");
    }
    if new_lock != existing.lock_at {
        mc_changed.push("lock_at");
    }
    if !mc_changed.is_empty() {
        let asg_mid =
            canvas_db::master_courses::content_migration_id(pool, "Assignment", asg_id).await?;
        if canvas_db::master_courses::is_child_content(asg_mid.as_deref()) {
            let (target_type, target_id) =
                canvas_db::master_courses::find_assignment_submittable(
                    pool,
                    asg_id,
                    existing.submission_types.as_deref(),
                )
                .await?
                .unwrap_or(("Assignment", asg_id));
            canvas_db::master_courses::mark_downstream_changes(
                pool,
                target_type,
                target_id,
                canvas_db::master_courses::RestrictedModel::Assignment,
                &mc_changed,
                false,
                now,
            )
            .await?;
        }
    }

    // `update_due_date_smart_alerts` when `update_cached_due_dates?`
    if (new_due != existing.due_at || new_ov != existing.only_visible_to_overrides)
        && existing.workflow_state == "published"
        && canvas_db::quizzes_store::course_active_now(pool, course.id, now).await?
    {
        canvas_db::quizzes_store::sync_due_date_smart_alert(pool, asg_id, new_due, now).await?;
    }
    // `broadcast_notifications` after the save commits, before `SubmissionLifecycleManager.recompute`
    if let Some(b) = broadcast {
        let msg = crate::notifications::AssignmentMsg {
            course_id: course.id,
            assignment_id: asg_id,
            title: existing.title.clone().unwrap_or_default(),
            due_at: new_due,
        };
        let base = crate::notifications::base_url(&call.ctx);
        b.send(pool, &base, &msg, now).await.map_err(Fallback::after_write)?;
    }

    if inline_slm {
        // `SubmissionLifecycleManager.recompute(assignment, update_grades: true, executing_user: user)`
        super::slm::recompute(
            pool,
            &super::slm::SlmRun {
                course_id: course.id,
                root_account_id: course.root_account_id,
                assignment_ids: &[asg_id],
                update_grades: true,
                deprioritize_nonactive,
                checkpoints,
                executing_user: me,
                late_policy: true,
            },
            now,
        )
        .await?;
    } else if needs_slm && !call.ctx.app.test_mode {
        super::enqueue_slm_recompute(
            pool,
            course.id,
            vec![asg_id],
            vis_changed || overrides_affected > 0,
            me,
            "rust:learning_object_dates#update_assignment",
            now,
        )
        .await?;
    }

    Ok((no_content_response(), new_unlock, new_lock))
}

async fn update_assignment_action(
    call: Call,
    raw_course: String,
    raw_asg: String,
    lang: Option<String>,
) -> Outcome {
    english(&call, lang.as_deref()).await?;
    if let Some(res) = require_user(&call)? {
        return Ok(res);
    }
    let course = match find_course(&call, &raw_course).await? {
        Ok(c) => c,
        Err(res) => return Ok(res),
    };
    english_context(&call, &course).await?;

    let asg_id = parse_id(strip_json(&raw_asg), "assignment_id")?;
    let (res, _, _) = update_assignment_inner(&call, &course, asg_id, DateTarget::Assignment).await?;
    Ok(res)
}

async fn update_page_action(
    call: Call,
    raw_course: String,
    raw_url: String,
    lang: Option<String>,
) -> Outcome {
    english(&call, lang.as_deref()).await?;
    if let Some(res) = require_user(&call)? {
        return Ok(res);
    }
    let course = match find_course(&call, &raw_course).await? {
        Ok(c) => c,
        Err(res) => return Ok(res),
    };
    english_context(&call, &course).await?;

    let pool = call.ctx.app.db.default_pool();
    let url_or_id = strip_json(&raw_url);
    let Some(page) = store::find_course_wiki_page(pool, course.id, url_or_id).await? else {
        return Ok(call.error(ApiError::NotFound));
    };

    let me = call.ctx.login.as_ref().map(|l| l.user.id);
    let now = call.ctx.clock.now_naive();
    let allowed = check_wiki_page_manage_assign_to(&call, course.id, page.wiki_id, page.id, me).await?;
    if !allowed {
        return Ok(unauthorized(&call));
    }

    if let Some(asg_id) = page.assignment_id {
        let (res, _, _) = update_assignment_inner(&call, &course, asg_id, DateTarget::Linked).await?;
        return Ok(res);
    }

    // `wiki_page_needs_assignment?`: Mastery Paths page getting a `noop_id` override creates an Assignment.
    if let Some(Param::List(list)) = call.params.value("assignment_overrides") {
        let has_noop = list.iter().any(|item| {
            matches!(item, Param::Hash(h) if h.get("noop_id").and_then(Param::text).is_some_and(|s| !s.is_empty()))
        });
        if has_noop && let Some(prep) = super::page_assignment::prepare(&call, &course, page.wiki_id, page.id).await? {
            if lod_blueprint_date_lock_blocks(
                &call, pool, canvas_db::master_courses::RestrictedModel::WikiPage, "WikiPage", page.id,
            ).await? {
                return Ok(unauthorized(&call));
            }
            let asg_id = super::page_assignment::create(&call, &course, &prep).await?;
            let (res, _, _) = update_assignment_inner(&call, &course, asg_id, DateTarget::ReloadedPage)
                .await.map_err(Fallback::after_write)?;
            return Ok(res);
        }
    }

    // `@page.update!(params)`: the attribute cast reads `Time.zone`
    let zone = crate::time_parse::request_zone(&call.ctx).await?;
    if lod_blueprint_date_lock_blocks(
        &call,
        pool,
        canvas_db::master_courses::RestrictedModel::WikiPage,
        "WikiPage",
        page.id,
    )
    .await?
    {
        return Ok(unauthorized(&call));
    }

    let parse_dt = |key: &str, cur: Option<NaiveDateTime>| -> Option<NaiveDateTime> {
        if !call.params.has(key) {
            return cur;
        }
        match call.params.value(key) {
            None | Some(Param::Null) => None,
            Some(p) => match p.text() {
                None | Some("") => None,
                Some(s) => crate::time_parse::ar_cast(&zone, s, now),
            },
        }
    };
    let new_unlock = parse_dt("unlock_at", page.unlock_at);
    let new_lock = parse_dt("lock_at", page.lock_at);
    let new_ov = call
        .params
        .value("only_visible_to_overrides")
        .map(param_to_bool)
        .unwrap_or(page.only_visible_to_overrides);

    let ov_plan = if call.params.has("assignment_overrides") {
        let uid = me.expect("require_user");
        let sec_ids = store::active_course_section_ids(pool, course.id).await?;
        let scope = GroupScope {
            users: vec![UserId(uid)],
            courses: vec![CourseId(course.id)],
            course_sections: sec_ids,
            ..Default::default()
        };
        let mut perm = CwPerm::load(&call, &scope, &CourseworkScope::default()).await?;
        let module_ids = store::context_module_ids_for_content(pool, "WikiPage", page.id).await?;
        let existing =
            store::active_overrides_for_object_with_modules(pool, "wiki_page_id", page.id, &module_ids).await?;
        match super::overrides::try_prepare_sync_object_overrides(
            pool,
            course.id,
            existing,
            None,
            false,
            false,
            call.params.value("assignment_overrides"),
            &mut perm,
            uid,
            &super::overrides::ZoneNow::of(&call.ctx).await?,
        )
        .await?
        {
            Ok(plan) => Some(plan),
            Err(err_json) => return Ok(call.enc.render(StatusCode::UNPROCESSABLE_ENTITY, err_json)),
        }
    } else {
        None
    };

    store::update_wiki_page_dates(pool, page.id, new_unlock, new_lock, new_ov, now).await?;
    let mut mc_changed: Vec<&'static str> = Vec::new();
    if new_unlock != page.unlock_at {
        mc_changed.push("unlock_at");
    }
    if new_lock != page.lock_at {
        mc_changed.push("lock_at");
    }
    if !mc_changed.is_empty() {
        let mid = canvas_db::master_courses::content_migration_id(pool, "WikiPage", page.id).await?;
        crate::master_courses::mark_downstream_if_child(
            pool,
            "WikiPage",
            page.id,
            mid.as_deref(),
            canvas_db::master_courses::RestrictedModel::WikiPage,
            &mc_changed,
            false,
            now,
        )
        .await?;
    }
    // `simply_versioned`'s `when`: a change beyond `user_id` and `updated_at`
    if new_unlock != page.unlock_at || new_lock != page.lock_at || new_ov != page.only_visible_to_overrides {
        let saved = canvas_db::pages_store::find_page_by_id(pool, page.wiki_id, page.id, true)
            .await?
            .ok_or(crate::api::Fallback::AFTER_WRITE)?;
        let mut leading: Vec<&str> = vec!["wiki_id"];
        if call.params.has("unlock_at") {
            leading.push("unlock_at");
        }
        if call.params.has("lock_at") {
            leading.push("lock_at");
        }
        if call.params.has("only_visible_to_overrides") {
            leading.push("only_visible_to_overrides");
        }
        leading.extend(["context_id", "context_type", "url", "publish_at", "title", "body"]);
        let mut tx = pool.begin().await?;
        let yaml = crate::routes::pages::json::page_version_yaml(&mut tx, &saved, false, &leading, &zone)
            .await
            .map_err(crate::api::Fallback::after_write)?;
        canvas_db::pages_store::insert_version(&mut tx, page.id, &yaml, now).await?;
        tx.commit().await?;
    }
    if let Some(ref plan) = ov_plan {
        let (_, saves) = super::overrides::apply_sync_object_overrides(
            pool,
            Some(course.root_account_id),
            store::OverrideObjectTarget::WikiPage { id: page.id },
            plan,
            now,
        )
        .await?;
        super::overrides::write_override_versions(pool, &saves, now).await?;
    }
    Ok(no_content_response())
}

#[derive(Clone, Copy, PartialEq)]
enum DiscussionAction {
    Rest,
    SaveTopic,
    ValidateTopic,
}

async fn update_discussion_action(
    call: Call,
    raw_course: String,
    raw_topic: String,
    lang: Option<String>,
    action: DiscussionAction,
) -> Outcome {
    english(&call, lang.as_deref()).await?;
    if let Some(res) = require_user(&call)? {
        return Ok(res);
    }
    let course = match find_course(&call, &raw_course).await? {
        Ok(c) => c,
        Err(res) => return Ok(res),
    };
    english_context(&call, &course).await?;

    let topic_id = parse_id(strip_json(&raw_topic), "discussion_topic_id")?;
    let pool = call.ctx.app.db.default_pool();
    let Some(topic) = store::find_course_discussion_topic(pool, course.id, topic_id).await? else {
        return Ok(call.error(ApiError::NotFound));
    };

    let me = call.ctx.login.as_ref().map(|l| l.user.id);
    let now = call.ctx.clock.now_naive();
    let sec_ids = store::active_course_section_ids(pool, course.id).await?;
    let scope = GroupScope {
        users: me.map(UserId).into_iter().collect(),
        courses: vec![CourseId(course.id)],
        course_sections: sec_ids,
        ..Default::default()
    };
    let cw = CourseworkScope {
        discussion_topics: vec![topic.id],
        assignments: topic.assignment_id.into_iter().collect(),
        ..Default::default()
    };
    let mut perm = CwPerm::load(&call, &scope, &cw).await?;
    // DiscussionBase#update_ungraded_discussion runs under the topic
    // mutation's existing create/update permission. The standalone date
    // endpoint additionally checks manage_assign_to.
    let allowed = action != DiscussionAction::Rest || perm
        .ask(|p| {
            p.facts
                .coursework
                .discussion_topics
                .get(&topic.id)
                .is_some_and(|dt| p.grants(dt, me.map(UserId), "manage_assign_to"))
        })
        .await?;
    if !allowed {
        return Ok(unauthorized(&call));
    }

    if let Some(asg_id) = topic.assignment_id {
        if !canvas_db::checkpoint_writes::active_checkpoints(pool, asg_id).await?.is_empty() {
            // write-safety: returns: no later code runs
            return super::checkpoint_dates::update_checkpointed_topic(&call, &course, topic.id, asg_id).await;
        }
        let (res, new_unlock, new_lock) = update_assignment_inner(&call, &course, asg_id, DateTarget::Linked).await?;
        if res.status() == StatusCode::NO_CONTENT {
            store::prefer_assignment_availability_dates_on_discussion(
                pool,
                topic.id,
                new_unlock.is_some(),
                new_lock.is_some(),
                now,
            )
            .await?;
        }
        return Ok(res);
    }

    let (zone, _) = super::assignment_zone(&call).await?;
    if lod_blueprint_date_lock_blocks(
        &call,
        pool,
        canvas_db::master_courses::RestrictedModel::DiscussionTopic,
        "DiscussionTopic",
        topic.id,
    )
    .await?
    {
        return Ok(unauthorized(&call));
    }

    let parse_dt = |key: &str, cur: Option<NaiveDateTime>| -> Option<NaiveDateTime> {
        if !call.params.has(key) {
            return cur;
        }
        match call.params.value(key) {
            None | Some(Param::Null) => None,
            Some(p) => match p.text() {
                None | Some("") => None,
                Some(s) => crate::time_parse::ar_cast(&zone, s, now),
            },
        }
    };
    let prev_unlock = topic.unlock_at.or(topic.delayed_post_at);
    let new_unlock = parse_dt("unlock_at", prev_unlock);
    let new_lock = parse_dt("lock_at", topic.lock_at);

    let all_group_overrides = topic.group_category_id.is_some()
        && match call.params.value("assignment_overrides") {
            Some(Param::List(list)) => list.iter().all(|item| {
                matches!(item, Param::Hash(h) if h.get("group_id").and_then(Param::text).is_some_and(|s| !s.is_empty()))
            }),
            _ => false,
        };
    let new_ov = if all_group_overrides {
        topic.only_visible_to_overrides
    } else {
        call.params
            .value("only_visible_to_overrides")
            .map(param_to_bool)
            .unwrap_or(topic.only_visible_to_overrides)
    };

    let ov_plan = if call.params.has("assignment_overrides") {
        let uid = me.expect("require_user");
        let module_ids = store::context_module_ids_for_content(pool, "DiscussionTopic", topic.id).await?;
        let existing = store::active_overrides_for_object_with_modules(
            pool,
            "discussion_topic_id",
            topic.id,
            &module_ids,
        )
        .await?;
        match super::overrides::try_prepare_sync_object_overrides(
            pool,
            course.id,
            existing,
            topic.group_category_id,
            false,
            false,
            call.params.value("assignment_overrides"),
            &mut perm,
            uid,
            &super::overrides::ZoneNow::of(&call.ctx).await?,
        )
        .await?
        {
            Ok(plan) => Some(plan),
            Err(err_json) => return Ok(call.enc.render(StatusCode::UNPROCESSABLE_ENTITY, err_json)),
        }
    } else {
        None
    };

    if action == DiscussionAction::ValidateTopic {
        return Ok(call.json(serde_json::Value::Null));
    }
    store::update_discussion_topic_dates(pool, topic.id, new_unlock, new_lock, new_ov, now).await?;
    // `DiscussionTopic#schedule_delayed_post`: enqueue `update_based_on_date` when delayed_post_at changes to non-nil
    if new_unlock != prev_unlock {
        if let Some(run_at) = new_unlock {
            let default_shard_id = canvas_db::default_shard_id(pool).await?;
            let job = canvas_jobs::ruby::RubyJob::PerformableMethod(
                canvas_jobs::ruby::PerformableMethod::on_record(
                    "DiscussionTopic",
                    topic.id,
                    "update_based_on_date",
                )
                .kwargs(vec![(
                    "for_blueprint".into(),
                    canvas_jobs::ruby::RubyValue::Nil,
                )])
                .sender(canvas_jobs::ruby::Sender::SelfObject),
            );
            let opts = canvas_jobs::ruby::RubyOptions {
                run_at: Some(run_at),
                shard_id: canvas_jobs::ruby::shard_id_from_default(default_shard_id),
                ..canvas_jobs::ruby::RubyOptions::default()
            };
            let mut conn = pool.acquire().await?;
            canvas_jobs::ruby::enqueue(&mut conn, &job, &opts, now)
                .await
                .map_err(crate::api::Fallback::after_write)?;
        }
    }
    let mut mc_changed: Vec<&'static str> = Vec::new();
    if new_unlock != topic.unlock_at.or(topic.delayed_post_at) {
        mc_changed.push("delayed_post_at");
    }
    if new_lock != topic.lock_at {
        mc_changed.push("lock_at");
    }
    if !mc_changed.is_empty() {
        let mid = canvas_db::master_courses::content_migration_id(pool, "DiscussionTopic", topic.id).await?;
        crate::master_courses::mark_downstream_if_child(
            pool,
            "DiscussionTopic",
            topic.id,
            mid.as_deref(),
            canvas_db::master_courses::RestrictedModel::DiscussionTopic,
            &mc_changed,
            false,
            now,
        )
        .await?;
    }
    if let Some(ref plan) = ov_plan {
        let (_, saves) = super::overrides::apply_sync_object_overrides(
            pool,
            Some(course.root_account_id),
            store::OverrideObjectTarget::DiscussionTopic { id: topic.id },
            plan,
            now,
        )
        .await?;
        super::overrides::write_override_versions(pool, &saves, now).await?;
    }
    if topic.is_section_specific {
        store::clear_discussion_section_visibilities(pool, topic.id, now).await?;
    }
    Ok(no_content_response())
}

async fn update_quiz_action(
    call: Call,
    raw_course: String,
    raw_quiz: String,
    lang: Option<String>,
) -> Outcome {
    english(&call, lang.as_deref()).await?;
    if let Some(res) = require_user(&call)? {
        return Ok(res);
    }
    let course = match find_course(&call, &raw_course).await? {
        Ok(c) => c,
        Err(res) => return Ok(res),
    };
    english_context(&call, &course).await?;

    let quiz_id = parse_id(strip_json(&raw_quiz), "quiz_id")?;
    let pool = call.ctx.app.db.default_pool();
    let Some(quiz) = store::find_course_quiz(pool, course.id, quiz_id).await? else {
        return Ok(call.error(ApiError::NotFound));
    };

    let me = call.ctx.login.as_ref().map(|l| l.user.id);
    let now = call.ctx.clock.now_naive();
    let sec_ids = store::active_course_section_ids(pool, course.id).await?;
    let scope = GroupScope {
        users: me.map(UserId).into_iter().collect(),
        courses: vec![CourseId(course.id)],
        course_sections: sec_ids,
        ..Default::default()
    };
    let mut perm = CwPerm::load(&call, &scope, &CourseworkScope::default()).await?;
    let allowed = perm
        .ask(|p| {
            me.is_some()
                && p.grants(
                    &p.facts.courses[&CourseId(course.id)],
                    me.map(UserId),
                    "manage_assignments_edit",
                )
        })
        .await?;
    if !allowed {
        return Ok(unauthorized(&call));
    }

    let cmeta = store::course_write_meta(pool, course.id).await?;
    if store::course_has_grading_periods(pool, course.id, cmeta.enrollment_term_id).await?
        || store::any_notifications_exist(pool).await?
    {
        return Err(Fallback("learning_object_dates update quiz complex"));
    }
    let (zone, _) = super::assignment_zone(&call).await?;
    if lod_blueprint_date_lock_blocks(
        &call,
        pool,
        canvas_db::master_courses::RestrictedModel::Quiz,
        "Quizzes::Quiz",
        quiz.id,
    )
    .await?
    {
        return Ok(unauthorized(&call));
    }

    let linked_asg = if let Some(aid) = quiz.assignment_id {
        store::find_active_assignment_meta(pool, course.id, aid).await?
    } else {
        None
    };
    if call.params.has("assignment_overrides")
        && linked_asg.as_ref().is_some_and(|a| a.post_to_sis)
    {
        return Err(Fallback("learning_object_dates update quiz post_to_sis overrides"));
    }

    let parse_dt = |key: &str, cur: Option<NaiveDateTime>| -> Option<NaiveDateTime> {
        if !call.params.has(key) {
            return cur;
        }
        match call.params.value(key) {
            None | Some(Param::Null) => None,
            Some(p) => match p.text() {
                None | Some("") => None,
                Some(s) => crate::time_parse::ar_cast(&zone, s, now),
            },
        }
    };
    let fancy = |d: NaiveDateTime| zone.local_to_utc(fancy_midnight(zone.utc_to_local(d)));
    let raw_due = parse_dt("due_at", quiz.due_at);
    let new_due = if raw_due != quiz.due_at {
        raw_due.map(fancy)
    } else {
        quiz.due_at
    };
    let new_unlock = parse_dt("unlock_at", quiz.unlock_at);
    let raw_lock = parse_dt("lock_at", quiz.lock_at);
    let new_lock = if raw_lock != quiz.lock_at {
        raw_lock.map(fancy)
    } else {
        quiz.lock_at
    };
    let new_ov = call
        .params
        .value("only_visible_to_overrides")
        .map(param_to_bool)
        .unwrap_or(quiz.only_visible_to_overrides);

    if quiz.assignment_id.is_some()
        && super::api_crud::due_outside_availability(new_due, new_unlock, new_lock)
        && !call.params.has("assignment_overrides")
    {
        let has_ov = match quiz.assignment_id {
            Some(aid) => store::any_override_row(pool, aid).await?,
            None => false,
        };
        if !has_ov {
            return Ok(call.enc.render(
                StatusCode::UNPROCESSABLE_ENTITY,
                json!({
                    "errors": [{
                        "error_code": "must be between availability dates",
                        "field": "due_at",
                        "message": "must be between availability dates"
                    }]
                }),
            ));
        }
    }

    let ov_plan = if call.params.has("assignment_overrides") {
        let uid = me.expect("require_user");
        let module_ids = store::context_module_ids_for_content(pool, "Quizzes::Quiz", quiz.id).await?;
        let existing =
            store::active_overrides_for_object_with_modules(pool, "quiz_id", quiz.id, &module_ids).await?;
        match super::overrides::try_prepare_sync_object_overrides(
            pool,
            course.id,
            existing,
            linked_asg.as_ref().and_then(|a| a.group_category_id),
            true,
            false,
            call.params.value("assignment_overrides"),
            &mut perm,
            uid,
            &super::overrides::ZoneNow::of(&call.ctx).await?,
        )
        .await?
        {
            Ok(plan) => Some(plan),
            Err(err_json) => return Ok(call.enc.render(StatusCode::UNPROCESSABLE_ENTITY, err_json)),
        }
    } else {
        None
    };

    let _overrides_affected = ov_plan.as_ref().map_or(0, |p| p.affected_count());
    let quiz_needs_slm = match quiz.assignment_id {
        Some(aid) => {
            store::course_has_student_enrollments(pool, course.id).await?
                || store::assignment_has_any_submissions(pool, aid).await?
        }
        None => false,
    };
    let quiz_deprioritize = if quiz_needs_slm && call.ctx.app.test_mode {
        perm.ask(|p| p.feature_enabled(p.site_admin(), "deprioritize_section_overrides_for_nonactive_enrollments"))
            .await?
    } else {
        false
    };
    let smart_alert_active = if let Some(ref la) = linked_asg {
        new_due != quiz.due_at
            && cmeta.workflow_state == "available"
            && la.workflow_state == "published"
            && canvas_db::quizzes_store::course_active_now(pool, course.id, now).await?
    } else {
        false
    };

    let mut quiz_leading: Vec<&str> = vec!["context_id"];
    if call.params.has("due_at") {
        quiz_leading.push("due_at");
        if call
            .params
            .value("due_at")
            .and_then(|p| p.text())
            .is_some_and(|s| !s.contains(':'))
        {
            quiz_leading.push("lock_at");
        }
    }
    if quiz.assignment_id.is_some() {
        quiz_leading.push("only_visible_to_overrides");
    }
    for k in ["unlock_at", "lock_at", "only_visible_to_overrides"] {
        if call.params.has(k) && !quiz_leading.contains(&k) {
            quiz_leading.push(k);
        }
    }
    if quiz.assignment_id.is_some() {
        quiz_leading.extend([
            "workflow_state",
            "points_possible",
            "quiz_type",
            "ip_filter",
            "time_limit",
            "hide_results",
            "show_correct_answers_at",
            "hide_correct_answers_at",
            "context_type",
            "title",
            "description",
            "cant_go_back",
            "show_correct_answers_last_attempt",
            "assignment_id",
            "last_assignment_id",
            "require_lockdown_browser_for_results",
            "question_count",
        ]);
    } else {
        quiz_leading.extend([
            "workflow_state",
            "quiz_type",
            "ip_filter",
            "time_limit",
            "hide_results",
            "show_correct_answers_at",
            "hide_correct_answers_at",
            "context_type",
            "title",
            "points_possible",
            "description",
            "cant_go_back",
            "show_correct_answers_last_attempt",
            "assignment_id",
            "require_lockdown_browser_for_results",
            "question_count",
        ]);
    }

    store::update_quiz_dates_only(
        pool,
        quiz.id,
        quiz.assignment_id,
        new_due,
        new_unlock,
        new_lock,
        new_ov,
        &quiz_leading,
        now,
    )
    .await?;
    if let (Some(aid), Some(la)) = (quiz.assignment_id, linked_asg.as_ref()) {
        let (all_day, all_day_date) = super::all_day_interpretation(
            new_due.map(|d| zone.utc_to_local(d)),
            la.due_at.map(|d| zone.utc_to_local(d)),
            la.all_day,
            la.all_day_date,
        );
        if all_day != la.all_day || all_day_date != la.all_day_date {
            store::update_assignment_dates_only(
                pool,
                aid,
                new_due,
                new_unlock,
                new_lock,
                all_day,
                all_day_date,
                new_ov,
                now,
            )
            .await?;
        }
    }
    let mut mc_changed: Vec<&'static str> = Vec::new();
    if new_due != quiz.due_at {
        mc_changed.push("due_at");
    }
    if new_unlock != quiz.unlock_at {
        mc_changed.push("unlock_at");
    }
    if new_lock != quiz.lock_at {
        mc_changed.push("lock_at");
    }
    if !mc_changed.is_empty() {
        let mid = canvas_db::master_courses::content_migration_id(pool, "Quizzes::Quiz", quiz.id).await?;
        crate::master_courses::mark_downstream_if_child(
            pool,
            "Quizzes::Quiz",
            quiz.id,
            mid.as_deref(),
            canvas_db::master_courses::RestrictedModel::Quiz,
            &mc_changed,
            false,
            now,
        )
        .await?;
    }

    if let Some(ref plan) = ov_plan {
        // `default_values`: the quiz's version after `quiz.update!`
        let version = canvas_db::quizzes_store::version_number(pool, "Quizzes::Quiz", quiz.id).await?;
        let target = store::OverrideObjectTarget::Quiz {
            id: quiz.id,
            version: version as i32,
            assignment_id: quiz.assignment_id,
            assignment_version: linked_asg.as_ref().map(|a| a.version_number.unwrap_or(0)),
        };
        let (_, saves) = super::overrides::apply_sync_object_overrides(
            pool,
            Some(course.root_account_id),
            target,
            plan,
            now,
        )
        .await?;
        super::overrides::write_override_versions(pool, &saves, now).await?;
    }

    if let Some(aid) = quiz.assignment_id {
        if smart_alert_active {
            canvas_db::quizzes_store::sync_due_date_smart_alert(pool, aid, new_due, now).await?;
        }
        if quiz_needs_slm {
            if call.ctx.app.test_mode {
                // `SubmissionLifecycleManager.recompute(quiz.assignment, update_grades: true, executing_user: @current_user)`
                super::slm::recompute(
                    pool,
                    &super::slm::SlmRun {
                        course_id: course.id,
                        root_account_id: course.root_account_id,
                        assignment_ids: &[aid],
                        update_grades: true,
                        deprioritize_nonactive: quiz_deprioritize,
                        checkpoints: false,
                        executing_user: me,
                        late_policy: true,
                    },
                    now,
                )
                .await?;
            } else {
                super::enqueue_slm_recompute(
                    pool,
                    course.id,
                    vec![aid],
                    true,
                    me,
                    "rust:learning_object_dates#update_quiz",
                    now,
                )
                .await?;
            }
        }
    }

    Ok(no_content_response())
}

// ---------------------------------------------------------------------------
// `convert_tag_overrides_to_adhoc_overrides` across all 4 learning objects
// ---------------------------------------------------------------------------

#[allow(clippy::too_many_arguments)]
async fn run_convert_tag_overrides(
    call: &Call,
    pool: &canvas_db::PgPool,
    course_id: i64,
    root_account_id: i64,
    col_name: &'static str,
    object_id: i64,
    sort_by_due_at: bool,
    me: Option<i64>,
    now: NaiveDateTime,
) -> Result<Response, Fallback> {
    let mut tag_ovs = store::find_tag_overrides_for_object(pool, col_name, object_id).await?;
    if tag_ovs.is_empty() {
        return Ok(no_content_response());
    }
    let needs_slm = col_name == "assignment_id"
        && (store::course_has_student_enrollments(pool, course_id).await?
            || store::assignment_has_any_submissions(pool, object_id).await?);
    let deprioritize_nonactive = if needs_slm && call.ctx.app.test_mode {
        let gscope = GroupScope { courses: vec![CourseId(course_id)], ..Default::default() };
        let mut perm = CwPerm::load(call, &gscope, &CourseworkScope::default()).await?;
        perm.ask(|p| p.feature_enabled(p.site_admin(), "deprioritize_section_overrides_for_nonactive_enrollments"))
            .await?
    } else {
        false
    };

    // Match `TagOverrideConverter#sort_overrides`:
    // sort non-nil ascending, append nils, then reverse -> nils first, then latest date descending.
    let mut nil_ovs: Vec<store::TagOverrideRow> = Vec::new();
    let mut dated_ovs: Vec<store::TagOverrideRow> = Vec::new();
    for ov in tag_ovs.drain(..) {
        let key = if sort_by_due_at { ov.due_at } else { ov.lock_at };
        if key.is_none() {
            nil_ovs.push(ov);
        } else {
            dated_ovs.push(ov);
        }
    }
    dated_ovs.sort_by_key(|ov| if sort_by_due_at { ov.due_at } else { ov.lock_at });
    dated_ovs.extend(nil_ovs);
    dated_ovs.reverse();

    let mut already: HashSet<i64> = store::adhoc_overridden_student_ids(pool, col_name, object_id)
        .await?
        .into_iter()
        .collect();

    let mut to_create: Vec<(store::TagOverrideRow, Vec<i64>)> = Vec::new();
    let mut to_delete_ids: Vec<i64> = Vec::with_capacity(dated_ovs.len());
    for ov in dated_ovs {
        to_delete_ids.push(ov.id);
        let Some(gid) = ov.set_id else { continue };
        let members = store::accepted_group_member_ids(pool, gid).await?;
        let mut chosen = Vec::new();
        for uid in members {
            if already.insert(uid) {
                chosen.push(uid);
            }
        }
        if !chosen.is_empty() {
            to_create.push((ov, chosen));
        }
    }

    store::convert_tag_overrides_tx(
        pool,
        col_name,
        object_id,
        root_account_id,
        &to_create,
        &to_delete_ids,
        now,
    )
    .await?;

    if needs_slm {
        if call.ctx.app.test_mode {
            // each converted override's `after_commit` recompute, outside `with_executing_user`
            let checkpoints = super::slm::checkpoints(call, course_id, &[object_id]).await.map_err(Fallback::after_write)?;
            super::slm::recompute(
                pool,
                &super::slm::SlmRun {
                    course_id,
                    root_account_id,
                    assignment_ids: &[object_id],
                    update_grades: true,
                    deprioritize_nonactive,
                    checkpoints,
                    executing_user: None,
                    late_policy: true,
                },
                now,
            )
            .await?;
        } else {
            super::enqueue_slm_recompute(
                pool,
                course_id,
                vec![object_id],
                true,
                me,
                "rust:learning_object_dates#convert_tag_overrides",
                now,
            )
            .await?;
        }
    }

    Ok(no_content_response())
}

async fn convert_tag_overrides_assignment_action(
    call: Call,
    raw_course: String,
    raw_asg: String,
    lang: Option<String>,
) -> Outcome {
    english(&call, lang.as_deref()).await?;
    if let Some(res) = require_user(&call)? {
        return Ok(res);
    }
    let course = match find_course(&call, &raw_course).await? {
        Ok(c) => c,
        Err(res) => return Ok(res),
    };
    english_context(&call, &course).await?;

    let asg_id = parse_id(strip_json(&raw_asg), "assignment_id")?;
    let pool = call.ctx.app.db.default_pool();
    let Some(asg) = store::find_active_assignment_meta(pool, course.id, asg_id).await? else {
        return Ok(call.error(ApiError::NotFound));
    };

    let me = call.ctx.login.as_ref().map(|l| l.user.id);
    let now = call.ctx.clock.now_naive();
    let need = AssignmentNeed {
        course: Some(course.id),
        assignments: vec![asg_id],
        viewer: me,
        ..AssignmentNeed::default()
    };
    let rows = AssignmentRows::load(pool, &need, call.ctx.domain_root_account.id, now).await?;
    let (gscope, cw_scope) = rows.policy_scopes(me, call.ctx.domain_root_account.id);
    let mut perm = CwPerm::load(&call, &gscope, &cw_scope).await?;
    let allowed = perm
        .ask(|p| p.grants(&p.facts.coursework.assignments[&asg_id], me.map(UserId), "manage_assign_to"))
        .await?;
    if !allowed {
        return Ok(unauthorized(&call));
    }
    if asg.has_sub_assignments {
        let root = asg.root_account_id.unwrap_or(course.root_account_id);
        super::checkpoints::convert_checkpointed_tag_overrides(&call, course.id, root, asg_id, now).await?;
        return Ok(no_content_response());
    }

    run_convert_tag_overrides(
        &call,
        pool,
        course.id,
        asg.root_account_id.unwrap_or(course.root_account_id),
        "assignment_id",
        asg_id,
        true,
        me,
        now,
    )
    .await
}

async fn convert_tag_overrides_discussion_action(
    call: Call,
    raw_course: String,
    raw_topic: String,
    lang: Option<String>,
) -> Outcome {
    english(&call, lang.as_deref()).await?;
    if let Some(res) = require_user(&call)? {
        return Ok(res);
    }
    let course = match find_course(&call, &raw_course).await? {
        Ok(c) => c,
        Err(res) => return Ok(res),
    };
    english_context(&call, &course).await?;

    let topic_id = parse_id(strip_json(&raw_topic), "discussion_topic_id")?;
    let pool = call.ctx.app.db.default_pool();
    let Some(topic) = store::find_course_discussion_topic(pool, course.id, topic_id).await? else {
        return Ok(call.error(ApiError::NotFound));
    };

    let me = call.ctx.login.as_ref().map(|l| l.user.id);
    let now = call.ctx.clock.now_naive();
    let scope = GroupScope {
        users: me.map(UserId).into_iter().collect(),
        courses: vec![CourseId(course.id)],
        ..Default::default()
    };
    let cw = CourseworkScope {
        discussion_topics: vec![topic.id],
        assignments: topic.assignment_id.into_iter().collect(),
        ..Default::default()
    };
    let mut perm = CwPerm::load(&call, &scope, &cw).await?;
    let allowed = perm
        .ask(|p| {
            p.facts
                .coursework
                .discussion_topics
                .get(&topic.id)
                .is_some_and(|dt| p.grants(dt, me.map(UserId), "manage_assign_to"))
        })
        .await?;
    if !allowed {
        return Ok(unauthorized(&call));
    }

    if let Some(aid) = topic.assignment_id {
        if let Some(asg) = store::find_active_assignment_meta(pool, course.id, aid).await? {
            if asg.has_sub_assignments {
                let root = asg.root_account_id.unwrap_or(course.root_account_id);
                super::checkpoints::convert_checkpointed_tag_overrides(&call, course.id, root, aid, now).await?;
                return Ok(no_content_response());
            }
            return run_convert_tag_overrides(
                &call,
                pool,
                course.id,
                asg.root_account_id.unwrap_or(course.root_account_id),
                "assignment_id",
                aid,
                true,
                me,
                now,
            )
            .await;
        }
    }

    run_convert_tag_overrides(
        &call,
        pool,
        course.id,
        course.root_account_id,
        "discussion_topic_id",
        topic.id,
        false,
        me,
        now,
    )
    .await
}

async fn convert_tag_overrides_page_action(
    call: Call,
    raw_course: String,
    raw_url: String,
    lang: Option<String>,
) -> Outcome {
    english(&call, lang.as_deref()).await?;
    if let Some(res) = require_user(&call)? {
        return Ok(res);
    }
    let course = match find_course(&call, &raw_course).await? {
        Ok(c) => c,
        Err(res) => return Ok(res),
    };
    english_context(&call, &course).await?;

    let pool = call.ctx.app.db.default_pool();
    let url_or_id = strip_json(&raw_url);
    let Some(page) = store::find_course_wiki_page(pool, course.id, url_or_id).await? else {
        return Ok(call.error(ApiError::NotFound));
    };

    let me = call.ctx.login.as_ref().map(|l| l.user.id);
    let now = call.ctx.clock.now_naive();
    let allowed = check_wiki_page_manage_assign_to(&call, course.id, page.wiki_id, page.id, me).await?;
    if !allowed {
        return Ok(unauthorized(&call));
    }

    run_convert_tag_overrides(
        &call,
        pool,
        course.id,
        course.root_account_id,
        "wiki_page_id",
        page.id,
        false,
        me,
        now,
    )
    .await
}

async fn convert_tag_overrides_quiz_action(
    call: Call,
    raw_course: String,
    raw_quiz: String,
    lang: Option<String>,
) -> Outcome {
    english(&call, lang.as_deref()).await?;
    if let Some(res) = require_user(&call)? {
        return Ok(res);
    }
    let course = match find_course(&call, &raw_course).await? {
        Ok(c) => c,
        Err(res) => return Ok(res),
    };
    english_context(&call, &course).await?;

    let quiz_id = parse_id(strip_json(&raw_quiz), "quiz_id")?;
    let pool = call.ctx.app.db.default_pool();
    let Some(quiz) = store::find_course_quiz(pool, course.id, quiz_id).await? else {
        return Ok(call.error(ApiError::NotFound));
    };

    let me = call.ctx.login.as_ref().map(|l| l.user.id);
    let now = call.ctx.clock.now_naive();
    let scope = GroupScope {
        users: me.map(UserId).into_iter().collect(),
        courses: vec![CourseId(course.id)],
        ..Default::default()
    };
    let mut perm = CwPerm::load(&call, &scope, &CourseworkScope::default()).await?;
    let allowed = perm
        .ask(|p| {
            me.is_some()
                && p.grants(
                    &p.facts.courses[&CourseId(course.id)],
                    me.map(UserId),
                    "manage_assignments_edit",
                )
        })
        .await?;
    if !allowed {
        return Ok(unauthorized(&call));
    }

    run_convert_tag_overrides(
        &call,
        pool,
        course.id,
        course.root_account_id,
        "quiz_id",
        quiz.id,
        true,
        me,
        now,
    )
    .await
}

pub async fn show_module(
    State(app): State<AppState>,
    Path((course, module)): Path<(String, String)>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve(app, req, move |call| show_module_action(call, course, module, lang)).await
}

/// `GET .../files/:attachment_id/date_details` and its `PUT`: both stop in
/// `check_authorized_action` while `differentiated_files` is off.
pub async fn file_date_details(
    State(app): State<AppState>,
    Path((course, file)): Path<(String, String)>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    let is_put = req.method() == axum::http::Method::PUT;
    api::serve_json(app, req, move |call| file_action(call, course, file, is_put, lang)).await
}

async fn file_action(call: Call, raw_course: String, raw_file: String, is_put: bool, lang: Option<String>) -> Outcome {
    english(&call, lang.as_deref()).await?;
    if let Some(res) = require_user(&call)? {
        return Ok(res);
    }
    let course = match find_course(&call, &raw_course).await? {
        Ok(c) => c,
        Err(res) => return Ok(res),
    };
    english_context(&call, &course).await?;
    let pool = call.ctx.app.db.default_pool();
    let id = parse_id(strip_json(&raw_file), "attachment_id")?;
    let Some(att) = store::find_active_attachment_for_lod(pool, course.id, id).await? else {
        return Ok(call.error(ApiError::NotFound));
    };
    let site_admin = crate::site_admin::id(&call.ctx).await?;
    let env = canvas_flags::Env {
        pool,
        registry: &call.ctx.app.flags,
        site_admin_id: Some(site_admin),
        domain_root_account_id: Some(call.ctx.domain_root_account.id),
        local: call.ctx.app.test_mode,
    };
    let target = canvas_flags::Target::account(&env, site_admin).await.map_err(api::raised::db_err)?;
    if !env.feature_enabled(&target, "differentiated_files").await.map_err(api::raised::db_err)? {
        return Ok(call.error(ApiError::Json(
            StatusCode::BAD_REQUEST,
            json!({ "error": "This API does not support files." }),
        )));
    }
    let me = call.ctx.login.as_ref().map(|l| l.user.id);
    let now = call.ctx.clock.now_naive();
    let sec_ids = store::active_course_section_ids(pool, course.id).await?;
    let scope = GroupScope {
        users: me.map(UserId).into_iter().collect(),
        courses: vec![CourseId(course.id)],
        course_sections: sec_ids,
        ..Default::default()
    };
    let mut perm = CwPerm::load(&call, &scope, &CourseworkScope::default()).await?;
    let allowed = perm
        .ask(|p| {
            me.is_some()
                && p.grants(
                    &p.facts.courses[&CourseId(course.id)],
                    me.map(UserId),
                    "manage_files_edit",
                )
        })
        .await?;
    if !allowed {
        return Ok(unauthorized(&call));
    }

    if !is_put {
        let route = format!(
            "{}/api/v1/courses/{}/files/{}/date_details",
            call.origin, course.id, att.id
        );
        let module_ids = store::context_module_ids_for_content(pool, "Attachment", att.id).await?;
        let all_ovs =
            store::active_overrides_for_object_with_modules(pool, "attachment_id", att.id, &module_ids).await?;
        let pager = Page::from_params(&call.params, all_ovs.len()).ok_or(Fallback::INVALID_PAGE)?;
        let page_ovs = pager.slice(&all_ovs);
        let link = pager.link_header(&route, &call.params);

        let includes = ruby_array(&call.params, "include").unwrap_or_default();
        let excludes = ruby_array(&call.params, "exclude").unwrap_or_default();
        let checkpoints_enabled = perm
            .ask(|p| p.feature_enabled(AccountId(course.account_id), "discussion_checkpoints"))
            .await?;
        let include_child_due_dates = checkpoints_enabled && !has_str(&excludes, "child_override_due_dates");
        let include_child_pr_dates = has_str(&includes, "child_peer_review_override_dates");

        let visible_users = load_visible_users_for_course(&call, course.id, me, now).await?;
        let overrides_json = render_date_details_overrides(
            &call,
            course.id,
            page_ovs,
            &visible_users,
            &mut perm,
            me,
            true,
            include_child_due_dates,
            include_child_pr_dates,
        )
        .await?;

        let mut hash = Map::new();
        hash.insert("id".into(), att.id.into());
        hash.insert("unlock_at".into(), fmt_time(att.unlock_at));
        hash.insert("lock_at".into(), fmt_time(att.lock_at));
        hash.insert("only_visible_to_overrides".into(), att.only_visible_to_overrides.into());
        hash.insert(
            "visible_to_everyone".into(),
            compute_visible_to_everyone(att.only_visible_to_overrides, false, &module_ids, &all_ovs).into(),
        );
        hash.insert("graded".into(), false.into());
        let att_mid = canvas_db::master_courses::content_migration_id(pool, "Attachment", att.id).await?;
        if let Some(locks) = blueprint_date_locks_for_migration_id(pool, att_mid.as_deref()).await? {
            hash.insert("blueprint_date_locks".into(), Value::Array(locks));
        }
        hash.insert("overrides".into(), Value::Array(overrides_json));

        let mut res = call.json(Value::Object(hash));
        if !link.is_empty() {
            if let Ok(hv) = axum::http::HeaderValue::from_str(&link) {
                res.headers_mut().insert(axum::http::header::LINK, hv);
            }
        }
        return Ok(res);
    }

    if lod_blueprint_date_lock_blocks(
        &call,
        pool,
        canvas_db::master_courses::RestrictedModel::Attachment,
        "Attachment",
        att.id,
    )
    .await?
    {
        return Ok(unauthorized(&call));
    }

    let (zone, _) = super::assignment_zone(&call).await?;
    let parse_dt = |key: &str, cur: Option<NaiveDateTime>| -> Option<NaiveDateTime> {
        if !call.params.has(key) {
            return cur;
        }
        match call.params.value(key) {
            None | Some(Param::Null) => None,
            Some(p) => match p.text() {
                None | Some("") => None,
                Some(s) => super::parse_api_time(&zone, s, now),
            },
        }
    };
    let new_unlock = parse_dt("unlock_at", att.unlock_at);
    let new_lock = parse_dt("lock_at", att.lock_at);
    let new_ov = call
        .params
        .value("only_visible_to_overrides")
        .map(param_to_bool)
        .unwrap_or(att.only_visible_to_overrides);

    let ov_plan = if call.params.has("assignment_overrides") {
        let uid = me.expect("require_user");
        let module_ids = store::context_module_ids_for_content(pool, "Attachment", att.id).await?;
        let existing =
            store::active_overrides_for_object_with_modules(pool, "attachment_id", att.id, &module_ids).await?;
        match super::overrides::try_prepare_sync_object_overrides(
            pool,
            course.id,
            existing,
            None,
            false,
            false,
            call.params.value("assignment_overrides"),
            &mut perm,
            uid,
            &super::overrides::ZoneNow::of(&call.ctx).await?,
        )
        .await?
        {
            Ok(plan) => Some(plan),
            Err(err_json) => return Ok(call.enc.render(StatusCode::UNPROCESSABLE_ENTITY, err_json)),
        }
    } else {
        None
    };

    store::update_attachment_lod_dates(pool, att.id, new_unlock, new_lock, new_ov, now).await?;
    if let Some(ref plan) = ov_plan {
        let (_, saves) = super::overrides::apply_sync_object_overrides(
            pool,
            att.root_account_id.or(Some(course.root_account_id)),
            store::OverrideObjectTarget::Attachment { id: att.id },
            plan,
            now,
        )
        .await?;
        super::overrides::write_override_versions(pool, &saves, now).await?;
    }
    let mut mc_changed: Vec<&'static str> = Vec::new();
    if new_unlock != att.unlock_at {
        mc_changed.push("unlock_at");
    }
    if new_lock != att.lock_at {
        mc_changed.push("lock_at");
    }
    if !mc_changed.is_empty() {
        let att_mid = canvas_db::master_courses::content_migration_id(pool, "Attachment", att.id).await?;
        crate::master_courses::mark_downstream_if_child(
            pool,
            "Attachment",
            att.id,
            att_mid.as_deref(),
            canvas_db::master_courses::RestrictedModel::Attachment,
            &mc_changed,
            false,
            now,
        )
        .await?;
    }
    Ok(no_content_response())
}

async fn show_module_action(call: Call, raw_course: String, raw_module: String, lang: Option<String>) -> Outcome {
    english(&call, lang.as_deref()).await?;
    if let Some(res) = require_user(&call)? {
        return Ok(res);
    }
    let course = match find_course(&call, &raw_course).await? {
        Ok(c) => c,
        Err(res) => return Ok(res),
    };
    english_context(&call, &course).await?;
    let pool = call.ctx.app.db.default_pool();
    let id = parse_id(&raw_module, "context_module_id")?;
    let Some((module_id, unlock_at, migration_id)) =
        canvas_db::unreg_a_rows::course_module(pool, course.id, id).await.map_err(api::raised::db_err)?
    else {
        return Ok(call.error(ApiError::NotFound));
    };
    let me = call.ctx.login.as_ref().map(|l| l.user.id);
    let now = call.ctx.clock.now_naive();
    // ContextModule `can :manage_assign_to` when the course grants
    // `manage_course_content_edit`
    let gscope = GroupScope {
        users: me.map(UserId).into_iter().collect(),
        courses: vec![CourseId(course.id)],
        accounts: vec![AccountId(course.account_id), AccountId(course.root_account_id)],
        ..Default::default()
    };
    let mut cperm = crate::routes::courses::Perm::load(&call, &gscope).await?;
    let allowed = cperm
        .ask(|p| p.grants(&p.facts.courses[&CourseId(course.id)], me.map(UserId), "manage_course_content_edit"))
        .await?;
    if !allowed {
        return Ok(unauthorized(&call));
    }
    let scope = GroupScope {
        users: me.map(UserId).into_iter().collect(),
        courses: vec![CourseId(course.id)],
        ..Default::default()
    };
    let mut perm = CwPerm::load(&call, &scope, &CourseworkScope::default()).await?;
    let route = format!("{}/api/v1/courses/{}/modules/{}/date_details", call.origin, course.id, module_id);
    let all_ovs =
        store::active_overrides_for_object_with_modules(pool, "context_module_id", module_id, &[]).await?;
    let pager = Page::from_params(&call.params, all_ovs.len()).ok_or(Fallback::INVALID_PAGE)?;
    let page_ovs = pager.slice(&all_ovs);
    let link = pager.link_header(&route, &call.params);
    let includes = ruby_array(&call.params, "include").unwrap_or_default();
    let excludes = ruby_array(&call.params, "exclude").unwrap_or_default();
    let checkpoints_enabled = perm
        .ask(|p| p.feature_enabled(AccountId(course.account_id), "discussion_checkpoints"))
        .await?;
    let include_child_due_dates = checkpoints_enabled && !has_str(&excludes, "child_override_due_dates");
    let include_child_pr_dates = has_str(&includes, "child_peer_review_override_dates");
    let visible_users = load_visible_users_for_course(&call, course.id, me, now).await?;
    let overrides_json = render_date_details_overrides(
        &call,
        course.id,
        page_ovs,
        &visible_users,
        &mut perm,
        me,
        true,
        include_child_due_dates,
        include_child_pr_dates,
    )
    .await?;
    // `ContextModule#only_visible_to_overrides`: `assignment_overrides.active.exists?`
    let only_visible = !all_ovs.is_empty();
    let mut hash = Map::new();
    hash.insert("id".into(), module_id.into());
    hash.insert("unlock_at".into(), fmt_time(unlock_at));
    hash.insert("only_visible_to_overrides".into(), only_visible.into());
    hash.insert("visible_to_everyone".into(), (!only_visible).into());
    hash.insert("graded".into(), false.into());
    if let Some(locks) = blueprint_date_locks_for_migration_id(pool, migration_id.as_deref()).await? {
        hash.insert("blueprint_date_locks".into(), Value::Array(locks));
    }
    hash.insert("overrides".into(), Value::Array(overrides_json));
    Ok(api::with_link(call.json(Value::Object(hash)), &link))
}
