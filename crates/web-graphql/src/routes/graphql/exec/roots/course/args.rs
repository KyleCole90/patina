//! Arguments resolved before course connection pagination.
use super::*;
use helpers::date_time_input;

fn arg(req: &GqlRequest, op: &Op, field: &Sel, name: &str) -> Option<Value> {
    let (_, v) = field.args.iter().find(|(key, _)| key == name)?;
    argument(req, op, v)
}

pub(super) fn error(root: &str, field: &Sel, errors: &mut Vec<Value>, message: &str) {
    errors.push(json!({"message":message,"locations":[{"line":field.pos.line,"column":field.pos.column}],"path":[root,field.key]}));
}

pub(super) async fn include_tags(
    req: &GqlRequest,
    op: &Op,
    course: &Course,
    field: &Sel,
) -> Result<bool, Fallback> {
    Ok(
        arg(req, op, field, "includeNonCollaborative") == Some(Value::Bool(true))
            && course.any(req, MANAGE_TAGS).await?,
    )
}

pub(super) async fn course_users(
    req: &GqlRequest,
    op: &Op,
    course: &Course,
    root: &str,
    field: &Sel,
    errors: &mut Vec<Value>,
) -> Result<Option<Vec<(i64, Option<String>)>>, Fallback> {
    use canvas_db::graphql_people as gp;
    let pool = req.call.ctx.app.db.default_pool();
    if arg(req, op, field, "filter") == Some(Value::Null) {
        return Err(Fallback::nil_method("[]"));
    }
    let f = filter(
        req,
        op,
        field,
        &[
            "enrollmentStates",
            "enrollmentTypes",
            "enrollmentRoleIds",
            "excludeTestStudents",
            "userIds",
            "searchTerm",
        ],
    )?
    .unwrap_or_default();
    let direct = arg(req, op, field, "userIds");
    let before = errors.len();
    let ids = id_list(
        f.get("userIds")
            .filter(|v| !v.is_null())
            .or(direct.as_ref()),
        "User",
        field,
        root,
        errors,
    )?;
    if errors.len() != before {
        return Ok(None);
    }
    let search_term = f
        .get("searchTerm")
        .and_then(Value::as_str)
        .filter(|s| !s.trim().is_empty());
    if search_term.is_some_and(|s| s.chars().count() < 2) {
        error(
            root,
            field,
            errors,
            "search term must be at least 2 characters",
        );
        return Ok(None);
    }
    if !course.any(req, ROSTER).await? {
        let Some([id]) = ids.as_deref() else {
            return Ok(None);
        };
        let viewer = req
            .viewer_id()
            .ok_or_else(|| Fallback::nil_method("global_id"))?;
        if *id != viewer {
            return Ok(None);
        }
    }
    let sort = arg(req, op, field, "sort").unwrap_or_else(|| json!({}));
    if sort.is_null() {
        return Err(Fallback::nil_method("[]"));
    }
    let roles = f
        .get("enrollmentRoleIds")
        .filter(|v| !v.is_null())
        .map(|input| {
            input
                .as_array()
                .map(Vec::as_slice)
                .unwrap_or_else(|| std::slice::from_ref(input))
                .iter()
                .filter_map(|v| v.as_i64().or_else(|| v.as_str()?.parse().ok()))
                .collect::<Vec<_>>()
        });
    let states = strings(f.get("enrollmentStates"), field)?;
    let types = strings(f.get("enrollmentTypes"), field)?;
    let admin = course.any(req, GRADER_ADMIN).await?;
    let limits = crate::routes::graphql::ops_people::section_limits(
        pool,
        course.row.id,
        req.viewer_id().unwrap_or_default(),
    )
    .await?;
    let visibility = match (&limits, admin) {
        (Some(sids), true) => gp::VisibilityFilter::Sections(sids),
        (Some(sids), false) => gp::VisibilityFilter::SectionsLimited(sids),
        (None, true) => gp::VisibilityFilter::Full,
        (None, false) => gp::VisibilityFilter::Limited,
    };
    let query = gp::CourseUsersQuery {
        course_id: course.row.id,
        root_account_id: course.row.root_account_id,
        visibility,
        role_ids: roles.as_deref(),
        states: states.as_deref(),
        types: types.as_deref(),
        user_ids: ids.as_deref(),
        exclude_test_students: f.get("excludeTestStudents") == Some(&Value::Bool(true)),
        search_term,
        search_id: search_term.and_then(|s| s.parse().ok()),
        include_login_search: search_term.is_some()
            && course.any(req, &["view_user_logins"]).await?,
        include_sis_search: search_term.is_some()
            && course.any(req, &["read_sis", "manage_sis"]).await?,
        include_email_search: search_term.is_some()
            && course.any(req, &["read_email_addresses"]).await?,
        sort_field: sort["field"].as_str().unwrap_or_default(),
        sort_desc: sort["direction"] == "desc",
        limit: i64::from(i32::MAX),
    };
    Ok(Some(
        gp::query_course_people_users(pool, &query)
            .await
            .map_err(db_err)?
            .into_iter()
            .map(|u| (u.id, u.name))
            .collect(),
    ))
}

pub(super) async fn submission_filter(
    req: &GqlRequest,
    op: &Op,
    id: i64,
    field: &Sel,
    f: &Map<String, Value>,
) -> Result<db::SubmissionFilter, Fallback> {
    // CourseType accepts sectionIds but only the assignment resolver scopes by section.
    let peer_reviews = f.get("includePeerReviewSubmissions") == Some(&Value::Bool(true))
        && feature(req, None, Some(id), "peer_review_allocation_and_grading").await?;
    let mut order = Vec::new();
    if let Some(input) = arg(req, op, field, "orderBy").filter(|v| !v.is_null()) {
        for item in input
            .as_array()
            .map(Vec::as_slice)
            .unwrap_or_else(|| std::slice::from_ref(&input))
        {
            let key = match item["field"].as_str() {
                Some("_id") => db::SubmissionOrder::Id,
                Some("gradedAt") => db::SubmissionOrder::GradedAt,
                _ => return Err(unported(field)),
            };
            order.push((key, item["direction"] == "descending"));
        }
    }
    let due = f.get("dueBetween");
    Ok(db::SubmissionFilter {
        peer_reviews,
        order,
        submitted_since: date_time_input(f.get("submittedSince")),
        graded_since: date_time_input(f.get("gradedSince")),
        updated_since: date_time_input(f.get("updatedSince")),
        due_start: date_time_input(due.and_then(|v| v.get("start"))),
        due_end: date_time_input(due.and_then(|v| v.get("end"))),
    })
}

pub(super) fn statistic_supported(field: &Sel) -> bool {
    let keys: &[&str] = match field.name.as_str() {
        "submissionsDueCount" | "submissionsSubmittedCount" | "submissionsOverdueCount" => {
            &["startDate", "endDate"]
        }
        "missingSubmissionsCount" => &["onlyCurrentGradingPeriod"],
        "__typename"
        | "submissionsDueThisWeekCount"
        | "submittedSubmissionsCount"
        | "submittedAndGradedCount"
        | "submittedNotGradedCount" => &[],
        _ => return false,
    };
    !field.sub && field.args.iter().all(|(k, _)| keys.contains(&k.as_str()))
}

pub(super) async fn statistics(
    req: &GqlRequest,
    op: &Op,
    course: &Course,
    field: &Sel,
) -> Result<Value, Fallback> {
    let observed = arg(req, op, field, "observedUserId")
        .filter(|v| !v.is_null())
        .map(|v| {
            v.as_str()
                .map(str::to_owned)
                .unwrap_or_else(|| v.to_string())
        });
    let Some(stats) = crate::routes::graphql::ops_extra::course_submission_stats(
        req,
        course.row.id,
        course.row.root_account_id,
        observed.as_deref(),
    )
    .await?
    else {
        return Ok(Value::Null);
    };
    let now = req.call.ctx.clock.now_naive();
    let zone = crate::time_parse::request_zone(&req.call.ctx).await?;
    let date = |v: Option<&Value>| {
        crate::routes::graphql::variables::iso8601_date_time_at(v?.as_str()?, &zone)
    };
    let mut out = Map::new();
    for child in &field.children {
        let value = if child.name == "__typename" {
            json!("SubmissionStatistics")
        } else {
            let range = date(arg(req, op, child, "startDate").as_ref())
                .zip(date(arg(req, op, child, "endDate").as_ref()));
            let current = arg(req, op, child, "onlyCurrentGradingPeriod").is_none_or(|v| v == true);
            json!(stats.count(&child.name, now, current, range))
        };
        out.insert(child.key.clone(), value);
    }
    Ok(Value::Object(out))
}

pub(super) async fn files(
    req: &GqlRequest,
    op: &Op,
    course: &Course,
    root: &str,
    field: &Sel,
    errors: &mut Vec<Value>,
) -> Result<Option<Vec<(i64, Option<String>)>>, Fallback> {
    use canvas_db::submissions_rows;
    if arg(req, op, field, "filter") == Some(Value::Null) {
        return Err(Fallback::nil_method("[]"));
    }
    let f = filter(req, op, field, &["userId", "searchTerm"])?.unwrap_or_default();
    let pool = req.call.ctx.app.db.default_pool();
    let id = course.row.id;
    let scoped = if let Some(user) = f.get("userId").filter(|v| !v.is_null()) {
        let Some(uid) = user.as_i64().or_else(|| user.as_str()?.parse().ok()) else {
            return Ok(Some(vec![]));
        };
        if !submissions_rows::user_exists(pool, uid)
            .await
            .map_err(db_err)?
        {
            return Ok(Some(vec![]));
        }
        Some(uid)
    } else {
        None
    };
    let viewer = req
        .viewer_id()
        .ok_or_else(|| Fallback::nil_method("can_current_user_view_as_user"))?;
    let admin = course.any(req, &["read_as_admin"]).await?;
    let scoped_admin = if let Some(uid) = scoped.filter(|uid| *uid != viewer) {
        let enrolled = admin
            && submissions_rows::user_exists_in_course_enrollments(pool, id, uid)
                .await
                .map_err(db_err)?;
        if !enrolled
            && !crate::auth::can_masquerade(&req.call.ctx, uid, viewer).await?
            && !canvas_db::graphql_dashboard::observed_students_in_courses(pool, viewer, &[id])
                .await
                .map_err(db_err)?
                .contains(&(id, uid))
        {
            error(
                root,
                field,
                errors,
                "You do not have permission to view this course.",
            );
            return Ok(None);
        }
        users_granted(req, id, &[uid], "read_as_admin").await?[0]
    } else {
        admin
    };
    // The scope is lazy. Its SQL only runs when the connection needs rows.
    if field.children.iter().all(|child| {
        child.name == "__typename"
            || child.name == "pageInfo" && child.children.iter().all(|c| c.name == "__typename")
    }) {
        return Ok(Some(Vec::new()));
    }
    if !scoped_admin {
        return Err(files_visibility_error(id));
    }
    let search = f
        .get("searchTerm")
        .and_then(Value::as_str)
        .filter(|s| !s.trim().is_empty());
    Ok(Some(
        db::course_attachments(pool, id, search)
            .await
            .map_err(db_err)?,
    ))
}
