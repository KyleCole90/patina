//! The course dashboard (`ui/shared/dashboard-card/graphql`) and the widget
//! dashboard's course grades (`ui/features/widget_dashboard`), read from a
//! user's `legacyNode`.

use std::collections::{BTreeMap, HashMap};

use canvas_db::dashboard_rows::{self as ddb, MenuCourseRow};
use canvas_db::graphql_w31_gradebook as db;
use canvas_policy::Policy;
use canvas_policy::enrollment_facts::{GroupScope, load_groups};
use canvas_policy::facts::Settings;
use canvas_policy::ids::{AccountId, CourseId, UserId};
use serde_json::{Map, Value, json};

use super::super::helpers::{DEFAULT_MAX_PAGE_SIZE, encode_relay_id, legacy_node_id, paginate_connection, var_i64, var_id, var_str};
use super::super::ops_dashboard::other_user_loads;
use super::super::ops_grading::json_f64;
use super::super::raised::db_err;
use super::super::variables::required_variable;
use super::super::{GqlRequest, Outcome, flag_env};
use super::answer;
use super::scheme::Scheme;
use crate::api::Fallback;
use crate::policy_flags::PolicyFlags;
use crate::routes::dashboard::cards::{map_courses_for_menu_parts, menu_courses};

/// The viewer's own `legacyNode(_id: $userID, type: User)`; another user's
/// node (when it loads) with `favoriteCoursesConnection: null`, which
/// returns nil unless `object == current_user`.
async fn own_node(req: &GqlRequest) -> Result<Result<(), Outcome>, Fallback> {
    let Some(raw) = var_id(&req.variables, "userID") else {
        return Ok(Err(required_variable(req, "userID")));
    };
    let target = match legacy_node_id(req, &raw, "User").await {
        Ok(id) => id,
        Err(out) => return Ok(Err(out)),
    };
    if target == req.user_id {
        return Ok(Ok(()));
    }
    let node = if other_user_loads(req, target).await? {
        json!({"__typename": "User", "favoriteCoursesConnection": null})
    } else {
        Value::Null
    };
    Ok(Err(answer(req, json!({"legacyNode": node}), None)))
}

/// `favoriteCoursesConnection { nodes { _id <field> } }` over `courses`.
fn favorites(req: &GqlRequest, courses: &[MenuCourseRow], field: &str, mut value: impl FnMut(&MenuCourseRow) -> Value) -> Outcome {
    let nodes: Vec<Value> = courses
        .iter()
        .map(|c| json!({"__typename": "Course", "_id": c.id.to_string(), field: value(c)}))
        .collect();
    answer(
        req,
        json!({"legacyNode": {"__typename": "User", "favoriteCoursesConnection": {
            "__typename": "CourseConnection", "nodes": nodes}}}),
        None,
    )
}

/// `GetDashboardCards`: `User#menu_courses(nil, observee_user:)` with each
/// course's `CourseDashboardCard`; `full` is the `@include(if: true)` form.
pub(super) async fn cards(req: &GqlRequest, full: bool) -> Outcome {
    if let Err(out) = own_node(req).await? {
        return out;
    }
    let me = req.user_id;
    let ctx = &req.call.ctx;
    let pool = ctx.app.db.default_pool();
    // `dashboard_filter[:observed_user_id].to_i`, then `User.find_by(id:) || current_user`
    let observee = match var_id(&req.variables, "observedUserID").filter(|s| !s.trim().is_empty()) {
        None => None,
        Some(raw) => {
            let id = crate::routes::calendar::ruby_to_i_underscores(&raw);
            let exists = canvas_db::graphql_grading::user_exists(pool, id).await.map_err(db_err)?;
            Some(if exists { id } else { me })
        }
    };
    let (courses, fav_set) = menu_courses(ctx, me, observee, None).await?;
    if !full {
        return favorites(req, &courses, "dashboardCard", |_| json!({"__typename": "CourseDashboardCard"}));
    }
    let locale = crate::api::locale::select(ctx, crate::api::locale::Context::None).await?;
    let origin = crate::notifications::base_url(ctx);
    let mapped = map_courses_for_menu_parts(
        &ctx.app, locale, ctx.domain_root_account.id, ctx.clock.now_naive(), &origin, me, &courses, &fav_set, true,
    )
    .await?;
    let mut by_id: HashMap<i64, Map<String, Value>> = mapped
        .into_iter()
        .filter_map(|card| match card {
            Value::Object(m) => Some((m.get("id").and_then(Value::as_i64)?, m)),
            _ => None,
        })
        .collect();
    favorites(req, &courses, "dashboardCard", |c| by_id.remove(&c.id).map_or(Value::Null, |m| graphql_card(c, m)))
}

/// `CourseForMenuPresenter#to_h` as a `CourseDashboardCard`.
pub(crate) fn graphql_card(c: &MenuCourseRow, mut card: Map<String, Value>) -> Value {
    card.remove("id");
    card.insert("__typename".into(), json!("CourseDashboardCard"));
    card.insert(
        "term".into(),
        json!({"__typename": "Term", "_id": c.enrollment_term_id.to_string(), "name": c.term_name, "id": encode_relay_id("Term", c.enrollment_term_id)}),
    );
    // `course.published?`
    card.insert("published".into(), json!(matches!(c.workflow_state.as_str(), "available" | "completed")));
    if let Some(Value::Array(links)) = card.get_mut("links") {
        for link in links.iter_mut() {
            if let Value::Object(l) = link {
                let css = l.remove("css_class").unwrap_or(Value::Null);
                l.insert("cssClass".into(), css);
                l.insert("__typename".into(), json!("CourseDashboardCardLink"));
            }
        }
    }
    Value::Object(card)
}

/// `GetDashboardActivityStreamSummary`: each menu course's
/// `activityStream { summary }` (`Loaders::ActivityStreamSummaryLoader`).
pub(super) async fn stream_summary(req: &GqlRequest, full: bool) -> Outcome {
    if let Err(out) = own_node(req).await? {
        return out;
    }
    let me = req.user_id;
    let pool = req.call.ctx.app.db.default_pool();
    let (courses, _) = menu_courses(&req.call.ctx, me, None, None).await?;
    let mut summaries = HashMap::new();
    if full {
        for c in &courses {
            summaries.insert(c.id, course_summary(pool, me, c.id).await?);
        }
    }
    favorites(req, &courses, "activityStream", |c| {
        json!({"__typename": "ActivityStream", "summary": summaries.remove(&c.id).unwrap_or_default()})
    })
}

/// One course's stream item counts by type: the first category seen, the
/// count, and the unread count; announcements split off discussion topics.
pub(crate) async fn course_summary(pool: &canvas_db::PgPool, user_id: i64, course_id: i64) -> Result<Vec<Value>, Fallback> {
    stream_summary_for(pool, user_id, Some(("Course", course_id))).await
}

pub(crate) async fn stream_summary_for(pool: &canvas_db::PgPool, user_id: i64, context: Option<(&str, i64)>) -> Result<Vec<Value>, Fallback> {
    let (rows, announcements) = ddb::stream_summary_counts(pool, user_id, context, None).await?;
    let mut full: Vec<((String, Option<String>, String), i64)> = Vec::new();
    for r in rows {
        let key = (r.asset_type, r.notification_category, r.workflow_state);
        match full.iter_mut().find(|(k, _)| *k == key) {
            Some((_, n)) => *n += r.count,
            None => full.push((key, r.count)),
        }
    }
    for (state, n) in announcements {
        let ann = ("Announcement".to_string(), None, state.clone());
        match full.iter_mut().find(|(k, _)| *k == ann) {
            Some((_, c)) => *c = n,
            None => full.push((ann, n)),
        }
        if let Some((_, c)) = full.iter_mut().find(|(k, _)| *k == ("DiscussionTopic".to_string(), None, state.clone())) {
            *c -= n;
        }
    }
    // type -> (category, count, unread)
    let mut by_type: BTreeMap<String, (Option<String>, i64, i64)> = BTreeMap::new();
    for ((kind, category, state), n) in full {
        let entry = by_type.entry(kind).or_insert((category, 0, 0));
        entry.1 += n;
        if state == "unread" {
            entry.2 += n;
        }
    }
    Ok(by_type
        .into_iter()
        .map(|(kind, (category, count, unread))| {
            json!({"__typename": "StreamSummaryItem", "count": count, "notificationCategory": category,
                "type": kind, "unreadCount": unread})
        })
        .collect())
}

/// `GetUserCoursesWithGradesConnection`: `enrollmentsConnection(currentOnly:
/// true)` with each course's grading standard and the enrollment's grades
/// for the course's current grading period.
pub(super) async fn courses_with_grades(req: &GqlRequest) -> Outcome {
    let Some(raw) = var_id(&req.variables, "userId") else {
        return required_variable(req, "userId");
    };
    let target = match legacy_node_id(req, &raw, "User").await {
        Ok(id) => id,
        Err(out) => return out,
    };
    let me = req.user_id;
    if target != me && !other_user_loads(req, target).await? {
        return answer(req, json!({"legacyNode": null}), None);
    }
    let ctx = &req.call.ctx;
    let pool = ctx.app.db.default_pool();
    let root = ctx.domain_root_account.id;
    let now = ctx.clock.now_naive();
    let env = flag_env(&req.call).await?;
    let mut flags = PolicyFlags::new(&ctx.app.flags);

    let viewer_facts = |courses: Vec<i64>| GroupScope {
        users: vec![UserId(me), UserId(target)],
        courses: courses.into_iter().map(CourseId).collect(),
        accounts: vec![AccountId(root)],
        ..Default::default()
    };
    let mut enrollments = if target == me {
        db::current_enrollments(pool, target, None, None).await.map_err(db_err)?
    } else {
        let facts = load_groups(pool, &viewer_facts(Vec::new())).await.map_err(db_err)?;
        let (readable, manage_students) = flags
            .settle(&env, |f| {
                let p = Policy::new(&facts, f, now);
                let u = Some(UserId(me));
                let readable = facts
                    .users
                    .get(&UserId(target))
                    .is_some_and(|t| p.grants(t, u, "read_profile") || p.grants(t, u, "read"));
                let manage = facts.accounts.get(&AccountId(root)).is_some_and(|a| p.grants(a, u, "manage_students"));
                (readable, manage)
            })
            .await
            .map_err(db_err)?;
        if !readable {
            Vec::new()
        } else if manage_students {
            db::current_enrollments(pool, target, Some(root), None).await.map_err(db_err)?
        } else {
            let permitted = db::permitted_course_ids(pool, me, target).await.map_err(db_err)?;
            if permitted.is_empty() {
                Vec::new()
            } else {
                db::current_enrollments(pool, target, None, Some(&permitted)).await.map_err(db_err)?
            }
        }
    };

    let first = var_i64(&req.variables, "first");
    let page = paginate_connection(&enrollments, first, var_str(&req.variables, "after"), None, None, DEFAULT_MAX_PAGE_SIZE);
    let shown: Vec<usize> = page.edges.iter().map(|(i, _)| i - 1).collect();
    let page_info = json!({"__typename": "TotalCountPageInfo", "hasNextPage": page.has_next_page,
        "hasPreviousPage": page.has_previous_page, "startCursor": page.start_cursor, "endCursor": page.end_cursor});
    let shown: Vec<db::CurrentEnrollment> = shown.into_iter().map(|i| enrollments[i].clone()).collect();
    enrollments.clear();

    let mut course_ids: Vec<i64> = shown.iter().map(|e| e.course_id).collect();
    course_ids.sort_unstable();
    course_ids.dedup();
    let facts = load_groups(pool, &viewer_facts(course_ids.clone())).await.map_err(db_err)?;
    // `Score#grants_right?(viewer, :read)` per course
    let reads: HashMap<i64, (bool, bool)> = flags
        .settle(&env, |f| {
            let p = Policy::new(&facts, f, now);
            let u = Some(UserId(me));
            let parent = facts.users.get(&UserId(target)).is_some_and(|t| p.grants(t, u, "read_as_parent"));
            course_ids
                .iter()
                .map(|cid| {
                    let staff = facts
                        .courses
                        .get(&CourseId(*cid))
                        .is_some_and(|c| p.grants(c, u, "manage_grades") || p.grants(c, u, "view_all_grades"));
                    (*cid, (staff, parent))
                })
                .collect()
        })
        .await
        .map_err(db_err)?;
    let periods = ddb::current_grading_period_ids_for_courses(pool, &course_ids, now).await.map_err(db_err)?;
    let ids: Vec<i64> = shown.iter().map(|e| e.id).collect();
    let scores = db::enrollment_scores(pool, &ids).await.map_err(db_err)?;
    let mut schemes: HashMap<i64, Scheme> = HashMap::new();
    let mut nodes = Vec::with_capacity(shown.len());
    for e in &shown {
        if !schemes.contains_key(&e.course_id) {
            schemes.insert(e.course_id, Scheme::load(pool, e.course_id, e.course_account_id, &e.course_state).await?);
        }
        let scheme = &schemes[&e.course_id];
        let (staff, parent) = reads.get(&e.course_id).copied().unwrap_or_default();
        let hide_final = Settings::parse(e.course_settings.as_deref()).truthy("hide_final_grades");
        let can_read = staff || parent || (target == me && !hide_final);
        let period = periods.get(&e.course_id).copied().flatten();
        let score = scores.iter().find(|s| {
            s.enrollment_id == e.id && if let Some(gp) = period { s.grading_period_id == Some(gp) } else { s.course_score }
        });
        let grades = if can_read {
            let (current, fin, over) = score.map_or((None, None, None), |s| (s.current_score, s.final_score, s.override_score));
            json!({"__typename": "Grades",
                "currentScore": json_f64(current), "currentGrade": scheme.grade(current),
                "finalScore": json_f64(fin), "finalGrade": scheme.grade(fin),
                "overrideScore": json_f64(over), "overrideGrade": if over.is_some() { scheme.grade(over) } else { Value::Null }})
        } else {
            Value::Null
        };
        nodes.push(json!({"__typename": "Enrollment",
            "course": {"__typename": "Course", "_id": e.course_id.to_string(), "name": e.course_name, "courseCode": e.course_code,
                "gradingStandard": {"__typename": "GradingStandard", "data": scheme.data()}},
            "updatedAt": super::super::helpers::iso8601(e.updated_at),
            "grades": grades}));
    }
    answer(
        req,
        json!({"legacyNode": {"__typename": "User", "_id": target.to_string(), "enrollmentsConnection": {
            "__typename": "EnrollmentConnection", "nodes": nodes, "pageInfo": page_info}}}),
        None,
    )
}
