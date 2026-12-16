//! Reuse the Grade Summary Submission fragment for one submission after
//! applying an entered score. The caller projects this before saving.
use super::*;

pub(in super::super) async fn preview(
    req: &GqlRequest,
    a: &rdb::StudentAsgRow,
    row: &rdb::StudentSubRow,
    score: f64,
    enrollment_course: Option<i64>,
) -> Result<(Value, bool, bool), Fallback> {
    let pool = req.call.ctx.app.db.default_pool();
    let now = req.call.ctx.clock.now_naive();
    let me = req.user_id;
    let course_id = a.context_id;
    let course = gdb::find_course(pool, course_id)
        .await
        .map_err(db_err)?
        .ok_or(Fallback::NOT_FOUND)?;
    let mut sub = rdb::user_submissions(pool, &[a.id], row.user_id)
        .await
        .map_err(db_err)?
        .into_iter()
        .find(|s| s.id == row.id)
        .ok_or(Fallback::NOT_FOUND)?;
    if sub.student_entered_score != Some(score) {
        sub.student_entered_score = Some(score);
        sub.updated_at = now;
    }
    let ids = &[row.id];
    let policies = rdb::post_policies(pool, course_id).await.map_err(db_err)?;
    let manual = policies
        .iter()
        .find(|(aid, _)| *aid == Some(a.id))
        .or_else(|| policies.iter().find(|(aid, _)| aid.is_none()))
        .is_some_and(|(_, v)| *v);
    let (manage, view_all) =
        course_rights_pair(req, course_id, "manage_grades", "view_all_grades").await?;
    let (admin, _) = course_rights_pair(req, course_id, "read_as_admin", "read").await?;
    let checkpoints = flag_on(req, course.account_id, "discussion_checkpoints").await?;
    let lti = flag_on(req, course.root_account_id, "lti_asset_processor").await?;
    let lti_disc = lti
        && flag_on(
            req,
            course.root_account_id,
            "lti_asset_processor_discussions",
        )
        .await?;
    let student_lti = !(manage || view_all);
    let reports = if lti {
        rdb::lti_asset_reports_for_submissions(pool, ids, student_lti)
            .await
            .map_err(db_err)?
    } else {
        vec![]
    };
    let env = flag_env(&req.call).await?;
    let restrict = crate::routes::gradebook::restrict_quantitative_data(
        pool,
        &env,
        &req.call.ctx.app.flags,
        &Settings::parse(course.settings.as_deref()),
        course.root_account_id,
        course.account_id,
        me,
        now,
    )
    .await?;
    let comments = rdb::submission_comments(pool, ids).await.map_err(db_err)?;
    let participation: Vec<_> = rdb::submission_participations(pool, ids, me)
        .await
        .map_err(db_err)?
        .into_iter()
        .map(|(_, _, state)| state)
        .collect();
    let unread = rdb::unread_rubric_submission_ids(pool, ids)
        .await
        .map_err(db_err)?
        .contains(&row.id);
    let assessments = rdb::rubric_assessments_for_submissions(pool, ids)
        .await
        .map_err(db_err)?;
    let mut enrollments: HashMap<i64, Vec<String>> = HashMap::new();
    let mut criteria = HashSet::new();
    if !assessments.is_empty() {
        let users: Vec<_> = assessments.iter().filter_map(|r| r.assessor_id).collect();
        for (uid, ty) in
            rdb::user_course_enrollment_types(pool, enrollment_course.unwrap_or(course_id), &users)
                .await
                .map_err(db_err)?
        {
            enrollments.entry(uid).or_default().push(ty);
        }
        criteria = assignment_rubric_json(req, a.id, &course, false).await?.2;
    }
    let mut value = submission_json(
        &sub,
        a.submission_types.as_deref(),
        a.anonymous_peer_reviews,
        a.moderated_grading,
        manual,
        me == row.user_id,
        admin || manage || view_all,
        me,
        row.user_id,
        &comments.iter().collect::<Vec<_>>(),
        (!participation.is_empty()).then_some(&participation),
        unread,
        &assessments.iter().collect::<Vec<_>>(),
        &enrollments,
        &criteria,
        restrict,
        lti,
        lti_disc,
        student_lti,
        &reports.iter().collect::<Vec<_>>(),
    )?;
    value["id"] = json!(encode_relay_id("Submission", row.id));
    Ok((value, manual, checkpoints))
}
