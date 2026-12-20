//! `Types::AssignmentType#submissions_connection`: `SubmissionSearch`
//! (`lib/submission_search.rb`) with the states, enrollment type and user
//! search filters and the sort orders, and the submission nodes the teacher
//! page reads.

use canvas_db::graphql_reads as rdb;
use canvas_db::graphql_w31_assignments as db;
use canvas_flags::Target;
use canvas_policy::Policy;
use canvas_policy::coursework_facts::{self, CourseworkScope};
use canvas_policy::enrollment_facts::{GroupScope, load_groups};
use canvas_policy::ids::{AccountId, CourseId, UserId};
use serde_json::{Map, Value, json};

use super::super::helpers::{EnrollmentVisibility, encode_relay_id, opt_iso8601};
use super::super::raised::db_err;
use super::super::{GqlRequest, flag_env};
use crate::api::{ApiError, Fallback};
use crate::policy_flags::PolicyFlags;

/// `SubmissionSearchFilterInput` and `orderBy`, as the documents send them.
#[derive(Default)]
pub(super) struct Options {
    pub states: Vec<String>,
    pub enrollment_types: Option<Vec<String>>,
    pub user_search: Option<String>,
    /// `(field, descending)`
    pub orders: Vec<(String, bool)>,
}

/// The viewer's course rights `SubmissionSearch` and the user fields read.
pub(super) struct Rights {
    pub manage_or_view: bool,
    pub view_all: bool,
    pub read_grades: bool,
    pub read_roster: bool,
    pub admin: bool,
    pub login: bool,
    pub email: bool,
    pub sis: bool,
    pub root_email: bool,
}

pub(super) async fn rights(req: &GqlRequest, course_id: i64) -> Result<Rights, Fallback> {
    let pool = req.call.ctx.app.db.default_pool();
    let viewer = UserId(req.user_id);
    let root = AccountId(req.call.ctx.domain_root_account.id);
    let scope = GroupScope { users: vec![viewer], courses: vec![CourseId(course_id)], accounts: vec![root], ..Default::default() };
    let facts = load_groups(pool, &scope).await.map_err(db_err)?;
    let env = flag_env(&req.call).await?;
    let mut flags = PolicyFlags::new(&req.call.ctx.app.flags);
    let now = req.call.ctx.clock.now_naive();
    flags
        .settle(&env, |f| {
            let p = Policy::new(&facts, f, now);
            let can = |r: &str| facts.courses.get(&CourseId(course_id)).is_some_and(|c| p.grants(c, Some(viewer), r));
            let any = |rs: &[&str]| rs.iter().any(|r| can(r));
            Rights {
                manage_or_view: any(&["manage_grades", "view_all_grades"]),
                view_all: can("view_all_grades"),
                read_grades: can("read_grades"),
                read_roster: can("read_roster"),
                admin: any(&["read_as_admin", "view_all_grades", "manage_grades", "manage_students", "allow_course_admin_actions"]),
                login: can("view_user_logins"),
                email: can("read_email_addresses"),
                sis: any(&["read_sis", "manage_sis"]),
                root_email: facts.accounts.get(&root).is_some_and(|a| p.grants(a, Some(viewer), "read_email_addresses")),
            }
        })
        .await
        .map_err(db_err)
}

/// `SubmissionSearch.new(assignment, current_user, session, options).search`:
/// the submission ids in order, or Rails' 400 for a one-letter user search.
pub(super) async fn search(
    req: &GqlRequest,
    a: &rdb::StudentAsgRow,
    t: &db::TeacherAssignment,
    rights: &Rights,
    opts: &Options,
) -> Result<Result<Vec<i64>, axum::response::Response>, Fallback> {
    let pool = req.call.ctx.app.db.default_pool();
    let course_id = a.context_id;
    // `UserSearch.for_user_in_context` runs first: blank finds no one, a
    // one-character term raises `SearchTermHelper::SearchTermTooShortError`
    let term = match opts.user_search.as_deref() {
        Some(term) if term.trim().is_empty() => return Ok(Ok(Vec::new())),
        Some(term) if term.chars().count() < 2 => {
            return Ok(Err(req.call.error(ApiError::Json(
                axum::http::StatusCode::BAD_REQUEST,
                json!({"errors": [{"field": "search_term", "code": "invalid", "message": "2 or more characters is required"}]}),
            ))));
        }
        other => other,
    };
    // `SubmissionSearch#add_filters`: graders and participating observers see
    // the users visible to them, others with `read_grades` their own row.
    let mut users: Vec<i64> = if rights.manage_or_view
        || canvas_db::graphql_grading::is_participating_observer(pool, course_id, req.user_id).await.map_err(db_err)?
    {
        let vis = EnrollmentVisibility::load(pool, course_id, req.user_id, rights.read_roster, rights.admin).await?;
        canvas_db::graphql_rows::course_current_user_enrollments(pool, course_id)
            .await
            .map_err(db_err)?
            .into_iter()
            .filter(|e| e.workflow_state != "inactive" && vis.user_scope_admits(e.course_section_id, &e.enrollment_type, &e.workflow_state, e.id))
            .map(|e| e.id)
            .collect()
    } else if rights.read_grades {
        vec![req.user_id]
    } else {
        Vec::new()
    };
    users.sort_unstable();
    users.dedup();
    if let Some(types) = &opts.enrollment_types {
        let typed = db::enrollment_type_users(pool, course_id, types).await.map_err(db_err)?;
        users.retain(|u| typed.contains(u));
    }
    if let Some(term) = term {
        let lower = term.to_lowercase();
        let escaped = lower.replace('\\', "\\\\").replace('%', "\\%").replace('_', "\\_");
        let pattern = format!("%{escaped}%");
        let id = term.bytes().all(|b| b.is_ascii_digit()).then(|| term.parse::<i64>().ok()).flatten();
        users = db::user_search(
            pool,
            &db::UserMatch {
                users: &users,
                pattern: &pattern,
                id,
                login: rights.login,
                sis: rights.sis,
                email: rights.email,
                root_account_id: req.call.ctx.domain_root_account.id,
            },
        )
        .await
        .map_err(db_err)?;
    }
    let anonymize = anonymize_students(pool, t).await?;
    let test_student = if opts.orders.iter().any(|(f, _)| f == "test_student") {
        db::test_student(pool, course_id).await.map_err(db_err)?
    } else {
        None
    };
    let orders: Vec<db::Order<'_>> = opts.orders.iter().map(|(f, d)| (f.as_str(), *d)).collect();
    let ids = db::search(
        pool,
        &db::SearchQuery {
            assignment_id: a.id,
            states: &opts.states,
            users: &users,
            orders: &orders,
            anonymous_names: anonymize || new_quizzes_anonymous_participants(t.settings.as_deref()),
            anonymize,
            group_category_id: t.group_category_id,
            test_student,
            viewer: req.user_id,
            collation: crate::api::locale::collation("en"),
        },
    )
    .await
    .map_err(db_err)?;
    Ok(Ok(ids))
}

/// How the submission nodes are built.
pub(super) struct NodeOpts<'a> {
    /// `submissionHistoriesConnection(filter: {states:})`, when selected
    pub history_states: Option<&'a [&'a str]>,
}

/// The `Submission` nodes for `ids`: `SubmissionInterface` fields (as the
/// student page builds them), `excused`, `user` and the histories.
pub(super) async fn nodes(
    req: &GqlRequest,
    a: &rdb::StudentAsgRow,
    t: &db::TeacherAssignment,
    rights: &Rights,
    ids: &[i64],
    o: &NodeOpts<'_>,
) -> Result<Vec<Value>, Fallback> {
    let pool = req.call.ctx.app.db.default_pool();
    let mut subs = Vec::with_capacity(ids.len());
    for id in ids {
        if let Some(s) = rdb::student_submission(pool, *id).await.map_err(db_err)? {
            subs.push(s);
        }
    }
    let user_ids: Vec<i64> = subs.iter().map(|s| s.user_id).collect();
    let users = db::users(pool, &user_ids).await.map_err(db_err)?;
    let emails = user_emails(req, a.context_id, rights, &user_ids).await?;
    let env = flag_env(&req.call).await?;
    let honor_anonymous = match env.site_admin_id {
        Some(sa) => {
            let target = Target::account(&env, sa).await.map_err(db_err)?;
            env.feature_enabled(&target, "graphql_honor_anonymous_grading").await.unwrap_or(false)
        }
        None => false,
    };
    let anonymize = anonymize_students(pool, t).await?;
    let quiz_anonymous = new_quizzes_anonymous_participants(t.settings.as_deref());
    let mut out = Vec::with_capacity(subs.len());
    for s in &subs {
        let (_, can_read_grade) = super::super::ops_reads::submission_rights(req, a.context_id, a.id, s).await?;
        let mut node = super::super::ops_reads::student_submission_json(req, a, s, can_read_grade).await?;
        // `Submission#can_read_submission_user_name?`
        let names = !(s.user_id != req.user_id && (anonymize || quiz_anonymous))
            && (a.anonymous_peer_reviews != Some(true) || s.user_id == req.user_id || rights.view_all);
        let user = match users.iter().find(|u| u.id == s.user_id) {
            Some(_) if honor_anonymous && !names => Value::Null,
            Some(u) => user_json(req, u, emails.iter().find(|(id, _)| *id == u.id).and_then(|(_, e)| e.clone())).await?,
            None => Value::Null,
        };
        let histories = match o.history_states {
            Some(states) => json!({"__typename": "SubmissionHistoryConnection",
                "nodes": histories(req, a, s, states).await?}),
            None => Value::Null,
        };
        if let Some(m) = node.as_object_mut() {
            m.insert("excused".into(), json!(s.excused == Some(true)));
            m.insert("user".into(), user);
            m.insert("submissionHistoriesConnection".into(), histories);
        }
        out.push(node);
    }
    Ok(out)
}

/// `UserType#email` for each user: the domain root's or the user's
/// `read_email_addresses`.
async fn user_emails(req: &GqlRequest, course_id: i64, rights: &Rights, ids: &[i64]) -> Result<Vec<(i64, Option<String>)>, Fallback> {
    let pool = req.call.ctx.app.db.default_pool();
    let readable: Vec<bool> = if rights.root_email {
        vec![true; ids.len()]
    } else {
        let me = UserId(req.user_id);
        let mut users: Vec<UserId> = ids.iter().copied().map(UserId).collect();
        users.push(me);
        let scope = GroupScope { users, courses: vec![CourseId(course_id)], ..Default::default() };
        let facts = load_groups(pool, &scope).await.map_err(db_err)?;
        let env = flag_env(&req.call).await?;
        let mut flags = PolicyFlags::new(&req.call.ctx.app.flags);
        let now = req.call.ctx.clock.now_naive();
        flags
            .settle(&env, |f| {
                let p = Policy::new(&facts, f, now);
                ids.iter()
                    .map(|id| *id == req.user_id || facts.users.get(&UserId(*id)).is_some_and(|u| p.grants(u, Some(me), "read_email_addresses")))
                    .collect()
            })
            .await
            .map_err(db_err)?
    };
    let mut out = Vec::with_capacity(ids.len());
    for (id, ok) in ids.iter().zip(readable) {
        let email = if ok {
            canvas_db::graphql_dashboard::user_default_email(pool, *id).await.map_err(db_err)?
        } else {
            None
        };
        out.push((*id, email));
    }
    Ok(out)
}

async fn user_json(req: &GqlRequest, u: &db::UserRow, email: Option<String>) -> Result<Value, Fallback> {
    let avatar = super::super::helpers::resolve_avatar_url(
        req,
        u.id,
        u.avatar_image_url.as_deref(),
        u.avatar_image_source.as_deref(),
        u.avatar_state.as_deref(),
        false,
    )
    .await?;
    Ok(json!({
        "__typename": "User",
        "id": encode_relay_id("User", u.id),
        "_id": u.id.to_string(),
        "name": u.name,
        "shortName": u.short_name.clone().or_else(|| u.name.clone()),
        "sortableName": u.sortable_name,
        "avatarUrl": avatar,
        "email": email,
    }))
}

/// `SubmissionType#submission_histories_connection(filter: {states:})`
/// with the current submission included: each version's
/// `attempt`, `score` (when the viewer can read its grade) and `submittedAt`.
async fn histories(req: &GqlRequest, a: &rdb::StudentAsgRow, s: &rdb::StudentSubRow, states: &[&str]) -> Result<Vec<Value>, Fallback> {
    let pool = req.call.ctx.app.db.default_pool();
    let versions = canvas_db::submissions_rows::submission_versions_for_submissions(pool, &[s.id]).await.map_err(db_err)?;
    let Some(base) = canvas_db::serializer_assignment_rows::submissions(pool, &[s.id]).await.map_err(db_err)?.pop() else {
        return Ok(vec![]);
    };
    let history = canvas_serializers::submissions_ext::submission_history(&base, &versions)?;
    let scope = GroupScope {
        users: vec![UserId(req.user_id), UserId(s.user_id)],
        courses: vec![CourseId(a.context_id)],
        ..Default::default()
    };
    let mut facts = load_groups(pool, &scope).await.map_err(db_err)?;
    let cw = CourseworkScope { submissions: vec![s.id], assignments: vec![a.id], ..Default::default() };
    coursework_facts::load(pool, &mut facts, &cw).await.map_err(db_err)?;
    let env = flag_env(&req.call).await?;
    let mut flags = PolicyFlags::new(&req.call.ctx.app.flags);
    let now = req.call.ctx.clock.now_naive();
    let mut out = Vec::new();
    for (model, _) in history.into_iter().filter(|(m, _)| states.contains(&m.workflow_state.as_str())) {
        let Some(mut row) = facts.coursework.submissions.get(&s.id).cloned() else { break };
        row.workflow_state.clone_from(&model.workflow_state);
        row.submission_type.clone_from(&model.submission_type);
        row.score = model.score;
        row.submitted_at = model.submitted_at;
        row.graded_at = model.graded_at;
        row.posted_at = model.posted_at;
        row.excused = model.excused == Some(true);
        row.grade_matches_current_submission = model.grade_matches_current_submission;
        let can_read_grade = flags
            .settle(&env, |f| Policy::new(&facts, f, now).submission_user_can_read_grade(&row, Some(UserId(req.user_id)), false))
            .await
            .map_err(db_err)?;
        let mut m = Map::new();
        m.insert("__typename".into(), json!("SubmissionHistory"));
        m.insert("attempt".into(), json!(model.attempt.unwrap_or(0)));
        m.insert("score".into(), if can_read_grade { json!(model.score) } else { Value::Null });
        m.insert("submittedAt".into(), opt_iso8601(model.submitted_at));
        out.push(Value::Object(m));
    }
    Ok(out)
}

/// `AbstractAssignment#anonymize_students?`
pub(in super::super) async fn anonymize_students(pool: &canvas_db::PgPool, t: &db::TeacherAssignment) -> Result<bool, Fallback> {
    if !t.anonymous_grading {
        return Ok(false);
    }
    if t.moderated_grading {
        return Ok(t.grades_published_at.is_none());
    }
    Ok(!canvas_db::graphql_grading::unposted_anonymous_assignment_ids(pool, &[t.id]).await.map_err(db_err)?.is_empty())
}

/// `AbstractAssignment#new_quizzes_anonymous_participants?`
pub(in super::super) fn new_quizzes_anonymous_participants(settings: Option<&str>) -> bool {
    let Some(v) = settings.and_then(|s| serde_json::from_str::<Value>(s).ok()) else {
        return false;
    };
    match &v["new_quizzes"]["anonymous_participants"] {
        Value::Bool(b) => *b,
        Value::String(s) => matches!(s.as_str(), "true" | "1" | "t"),
        Value::Number(n) => n.as_i64() == Some(1),
        _ => false,
    }
}
