//! Connections whose rows are scoped to a visible submission.
use super::*;
use crate::routes::graphql::assets;
use canvas_db::{quizzes_store, submissions_rows as db};

fn argument_value(req: &GqlRequest, op: &Op, field: &Sel, key: &str) -> Value {
    field
        .args
        .iter()
        .find(|(k, _)| k == key)
        .and_then(|(_, v)| argument(req, op, v))
        .unwrap_or_default()
}

pub(super) async fn history(
    req: &GqlRequest,
    op: &Op,
    id: i64,
    field: &Sel,
    cache: &mut Option<Vec<grades::SubmissionVersion>>,
) -> Result<Vec<(i64, Value)>, Fallback> {
    let mut selection = field.clone();
    selection.children.clear();
    for part in &field.children {
        if part.name == "nodes" {
            selection.children.extend(part.children.clone());
        }
        if part.name == "edges" {
            for node in part.children.iter().filter(|e| e.name == "node") {
                selection.children.extend(node.children.clone());
            }
        }
    }
    let pool = req.call.ctx.app.db.default_pool();
    let sub = rows::find_submission_for_comments(pool, id)
        .await
        .map_err(db_err)?
        .ok_or_else(|| unported(field))?;
    let assignment = reads::student_assignment(pool, sub.assignment_id)
        .await
        .map_err(db_err)?
        .ok_or_else(|| unported(field))?;
    let filter = argument_value(req, op, field, "filter");
    let order = argument_value(req, op, field, "orderBy");
    // Rails pops from the memoized array before filtering. Aliases later
    // in the same selection see the shortened history.
    let history = match cache {
        Some(history) => history,
        None => cache.insert(grades::submission_versions(req, &sub).await?),
    };
    if filter["includeCurrentSubmission"] == false {
        history.pop();
    }
    let mut versions: Vec<_> = history.iter().collect();
    if let Some(states) = filter["states"].as_array() {
        versions.retain(|v| states.iter().any(|state| state == &v.row.workflow_state));
    }
    if order["field"] == "attempt" {
        versions.sort_by_key(|v| (v.row.attempt, v.version_id));
        if order["direction"] == "descending" {
            versions.reverse();
        }
    }
    let mut items = vec![];
    for version in versions {
        // SubmissionInterface uses a non-local return inside an association
        // promise. History objects resolve it after the method has returned.
        if !sub.moderated_grading
            && selection
                .children
                .iter()
                .any(|f| f.name == "hasProvisionalGradeByCurrentUser")
        {
            return Err(Fallback::raised("LocalJumpError", "unexpected return".into()));
        }
        let row = &version.row;
        let mut fields = submission_attributes(req, &selection, &assignment, row, version.can_read_grade).await?;
        fields["gradedAt"] = opt_iso8601(version.graded_at);
        if let Some(time) = version
            .updated_at
            .as_ref()
            .and_then(Value::as_str)
            .and_then(|t| t.get(..19))
        {
            fields["updatedAt"] = json!(format!("{time}Z"));
        }
        items.push((row.id, fields));
    }
    Ok(items)
}

pub(super) async fn ai_result(req: &GqlRequest, id: i64, attempt: Option<i32>) -> Result<Value, Fallback> {
    let pool = req.call.ctx.app.db.default_pool();
    let Some(row) = rows::auto_grade_node(pool, id, attempt.unwrap_or(1))
        .await
        .map_err(db_err)?
    else {
        return Ok(Value::Null);
    };
    let mut data: Value = serde_json::from_str(&row.grade_data).map_err(|_| Fallback::NOT_FOUND)?;
    if let Some(items) = data.as_array_mut() {
        for item in items {
            item["__typename"] = json!("AIGradeCriterionResult");
            if item["rating"].is_object() {
                item["rating"]["rating"] = json!(item["rating"]["rating"].as_f64());
                item["rating"]["__typename"] = json!("AIGradeRating");
            }
        }
    }
    Ok(
        json!({"__typename":"AIGradeResult","_id":row.id.to_string(),"attempt":row.attempt,"gradeData":data,
        "createdAt":iso8601(row.created_at),"updatedAt":iso8601(row.updated_at),"errorMessage":row.error_message,
        "gradingAttempts":row.grading_attempts}),
    )
}

pub(super) async fn related(
    req: &GqlRequest,
    op: &Op,
    sub: &rows::SubmissionForCommentsRow,
    kind: &str,
    field: &Sel,
) -> Result<Option<Vec<(i64, Value)>>, Fallback> {
    let pool = req.call.ctx.app.db.default_pool();
    let id = sub.submission_id;
    match kind {
        "QuizSubmission" => {
            let Some(qid) = rows::submission_node(pool, id)
                .await
                .map_err(db_err)?
                .quiz_submission_id
            else {
                return Ok(None);
            };
            quiz_history(pool, qid).await
        }
        "AuditEvent" => {
            if !ops_reads::course_rights_pair(req, sub.course_id, "view_audit_trail", "read")
                .await?
                .0
            {
                return Ok(None);
            }
            Ok(Some(audit(pool, sub).await?))
        }
        _ => {
            if !ops_reads::flag_on(req, sub.root_account_id, "lti_asset_processor").await? {
                return Ok(None);
            }
            if reads::student_submission(pool, id)
                .await
                .map_err(db_err)?
                .is_some_and(|s| s.submission_type.as_deref() == Some("discussion_topic"))
                && !ops_reads::flag_on(req, sub.root_account_id, "lti_asset_processor_discussions").await?
            {
                return Ok(None);
            }
            let (manage, view) =
                ops_reads::course_rights_pair(req, sub.course_id, "manage_grades", "view_all_grades").await?;
            let student = !manage && !view;
            let reports = reads::lti_asset_reports_for_submissions(pool, &[id], student)
                .await
                .map_err(db_err)?;
            if student && reports.is_empty() {
                return Ok(None);
            }
            let latest = argument_value(req, op, field, "latest") == true;
            Ok(Some(
                reports
                    .into_iter()
                    .filter(|r| !student || r.processing_progress == "Processed")
                    .filter(|r| !latest || assets::current_attempt(r))
                    .map(|r| {
                        let mut node = assets::asset_report_json(&r, assets::View::Student, true);
                        node["reportType"] = json!(r.report_type);
                        node["asset"]["_id"] = json!(r.asset_id.to_string());
                        node["asset"]["submissionId"] = json!(r.asset_submission_id.to_string());
                        (r.id, node)
                    })
                    .collect(),
            ))
        }
    }
}

async fn audit(pool: &canvas_db::PgPool, sub: &rows::SubmissionForCommentsRow) -> Result<Vec<(i64, Value)>, Fallback> {
    let events = db::audit_events_for_submission(pool, sub.assignment_id, sub.submission_id)
        .await
        .map_err(db_err)?;
    if events.is_empty() {
        return Ok(vec![]);
    }
    let users = db::audit_event_users(pool, &events.iter().filter_map(|e| e.user_id).collect::<Vec<_>>())
        .await
        .map_err(db_err)?;
    let tools = db::audit_event_tools(
        pool,
        &events
            .iter()
            .filter_map(|e| e.context_external_tool_id)
            .collect::<Vec<_>>(),
    )
    .await
    .map_err(db_err)?;
    let quizzes = db::audit_event_quizzes(pool, &events.iter().filter_map(|e| e.quiz_id).collect::<Vec<_>>())
        .await
        .map_err(db_err)?;
    let meta = db::find_audit_submission_meta(pool, sub.submission_id)
        .await
        .map_err(db_err)?
        .ok_or(Fallback::NOT_FOUND)?;
    let mut chain: Vec<_> = canvas_db::page_env_store::account_chain_settings(pool, meta.account_id)
        .await
        .map_err(db_err)?
        .into_iter()
        .map(|a| a.id)
        .collect();
    if let Some(site) = canvas_db::accounts::special(pool, "site_admin").await.map_err(db_err)? {
        chain.push(site.id)
    }
    let mut actors = std::collections::HashMap::new();
    for (id, name) in users {
        let role = if id == sub.submission_user_id {
            "student"
        } else if sub.moderated_grading && sub.final_grader_id == Some(id) {
            "final_grader"
        } else if canvas_db::assignments_store::user_has_account_membership(pool, id, &chain)
            .await
            .map_err(db_err)?
        {
            "admin"
        } else {
            "grader"
        };
        actors.insert(
            id,
            json!({"__typename":"AuditEventUser","_id":id.to_string(),"name":name,"role":role}),
        );
    }
    let actor = |kind: &str, id: Option<i64>, list: &[(i64, Option<String>)]| {
        list.iter()
            .find(|v| Some(v.0) == id)
            .map(|(i, n)| json!({"__typename":kind,"_id":i.to_string(),"name":n,"role":"grader"}))
    };
    Ok(events.into_iter().map(|e| (e.id,json!({"eventType":e.event_type,"payload":serde_json::from_str::<Value>(&e.payload).ok(),
        "createdAt":iso8601(e.created_at),"updatedAt":iso8601(e.updated_at),"user":e.user_id.and_then(|id|actors.get(&id)),
        "quiz":actor("AuditEventQuiz",e.quiz_id,&quizzes),"externalTool":actor("AuditEventExternalTool",e.context_external_tool_id,&tools)}))).collect())
}

async fn quiz_history(pool: &canvas_db::PgPool, id: i64) -> Result<Option<Vec<(i64, Value)>>, Fallback> {
    let Some(live) = quizzes_store::find_quiz_submission(pool, None, id, false)
        .await
        .map_err(db_err)?
    else {
        return Ok(None);
    };
    let mut attempts = std::collections::BTreeMap::new();
    for (number, raw) in quizzes_store::quiz_submission_versions_raw(pool, id)
        .await
        .map_err(db_err)?
    {
        let v = crate::api::raised::yaml(&raw)?;
        let Some(attempt) = v.get("attempt").and_then(|a| a.as_i64()) else {
            continue;
        };
        let mut fields = json!({"attempt":attempt,"versionNumber":number});
        if Some(attempt) == live.attempt.map(i64::from) {
            fields = json!({"attempt":attempt,"versionNumber":number,"createdAt":iso8601(live.created_at),"updatedAt":iso8601(live.updated_at),
                "workflowState":live.workflow_state,"finishedAt":opt_iso8601(live.finished_at.map(|t|t.representative)),"startedAt":opt_iso8601(live.started_at),
                "extraAttempts":live.extra_attempts,"extraTime":live.extra_time,"fudgePoints":live.fudge_points,"keptScore":live.kept_score,
                "manuallyScored":live.manually_scored,"quizPointsPossible":live.quiz_points_possible,"quizVersion":live.quiz_version,"score":live.score});
        } else {
            for (key, name) in [
                ("workflow_state", "workflowState"),
                ("extra_attempts", "extraAttempts"),
                ("extra_time", "extraTime"),
                ("manually_scored", "manuallyScored"),
                ("quiz_version", "quizVersion"),
            ] {
                if let Some(value) = v.get(key) {
                    fields[name] = crate::api::raised::yaml_json_utc(value)?;
                }
            }
            for (key, name) in [
                ("fudge_points", "fudgePoints"),
                ("kept_score", "keptScore"),
                ("quiz_points_possible", "quizPointsPossible"),
                ("score", "score"),
            ] {
                fields[name] = json!(v.get(key).and_then(|x| x.as_f64()));
            }
            for (key, name) in [
                ("started_at", "startedAt"),
                ("finished_at", "finishedAt"),
                ("created_at", "createdAt"),
                ("updated_at", "updatedAt"),
            ] {
                if let Some(value) = v.get(key) {
                    let time = crate::api::raised::yaml_json_utc(value)?;
                    fields[name] = json!(time.as_str().and_then(|s| s.get(..19)).map(|s| format!("{s}Z")));
                }
            }
        }
        attempts.insert(attempt, (id, fields));
    }
    Ok(Some(attempts.into_values().rev().collect()))
}

pub(super) async fn grade_by_question(req: &GqlRequest) -> Result<bool, Fallback> {
    if !req.authenticated {
        return Ok(false);
    }
    let raw = reads::user_preferences_raw(req.call.ctx.app.db.default_pool(), req.user_id)
        .await
        .map_err(db_err)?;
    let prefs = raw.as_deref().map(crate::api::raised::yaml).transpose()?;
    Ok(prefs
        .as_ref()
        .and_then(|v| v.get("enable_speedgrader_grade_by_question"))
        .and_then(|v| v.as_bool())
        .unwrap_or(false))
}

pub(super) async fn launch(
    req: &GqlRequest,
    a: &reads::StudentAsgRow,
    s: &reads::StudentSubRow,
    preview: bool,
) -> Result<Value, Fallback> {
    use crate::routes::submissions::canvadoc_links::uri_escape;
    let mut url = s.url.clone();
    if !preview {
        return Ok(json!(url.as_deref().map(uri_escape)));
    }
    if let Some(link) = &mut url
        && s.cached_quiz_lti == Some(true)
    {
        let sep = if link.contains('?') { '&' } else { '?' };
        link.push_str(&format!(
            "{sep}grade_by_question_enabled={}",
            grade_by_question(req).await?
        ));
    }
    let mut query = form_urlencoded::Serializer::new(String::new());
    query
        .append_pair("assignment_id", &a.id.to_string())
        .append_pair("display", "borderless")
        .append_pair("new_quizzes_native_experience_sessionless", "false");
    if let Some(uuid) = &s.resource_link_lookup_uuid {
        query.append_pair("resource_link_lookup_uuid", uuid);
    }
    if let Some(link) = url {
        query.append_pair("url", &uri_escape(&link));
    }
    Ok(json!(format!(
        "{}/courses/{}/external_tools/retrieve?{}",
        req.call.origin,
        a.context_id,
        query.finish()
    )))
}

pub(super) async fn vericite(
    req: &GqlRequest,
    a: &reads::StudentAsgRow,
    s: &reads::StudentSubRow,
) -> Result<Value, Fallback> {
    if !ops_reads::submission_permission(req, a.context_id, a.id, s, "view_vericite_report")
        .await?
        .0
    {
        return Ok(Value::Null);
    }
    let Some(raw) = s.turnitin_data.as_deref() else {
        return Ok(Value::Null);
    };
    let data = crate::api::raised::yaml_json_utc(&crate::api::raised::yaml(raw)?)?;
    let Some(entries) = data.as_object() else {
        return Ok(Value::Null);
    };
    let mut reports = vec![];
    for (key, entry) in entries {
        let target = if key.starts_with("submission_") {
            json!({"__typename":"Submission","_id":s.id.to_string(),"id":helpers::encode_relay_id("Submission",s.id)})
        } else if let Some(id) = key.strip_prefix("attachment_").and_then(|v| v.parse::<i64>().ok()) {
            let Some(file) = reads::student_submission_files(req.call.ctx.app.db.default_pool(), &[id])
                .await
                .map_err(db_err)?
                .pop()
            else {
                continue;
            };
            json!({"__typename":"File","_id":id.to_string(),"id":helpers::encode_relay_id("File",id),"displayName":file.display_name})
        } else {
            continue;
        };
        reports.push(
            json!({"__typename":"VericiteData","target":target,"assetString":key,"reportUrl":entry["report_url"],
            "score":entry["similarity_score"].as_f64(),"status":entry["status"],"state":entry["state"]}),
        );
    }
    Ok(Value::Array(reports))
}

pub(super) async fn quiz_dates(req: &GqlRequest, quiz: &quizzes_store::QuizRow) -> Result<Value, Fallback> {
    use crate::routes::quizzes::common as dates;
    let pool = req.call.ctx.app.db.default_pool();
    let cid = quiz.context_id;
    let base = dates::BaseDates {
        due_at: quiz.due_at,
        unlock_at: quiz.unlock_at,
        lock_at: quiz.lock_at,
        only_visible_to_overrides: quiz.only_visible_to_overrides,
    };
    let overrides = quizzes_store::active_overrides_for_quizzes(pool, &[quiz.id], quiz.assignment_id.as_slice())
        .await
        .map_err(db_err)?;
    if overrides.is_empty() && !quiz.only_visible_to_overrides {
        return Ok(
            json!([{"__typename":"DateHash","id":null,"base":true,"dueAt":opt_iso8601(quiz.due_at),"lockAt":opt_iso8601(quiz.lock_at),"unlockAt":opt_iso8601(quiz.unlock_at)}]),
        );
    }
    let course = canvas_db::serializer_rows::courses(pool, &[cid])
        .await
        .map_err(db_err)?
        .pop()
        .ok_or(Fallback::NOT_FOUND)?;
    let me = req.viewer_id();
    let mut perm = dates::load_course_perm(&req.call, cid, &[]).await?;
    let mut rights = dates::eval_course_perms(&mut perm, &course, me).await?;
    dates::load_observer_context(pool, cid, me, &mut rights).await?;
    dates::load_date_groups(pool, course.account_id, me, &mut rights).await?;
    let sections = if let Some(uid) = me {
        quizzes_store::user_student_section_ids(pool, cid, uid)
            .await
            .map_err(db_err)?
    } else {
        vec![]
    };
    let students = quizzes_store::override_student_ids(pool, &overrides.iter().map(|o| o.id).collect::<Vec<_>>())
        .await
        .map_err(db_err)?;
    let count = quizzes_store::course_active_section_count(pool, cid)
        .await
        .map_err(db_err)?;
    let visible = dates::resolve_dates_visible_to(
        &base,
        &overrides.iter().collect::<Vec<_>>(),
        &students,
        &rights,
        me,
        &sections,
        count,
        false,
    )?;
    Ok(Value::Array(
        visible
            .into_iter()
            .map(|d| {
                json!({"__typename":"DateHash","id":d.id.map(|id|id.to_string()),"base":d.base.then_some(true),
        "dueAt":opt_iso8601(d.due_at),"lockAt":opt_iso8601(d.lock_at),"unlockAt":opt_iso8601(d.unlock_at)})
            })
            .collect(),
    ))
}
