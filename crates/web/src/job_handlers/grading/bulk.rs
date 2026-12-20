//! Submission.process_bulk_update and its per-assignment callbacks.
use super::{ActionEnv, Call, Clock, Env, JobError, R, module_action};
use canvas_db::{
    assignments_store, modules_rows, speedgrader_rows as speed, submission_callbacks,
    submissions_grading as grades, submissions_rows as rows,
};
use canvas_jobs::progress;
use canvas_web_grading::routes::gradebook::{GradingScope, grading_scope};

fn entries(value: &R) -> Result<&[(R, R)], JobError> {
    match value {
        R::Hash(items) | R::HashWithIndifferentAccess(items) => Ok(items),
        _ => Err(JobError::new("Expected a hash in bulk grade data")),
    }
}
fn field<'a>(row: &'a R, name: &str) -> Option<&'a R> {
    entries(row)
        .ok()?
        .iter()
        .find_map(|(k, v)| matches!(k,R::Symbol(s)|R::Str(s) if s==name).then_some(v))
}
fn string(v: &R) -> Option<String> {
    match v {
        R::Str(s) | R::Symbol(s) => Some(s.clone()),
        R::Int(i) => Some(i.to_string()),
        R::BigInt(i) => Some(i.to_string()),
        R::Float(f) => Some(f.to_string()),
        _ => None,
    }
}
fn truth(value: Option<&R>) -> bool {
    matches!(value, Some(R::Bool(true) | R::Int(1)))
        || matches!(value,Some(R::Str(s)) if matches!(s.to_ascii_lowercase().as_str(),"1"|"true"|"yes"|"on"))
}
fn local_id(s: &str) -> Option<i64> {
    s.parse::<i64>()
        .ok()
        .map(|i| i % canvas_core::id::IDS_PER_SHARD)
}
pub(super) async fn perform(env: &Env<'_>, call: &Call) -> Result<(), JobError> {
    let invalid = || JobError::new("Invalid bulk submission arguments");
    let [
        R::ActiveRecord {
            class: p,
            id: progress,
        },
        R::ActiveRecord {
            class: c,
            id: course,
        },
        section,
        R::ActiveRecord {
            class: u,
            id: teacher,
        },
        data,
    ] = call.args.as_slice()
    else {
        return Err(invalid());
    };
    if p != "Progress" || c != "Course" || u != "User" {
        return Err(invalid());
    }
    let section = match section {
        R::Nil => None,
        R::ActiveRecord { class, id } if class == "CourseSection" => Some(*id),
        _ => return Err(invalid()),
    };
    let pool = env.pool;
    let now = env.now();
    let mut scope = grading_scope(super::super::app(), env, *course, *teacher, true).await?;
    if let Some(sid) = section {
        scope.visible=sqlx::query_scalar("SELECT DISTINCT user_id FROM enrollments WHERE course_id=$1 AND course_section_id=$2 AND user_id=ANY($3) AND workflow_state NOT IN ('deleted','rejected') AND type IN ('StudentEnrollment','StudentViewEnrollment')")
          .bind(course).bind(sid).bind(&scope.visible).fetch_all(pool).await?;
    }
    let mut affected = std::collections::BTreeSet::new();
    let request = call.job_id.to_string();
    let run = async {
        let mut unpublished = Vec::new();
        let mut missing = Vec::new();
        for (key, users) in entries(data)? {
            let aid = string(key)
                .as_deref()
                .and_then(local_id)
                .ok_or_else(invalid)?;
            let a = grades::load_grading_assignment(pool, aid)
                .await?
                .filter(|a| a.context_id == *course)
                .ok_or_else(|| JobError::not_found("Assignment"))?;
            if a.workflow_state != "published" {
                unpublished.push(format!("'{aid}'"));
                continue;
            }
            let visible =
                modules_rows::visible_students_for_assignment(pool, *course, &scope.visible, aid)
                    .await?;
            let manual = assignments_store::assignment_post_manually(pool, *course, aid).await?;
            for (key, row) in entries(users)? {
                let api_id = string(key).ok_or_else(invalid)?;
                let resolved = if let Some((kind, value)) = api_id.split_once(':') {
                    canvas_db::accounts_rows::resolve_user_id_by_sis(
                        pool,
                        scope.course.root_account_id,
                        kind,
                        value,
                    )
                    .await?
                } else {
                    local_id(&api_id)
                };
                let Some(uid) = resolved.filter(|id| visible.contains(id)) else {
                    missing.push(format!("'{api_id}'"));
                    continue;
                };
                let grade = field(row, "posted_grade");
                let excuse = field(row, "excuse");
                let current = grades::load_submission_any_state(pool, aid, uid).await?;
                if current.is_none() || grade.is_some() || excuse.is_some() {
                    let grade = grade.and_then(string);
                    let opts = grades::GradeStudentOpts {
                        grader_id: *teacher,
                        grade: grade.as_deref(),
                        score: None,
                        excuse: Some(truth(excuse)),
                        prefer_points_over_scheme: false,
                        sub_assignment_tag: None,
                        submission_type: None,
                        url: None,
                        body: None,
                        post_manually: manual,
                        discussion_checkpoints_enabled: scope.checkpoints,
                        grader_is_account_admin: scope.admin,
                        request_id: &request,
                    };
                    let ids = save(env, &scope, aid, uid, &opts, false).await?;
                    let users: Vec<i64> = sqlx::query_scalar(
                        "SELECT user_id FROM submissions WHERE id=ANY($1)",
                    )
                    .bind(ids)
                    .fetch_all(pool)
                    .await?;
                    affected.extend(users);
                }
                if let Some(assessment @ (R::Hash(_) | R::HashWithIndifferentAccess(_))) =
                    field(row, "rubric_assessment")
                {
                    rubric(
                        env, &scope, &a, uid, *teacher, manual, assessment, &request, false,
                    )
                    .await?;
                }
                if [
                    "text_comment",
                    "file_ids",
                    "media_comment_id",
                    "media_comment_type",
                    "group_comment",
                ]
                .iter()
                .any(|name| field(row, name).is_some())
                {
                    comment(env, &scope, &a, uid, *teacher, manual, row, None).await?;
                }
            }
        }
        let message = if !missing.is_empty() {
            Some(format!(
                "Couldn't find User(s) with API ids {}",
                missing.join(", ")
            ))
        } else if !unpublished.is_empty() {
            Some(format!(
                "Some assignments are either not published or deleted and can not be graded {}",
                unpublished.join(", ")
            ))
        } else {
            None
        };
        if let Some(message) = message {
            let mut conn = pool.acquire().await?;
            progress::set_message(&mut conn, *progress, &message, now).await?;
            progress::fire(&mut conn, *progress, progress::Event::Fail, now).await?;
        }
        Ok::<_, JobError>(())
    }
    .await;
    // Rails' ensure clause also runs on partially successful batches.
    submission_callbacks::touch_graders(pool, *course, now).await?;
    env.recompute_student_scores(*course, &affected.into_iter().collect::<Vec<_>>())
        .await?;
    run
}

async fn save(
    env: &Env<'_>,
    scope: &GradingScope,
    aid: i64,
    uid: i64,
    opts: &grades::GradeStudentOpts<'_>,
    via_rubric: bool,
) -> Result<Vec<i64>, JobError> {
    let clock = Clock::Frozen(env.now().and_utc());
    let ctx = ActionEnv {
        app: super::super::app(),
        clock: &clock,
        domain_root_account_id: scope.course.root_account_id,
    };
    module_action::with_module_actions_env(
        ctx,
        grades::bulk_grade_student(env.pool, aid, uid, opts, via_rubric, env.now()),
    )
    .await
    .map_err(|e| JobError::new(e.0))?
    .map_err(|e| JobError::new(format!("{e:?}")))
}

#[allow(clippy::too_many_arguments)]
pub(super) async fn rubric(
    env: &Env<'_>,
    scope: &GradingScope,
    a: &grades::GradingAssignmentRow,
    uid: i64,
    teacher: i64,
    manual: bool,
    assessment: &R,
    request: &str,
    import: bool,
) -> Result<(), JobError> {
    let pool = env.pool;
    let now = env.now();
    let Some(assoc) = speed::active_rubric_association_for_assignment(pool, a.id).await? else {
        return Ok(());
    };
    let Some(rubric) = speed::find_rubric(pool, assoc.rubric_id).await? else {
        return Ok(());
    };
    // transform_keys! produces strings. RubricAssociation reads symbol
    // keys, which resolve to those strings only with indifferent access.
    let params = entries(assessment)?
        .iter()
        .filter(|_| matches!(assessment, R::HashWithIndifferentAccess(_)))
        .filter_map(|(k, v)| {
            let fields = entries(v)
                .ok()?
                .iter()
                .filter_map(|(name, value)| {
                    Some((
                        string(name)?,
                        canvas_web_core::api::Param::Str(string(value)?),
                    ))
                })
                .collect();
            Some((string(k)?, canvas_web_core::api::Param::Hash(fields)))
        })
        .collect();
    let (ratings, score, replace, _, has_score) =
        canvas_web_submissions::routes::submissions::job_rubric_ratings(
            rubric.data.as_deref(),
            &params,
            scope.outcome_extra_credit,
        )
        .map_err(|e| JobError::new(e.0))?;
    let sub = grades::load_submission_any_state(pool, a.id, uid)
        .await?
        .ok_or_else(|| JobError::not_found("Submission"))?;
    let old =
        speed::find_rubric_assessment_by_key(pool, assoc.id, sub.id, "Submission", "grading", None)
            .await?;
    let data = if replace {
        // Psych marks the HTML-safe comment scalar with !str. Match only
        // top-level rating keys, outside the indented scalar contents.
        Some(
            canvas_core::yaml::encode_ruby(&R::Array(ratings))
                .replace("\n  :comments_html: ", "\n  :comments_html: !str "),
        )
    } else {
        old.as_ref().and_then(|r| r.data.clone())
    };
    let score = if has_score { score } else { None };
    let hidden = assoc.hide_points.unwrap_or(false);
    if let Some(old) = old {
        speed::update_rubric_assessment(
            pool,
            old.id,
            replace,
            teacher,
            score,
            data.as_deref(),
            sub.attempt,
            hidden,
            now,
        )
        .await?;
    } else {
        speed::insert_rubric_assessment(
            pool,
            uid,
            rubric.id,
            assoc.id,
            score,
            data.as_deref(),
            sub.id,
            "Submission",
            "grading",
            teacher,
            sub.attempt,
            hidden,
            a.root_account_id,
            now,
        )
        .await?;
    }
    speed::touch_submissions_on_shard(pool, &[sub.id], now).await?;
    if teacher != uid && data.is_some() {
        rows::participate_submission(
            pool,
            sub.id,
            scope.course.id,
            uid,
            a.root_account_id,
            "rubric",
            "unread",
            !manual || sub.posted_at.is_some(),
            now,
        )
        .await?;
    }
    if assoc.use_for_grading == Some(true) && score.is_some() && score != sub.score {
        let opts = grades::GradeStudentOpts {
            grader_id: teacher,
            grade: None,
            score,
            excuse: None,
            prefer_points_over_scheme: false,
            sub_assignment_tag: None,
            submission_type: None,
            url: None,
            body: None,
            post_manually: manual,
            discussion_checkpoints_enabled: scope.checkpoints,
            grader_is_account_admin: scope.admin,
            request_id: request,
        };
        if import {
            let clock = Clock::Frozen(env.now().and_utc());
            let ctx = ActionEnv {
                app: super::super::app(),
                clock: &clock,
                domain_root_account_id: scope.course.root_account_id,
            };
            module_action::with_module_actions_env(
                ctx,
                grades::import_rubric_grade(pool, a.id, uid, &opts, now),
            )
            .await
            .map_err(|e| JobError::new(e.0))?
            .map_err(|e| JobError::new(format!("{e:?}")))?;
        } else {
            save(env, scope, a.id, uid, &opts, true).await?;
        }
    }
    Ok(())
}

pub(super) async fn comment(
    env: &Env<'_>,
    scope: &GradingScope,
    a: &grades::GradingAssignmentRow,
    uid: i64,
    teacher: i64,
    manual: bool,
    row: &R,
    archive_files: Option<Vec<String>>,
) -> Result<Vec<(i64, i64, Option<String>)>, JobError> {
    let mut comments = Vec::new();
    let pool = env.pool;
    let now = env.now();
    let course = &scope.course;
    let body = field(row, "text_comment")
        .and_then(string)
        .unwrap_or_default();
    let media = field(row, "media_comment_id").and_then(string);
    let media_type = field(row, "media_comment_type").and_then(string);
    let archive = archive_files.is_some();
    let mut files = archive_files.unwrap_or_default();
    if let Some(R::Array(ids)) = field(row, "file_ids") {
        for id in ids
            .iter()
            .filter_map(|r| string(r).as_deref().and_then(local_id))
        {
            let (allowed, found) =
                grades::check_comment_file_ids_attachable(pool, &[id], teacher).await?;
            if allowed && !found.is_empty() {
                files.push(id.to_string());
            }
        }
    }
    let file_ids = files
        .iter()
        .filter_map(|s| s.parse().ok())
        .collect::<Vec<i64>>();
    let cached = if file_ids.is_empty() {
        None
    } else {
        canvas_db::submission_comment_files::attributes_yaml(pool, &file_ids).await?
    };
    let attachments = (!files.is_empty()).then(|| files.join(","));
    let (group, students) = if truth(field(row, "group_comment")) && a.group_category_id.is_some() {
        let (group, students) =
            grades::group_students(pool, course.id, a.group_category_id, uid).await?;
        (group.map(|_| grades::generate_uuid_v4()), students)
    } else {
        (None, vec![uid])
    };
    let name = rows::find_active_user_short_name(pool, teacher).await?;
    let instructor = scope.admin || grades::is_course_instructor(pool, course.id, teacher).await?;
    for student in students {
        let mut sub = grades::find_or_create_submission_full(
            pool,
            course.id,
            a.id,
            student,
            a.root_account_id,
            now,
        )
        .await?;
        let hidden = manual && sub.posted_at.is_none() && sub.posted_comments_at.is_none();
        if !manual && instructor && sub.posted_at.is_none() {
            let clock = Clock::Frozen(now.and_utc());
            let ctx = ActionEnv {
                app: super::super::app(),
                clock: &clock,
                domain_root_account_id: course.root_account_id,
            };
            module_action::with_module_actions_env(
                ctx,
                grades::post_submission_for_comment(pool, a.id, course.id, sub.id, now),
            )
            .await
            .map_err(|e| JobError::new(e.0))?
            .map_err(|e| JobError::new(format!("{e:?}")))?;
            submission_callbacks::enqueue_after_save_jobs_with_graders(
                pool,
                &sub,
                course.id,
                a.root_account_id,
                &submission_callbacks::SavedChanges {
                    body_changed: false,
                    attempt_changed: false,
                    skip_update_assignment: false,
                    suspend_assignment_callbacks: false,
                },
                archive,
                now,
            )
            .await?;
            sub = grades::load_submission_by_id(pool, sub.id)
                .await?
                .ok_or_else(|| JobError::not_found("Submission"))?;
        }
        let cid = rows::insert_submission_comment(
            pool,
            sub.id,
            course.id,
            a.root_account_id,
            teacher,
            name.as_deref(),
            &body,
            hidden,
            a.anonymous_peer_reviews,
            now,
        )
        .await?;
        if let Some(id) = &group {
            grades::set_submission_comment_group_id(pool, cid, id).await?;
        }
        if let Some(attempt) = sub.attempt.filter(|_| sub.workflow_state != "unsubmitted") {
            rows::set_submission_comment_attempt(pool, cid, Some(attempt)).await?;
        }
        grades::update_submission_comment_extras(
            pool,
            cid,
            attachments.as_deref(),
            media.as_deref(),
            media_type.as_deref(),
            None,
        )
        .await?;
        if let Some(ref cached) = cached {
            canvas_db::submission_comment_files::attach(pool, cid, &file_ids, cached).await?;
        }
        sub.updated_at = Some(now);
        if archive {
            if !manual && instructor && sub.posted_at.is_none() {
                sub.posted_at = Some(now.into());
            }
            submission_callbacks::generate_for_recipients(
                pool,
                &sub,
                &[
                    "assignment_id",
                    "user_id",
                    "posted_at",
                    "workflow_state",
                    "grade",
                ],
                &[student],
                Some("read"),
                now,
            )
            .await?;
            submission_callbacks::touch_user(pool, teacher, now).await?;
        } else {
            submission_callbacks::stream_comment_on_loaded(pool, &sub, &[student], now).await?;
        }
        if !hidden {
            rows::refresh_submission_comments_count(pool, sub.id).await?;
        }
        if teacher != student {
            rows::participate_submission(
                pool,
                sub.id,
                course.id,
                student,
                a.root_account_id,
                "comment",
                "unread",
                !manual || sub.posted_at.is_some(),
                now,
            )
            .await?;
        }
        if rows::any_notifications_exist(pool).await? {
            let users = speed::users_by_ids(pool, &[teacher, student]).await?;
            let author = users.iter().find(|u| u.id == teacher);
            let user = users.iter().find(|u| u.id == student);
            let title: Option<String> =
                sqlx::query_scalar("SELECT title FROM assignments WHERE id=$1")
                    .bind(a.id)
                    .fetch_one(pool)
                    .await?;
            let notice = canvas_web_core::notifications::SubmissionCommentNotif {
                comment_id: cid,
                submission_id: sub.id,
                assignment_id: a.id,
                assignment_title: title.as_deref().unwrap_or_default(),
                course_id: course.id,
                course_name: course.name.as_deref().unwrap_or_default(),
                course_code: course.course_code.as_deref().unwrap_or_default(),
                root_account_id: a.root_account_id,
                student_id: student,
                student_short_name: user
                    .and_then(|u| u.short_name.as_deref().or(u.name.as_deref()))
                    .unwrap_or_default(),
                anonymous_id: sub.anonymous_id.as_deref(),
                author_id: teacher,
                author_name: author
                    .and_then(|u| u.name.as_deref())
                    .or(name.as_deref())
                    .unwrap_or_default(),
                author_short_name: name.as_deref().unwrap_or_default(),
                author_email: "",
                author_is_instructor: instructor,
                author_anonymous_id: None,
                anonymize_students: a.anonymous_grading,
                anonymize_author: a.anonymous_peer_reviews,
                comment_text: &body,
                media_comment: media.is_some(),
                assignment_published: true,
                course_available: course.workflow_state == "available",
                comments_posted: !hidden,
                student_can_read_course: true,
            };
            canvas_web_core::notifications::send_submission_comment_notifications(
                super::super::app(),
                a.root_account_id,
                "http://localhost",
                &notice,
                now,
            )
            .await
            .map_err(|e| JobError::new(format!("{e:?}")))?;
        }
        comments.push((cid, student, sub.anonymous_id));
    }
    Ok(comments)
}

pub(super) async fn group_batch(env: &Env<'_>, call: &Call) -> Result<(), JobError> {
    let invalid = || JobError::new("Invalid group grade arguments");
    let R::ActiveRecord { id: assignment, .. } = &call.receiver else {
        return Err(invalid());
    };
    if matches!(call.args.as_slice(), [_, R::Nil, _, _]) {
        return Ok(());
    }
    let [
        R::Array(ids),
        R::ActiveRecord {
            class: g,
            id: group,
        },
        R::ActiveRecord {
            class: u,
            id: original,
        },
        options,
    ] = call.args.as_slice()
    else {
        return Err(invalid());
    };
    if g != "Group" || u != "User" {
        return Err(invalid());
    }
    let students = ids
        .iter()
        .map(|id| string(id).and_then(|id| local_id(&id)).ok_or_else(invalid))
        .collect::<Result<Vec<_>, _>>()?;
    let grader = match field(options, "grader") {
        Some(R::ActiveRecord { class, id }) if class == "User" => *id,
        _ => field(options, "grader_id")
            .and_then(string)
            .and_then(|s| local_id(&s))
            .ok_or_else(invalid)?,
    };
    let asg = grades::load_grading_assignment(env.pool, *assignment)
        .await?
        .ok_or_else(|| JobError::not_found("Assignment"))?;
    let scope = grading_scope(super::super::app(), env, asg.context_id, grader, true).await?;
    let request = call.job_id.to_string();
    let grade = field(options, "grade").and_then(string);
    let score = match field(options, "score") {
        Some(R::BigDecimal(raw)) => {
            Some(canvas_core::yaml::parse_bigdecimal(raw).map_err(|_| invalid())?)
        }
        Some(R::Nil) | None => None,
        Some(value) => Some(
            string(value)
                .ok_or_else(invalid)?
                .parse()
                .map_err(|_| invalid())?,
        ),
    };
    let opts = grades::GradeStudentOpts {
        grader_id: grader,
        grade: grade.as_deref(),
        score,
        excuse: field(options, "excuse").map(|v| truth(Some(v))),
        prefer_points_over_scheme: truth(field(options, "prefer_points_over_scheme")),
        sub_assignment_tag: None,
        submission_type: None,
        url: None,
        body: None,
        post_manually: speed::assignment_post_manually(env.pool, asg.context_id, *assignment)
            .await?,
        discussion_checkpoints_enabled: scope.checkpoints,
        grader_is_account_admin: scope.admin || truth(field(options, "skip_grader_check")),
        request_id: &request,
    };
    let clock = Clock::Frozen(env.now().and_utc());
    let ctx = ActionEnv {
        app: super::super::app(),
        clock: &clock,
        domain_root_account_id: scope.course.root_account_id,
    };
    module_action::with_module_actions_env(
        ctx,
        grades::grade_group_batch(
            env.pool,
            *assignment,
            *original,
            *group,
            &students,
            &opts,
            env.now(),
        ),
    )
    .await
    .map_err(|e| JobError::new(e.0))?
    .map_err(|e| JobError::new(format!("{e:?}")))?;
    Ok(())
}
