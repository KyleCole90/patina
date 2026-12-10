//! `GET /api/v1/courses/:course_id/bulk_student_enrollments/student_bulk_pace_edit_view`
//! (`course_pacing/bulk_student_enrollment_paces_api#student_bulk_pace_edit_view`):
//! a page of the course's students without an individual pace, with their
//! sections and whether they have missing work.

use std::collections::HashSet;

use canvas_db::pacing_rows::{self as db, BulkStudentsQuery};
use serde_json::{Value, json};

use super::{GRANULAR_MANAGE_COURSE_CONTENT, Outcome, authorize_course, ensure_pacing_enabled, find_course};
use crate::api::{ApiError, Call, Fallback, Param};

/// `params[key].to_i`, kept in i64
fn to_i(call: &Call, key: &str) -> Result<i64, Fallback> {
    match call.params.value(key) {
        None => Ok(0),
        Some(v) => {
            let n = crate::api::raised::param_to_i(v).map_err(crate::api::raised::before_write)?;
            Ok(n.clamp(i64::MIN.into(), i64::MAX.into()) as i64)
        }
    }
}

/// An integer column's cast in `where`: `None` when nothing can match.
fn where_int(v: &Param) -> Option<i64> {
    match v {
        Param::Str(s) | Param::Num(s) => crate::api::find::where_id(s),
        Param::Bool(true) => Some(1),
        _ => None,
    }
}

pub(super) async fn student_bulk_pace_edit_view(call: Call, raw_course: String) -> Outcome {
    let course = match find_course(&call, &raw_course).await? {
        Ok(c) => c,
        Err(res) => return Ok(res),
    };
    let pool = call.ctx.app.db.default_pool();
    // `load_contexts`: `@course.student_enrollments.find(params[:student_enrollment_id])`
    if let Some(raw) = call.params.value("student_enrollment_id").filter(|v| !matches!(v, Param::Null)) {
        let id = match raw.text() {
            Some(t) => crate::api::find::find_id(t)?,
            None => None,
        };
        let found = match id {
            Some(id) => db::find_enrollment(pool, id).await?.filter(|e| {
                e.course_id == course.id
                    && matches!(e.kind.as_str(), "StudentEnrollment" | "StudentViewEnrollment")
                    && !matches!(e.workflow_state.as_str(), "rejected" | "completed" | "deleted" | "inactive")
            }),
            None => None,
        };
        if found.is_none() {
            return Ok(call.error(ApiError::NotFound));
        }
    }
    if let Some(res) = ensure_pacing_enabled(&call, &course) {
        return Ok(res);
    }
    if let Some(res) = authorize_course(&call, &course, GRANULAR_MANAGE_COURSE_CONTENT).await? {
        return Ok(res);
    }

    // `pagination_params`
    let page = to_i(&call, "page")?;
    let page = if page > 0 { page } else { 1 };
    let per_page = to_i(&call, "per_page")?;
    let per_page = if per_page > 0 { per_page } else { 10 };
    let offset = (page - 1).saturating_mul(per_page);

    let present = |k: &str| call.params.value(k).filter(|v| !v.blank());
    let mut q = BulkStudentsQuery { course_id: course.id, ..Default::default() };
    if let Some(v) = present("filter_section") {
        q.sections = Some(match v {
            Param::List(l) => l.iter().filter_map(where_int).collect(),
            // `where(course_section_id: params[:filter_section])` binds `= NULL` -> 0 rows
            Param::Hash(_) => Vec::new(),
            v => where_int(v).into_iter().collect(),
        });
    }
    if let Some(v) = present("search_term") {
        q.search = Some(param_to_ruby_s(v));
    }
    q.not_users = db::active_individual_pace_user_ids(pool, course.id).await?;

    // `off_pace_counts_by_user(enrolled_students)`: users with a missing submission
    let all = q.rows(pool, None).await?;
    let user_ids: Vec<i64> = all.iter().map(|e| e.user_id).collect();
    let overdue: HashSet<i64> = db::off_pace_counts_by_user(pool, course.id, &user_ids).await?.into_iter().map(|(u, _)| u).collect();

    if let Some(v) = present("filter_pace_status") {
        q.users = Some(if v.text() == Some("on-pace") && matches!(v, Param::Str(_)) {
            user_ids.iter().copied().filter(|u| !overdue.contains(u)).collect()
        } else {
            let mut ids: Vec<i64> = overdue.iter().copied().collect();
            ids.sort_unstable();
            ids
        });
    }
    if present("sort").is_some() {
        q.sort_desc = Some(call.params.value("order").and_then(Param::text) == Some("desc") && matches!(call.params.value("order"), Some(Param::Str(_))));
    }

    let total = q.count(pool).await?;
    let rows = q.rows(pool, Some((per_page, offset))).await?;
    let ids: Vec<i64> = rows.iter().map(|e| e.user_id).collect();
    let names: std::collections::HashMap<i64, Option<String>> = db::user_names(pool, &ids).await?.into_iter().collect();
    let zone = crate::time_parse::request_zone(&call.ctx).await?;
    let mut students = Vec::with_capacity(rows.len());
    for e in &rows {
        // `enrolled_students.where(user_id:).filter_map(&:course_section).uniq`
        let mut per_user = q.clone();
        per_user.user = Some(e.user_id);
        let mut seen = Vec::new();
        for r in per_user.rows(pool, None).await? {
            if !seen.contains(&r.course_section_id) {
                seen.push(r.course_section_id);
            }
        }
        let found = db::find_sections(pool, &seen).await?;
        let sections: Vec<Value> = seen
            .iter()
            .filter_map(|id| found.iter().find(|s| s.id == *id))
            .map(section_json)
            .collect();
        students.push(json!({
            "id": e.user_id.to_string(),
            "name": names.get(&e.user_id).cloned().flatten(),
            "paceStatus": if overdue.contains(&e.user_id) { "off-pace" } else { "on-pace" },
            "enrollmentId": e.id.to_string(),
            "enrollmentDate": crate::time_parse::oj_time(&zone, e.created_at),
            "sections": sections,
        }));
    }
    let pages = (total + per_page - 1) / per_page;
    let sections: Vec<Value> = db::active_sections_unordered(pool, course.id).await?.iter().map(section_json).collect();
    Ok(call.json(json!({ "students": students, "pages": pages, "sections": sections })))
}

fn section_json(s: &db::SectionRow) -> Value {
    json!({ "id": s.id.to_string(), "course_id": s.course_id.to_string(), "name": s.name })
}

/// Ruby `String` interpolation (`"#{param}"`) for a query/body param.
fn param_to_ruby_s(p: &Param) -> String {
    fn inspect_val(p: &Param) -> String {
        match p {
            Param::Null => "nil".into(),
            Param::Bool(b) => if *b { "true" } else { "false" }.into(),
            Param::Num(n) => n.clone(),
            Param::Str(s) => format!("{s:?}"),
            Param::List(l) => {
                let parts: Vec<String> = l.iter().map(inspect_val).collect();
                format!("[{}]", parts.join(", "))
            }
            Param::Hash(h) => {
                let parts: Vec<String> = h.iter().map(|(k, v)| format!("{k:?} => {}", inspect_val(v))).collect();
                format!("{{{}}}", parts.join(", "))
            }
        }
    }
    match p {
        Param::Null => String::new(),
        Param::Str(s) => s.clone(),
        Param::Num(n) => n.clone(),
        Param::Bool(b) => if *b { "true" } else { "false" }.into(),
        Param::List(_) | Param::Hash(_) => inspect_val(p),
    }
}
