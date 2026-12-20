//! Course jobs using the same enrollment and grade publication services as requests.
use crate::cartridge;
mod archive;
pub(super) use archive::QTI;
mod batch;
mod homeroom;
mod horizon;
mod report;
pub(super) use homeroom::sync as sync_homeroom_enrollments;
pub(super) mod sections;
use super::Call;
use canvas_core::yaml::RubyValue as R;
use canvas_db::courses_rows as db;
use canvas_jobs::worker::{Env, JobError};
use canvas_policy::facts::Settings;
use canvas_web_core::routes::{courses::w16_b2::grade_export, enrollments::current_state};

pub(super) const TAGS: &[&str] = &[
    "CourseSection#delete_enrollments_if_deleted",
    "CourseSection#ensure_enrollments_in_correct_section",
    "EnrollmentState.process_states_for_ids",
    "EnrollmentState.process_account_states_in_ranges",
    "EnrollmentState.process_term_states_in_ranges",
    "EnrollmentState.invalidate_states_for_course_or_section",
    "EnrollmentState.invalidate_access_for_course",
    "Course.do_batch_update",
    "Course#update_account_associations",
    "Course.update_account_associations",
    "Course#send_final_grades_to_endpoint",
    "Course#bulk_assign_enrollment_paces",
    "Course#ingest_horizon_content",
    "Course#sync_homeroom_enrollments",
    "Course#invite_uninvited_students",
    "Course#re_send_invitations!",
    "Course#clear_todo_list_cache",
    "Course#touch_admins",
    "ContentMigration#queue_migration",
    "ContentExport#export",
    "EpubExport#export",
    "EpubExport#mark_exported",
    "EpubExport#generate",
    "EpubExport#convert_to_epub",
    "WebZipExport#export",
    "WebZipExport#mark_exported",
    "WebZipExport#generate",
    "WebZipExport#convert_to_offline_web_zip",
    "ContentMigration#import_content",
    "CC::Importer::CCWorker#perform",
    "Canvas::Migration::Worker::CourseCopyWorker#perform",
    archive::QTI,
    archive::TAG,
    horizon::TAG,
    report::TAG,
    "CoursePacing::RemoveOverridesService.call",
    "ConditionalRelease::Service.release_mastery_paths_content_in_course",
    cartridge::blueprint::PERFORM_EXPORTS_TAG,
    cartridge::blueprint::START_NEW_MIGRATION_TAG,
    cartridge::blueprint::DESTROY_SUBSCRIPTIONS_TAG,
];

fn ids(values: &[R]) -> Result<Vec<i64>, JobError> {
    values
        .iter()
        .map(|v| match v {
            R::Int(id) => Ok(*id),
            _ => Err(JobError::new("Expected an integer ID")),
        })
        .collect()
}

async fn invalidate_states(
    env: &Env<'_>,
    class: &str,
    id: i64,
    access: bool,
) -> Result<Vec<i64>, JobError> {
    let course = match class {
        "Course" => true,
        "CourseSection" => false,
        _ => return Err(JobError::new("Expected Course or CourseSection")),
    };
    let mut tx = env.pool.begin().await?;
    let affected = if course && !access {
        db::invalidate_course_enrollment_states(&mut tx, id).await?
    } else {
        sqlx::query(
            "UPDATE enrollment_states es SET lock_version = COALESCE(es.lock_version, 0) + 1,
                state_is_current = FALSE, access_is_current = CASE WHEN $3 THEN FALSE ELSE es.access_is_current END
             FROM enrollments e WHERE e.id = es.enrollment_id AND e.workflow_state <> 'deleted'
               AND CASE WHEN $2 THEN e.course_id ELSE e.course_section_id END = $1
               AND es.state IN ('pending_invited','pending_active','invited','active','completed','inactive')"
        ).bind(id).bind(course).bind(access).execute(&mut *tx).await?.rows_affected()
    };
    tx.commit().await?;
    if affected == 0 {
        return Ok(vec![]);
    }
    Ok(sqlx::query_scalar(
        "SELECT e.id FROM enrollments e JOIN enrollment_states es ON es.enrollment_id = e.id
         WHERE CASE WHEN $2 THEN e.course_id ELSE e.course_section_id END = $1
           AND e.workflow_state <> 'deleted' AND (NOT es.state_is_current OR NOT es.access_is_current)"
    ).bind(id).bind(course).fetch_all(env.pool).await?)
}

async fn invalidate_access(env: &Env<'_>, course: i64, keys: &[R]) -> Result<Vec<i64>, JobError> {
    let mut states = vec![];
    for key in keys {
        if let R::Symbol(name) = key {
            match name.as_str() {
                "restrict_student_future_view" => {
                    states.extend(["pending_invited", "pending_active"])
                }
                "restrict_student_past_view" => states.push("completed"),
                _ => {}
            }
        }
    }
    let mut conn = env.pool.acquire().await?;
    if db::invalidate_course_enrollment_access(&mut conn, course, &states).await? == 0 {
        return Ok(vec![]);
    }
    Ok(db::course_enrollments_needing_state_calc(&mut conn, course)
        .await?
        .into_iter()
        .filter(|e| matches!(e.kind.as_str(), "StudentEnrollment" | "ObserverEnrollment"))
        .map(|e| e.id)
        .collect())
}

async fn enrollments(env: &Env<'_>, call: &Call) -> Result<Vec<i64>, JobError> {
    match (call.method.as_str(), call.args.as_slice()) {
        ("process_states_for_ids", [R::Array(values)]) => Ok(sqlx::query_scalar(
            "SELECT id FROM enrollments WHERE id = ANY($1)",
        )
        .bind(ids(values)?)
        .fetch_all(env.pool)
        .await?),
        (
            "process_term_states_in_ranges",
            [
                R::Int(start),
                R::Int(end),
                R::ActiveRecord { class, id },
                rest @ ..,
            ],
        ) if class == "EnrollmentTerm" => {
            let kind = match rest {
                [] | [R::Nil] => None,
                [R::Str(kind)] => Some(kind.as_str()),
                _ => return Err(JobError::new("Expected enrollment type")),
            };
            Ok(sqlx::query_scalar(
                "SELECT e.id FROM enrollments e JOIN courses c ON c.id = e.course_id
                 JOIN enrollment_states es ON es.enrollment_id = e.id
                 WHERE e.id BETWEEN $1 AND $2 AND c.enrollment_term_id = $3
                   AND ($4::text IS NULL OR e.type = $4) AND e.workflow_state <> 'deleted'
                   AND (NOT es.state_is_current OR NOT es.access_is_current)",
            )
            .bind(start)
            .bind(end)
            .bind(id)
            .bind(kind)
            .fetch_all(env.pool)
            .await?)
        }
        ("process_account_states_in_ranges", [R::Int(start), R::Int(end), R::Array(accounts)]) => {
            Ok(sqlx::query_scalar(
                "SELECT e.id FROM enrollments e JOIN courses c ON c.id = e.course_id
                 JOIN enrollment_states es ON es.enrollment_id = e.id
                 WHERE e.id BETWEEN $1 AND $2 AND c.account_id = ANY($3)
                   AND e.type IN ('StudentEnrollment','ObserverEnrollment')
                   AND (NOT es.state_is_current OR NOT es.access_is_current)",
            )
            .bind(start)
            .bind(end)
            .bind(ids(accounts)?)
            .fetch_all(env.pool)
            .await?)
        }
        ("invalidate_states_for_course_or_section", [R::ActiveRecord { class, id }]) => {
            invalidate_states(
                env,
                class,
                *id,
                matches!(call.keyword("invalidate_access"), Some(R::Bool(true))),
            )
            .await
        }
        ("invalidate_access_for_course", [R::ActiveRecord { class, id }, R::Array(keys)])
            if class == "Course" =>
        {
            invalidate_access(env, *id, keys).await
        }
        _ => Err(JobError::new("Invalid enrollment state arguments")),
    }
}

fn pace_param(value: &R) -> Result<canvas_web_core::api::Param, JobError> {
    use canvas_web_core::api::Param;
    Ok(match value {
        R::Nil => Param::Null,
        R::Int(n) => Param::Num(n.to_string()),
        R::Float(n) => Param::Num(n.to_string()),
        R::Bool(b) => Param::Bool(*b),
        R::Str(s) => Param::Str(s.clone()),
        R::Array(values) => Param::List(values.iter().map(pace_param).collect::<Result<_, _>>()?),
        R::Hash(entries) | R::HashWithIndifferentAccess(entries) => Param::Hash(
            entries
                .iter()
                .map(|(key, value)| {
                    let (R::Symbol(k) | R::Str(k)) = key else {
                        return Err(JobError::new("Invalid pace attribute name"));
                    };
                    Ok((k.clone(), pace_param(value)?))
                })
                .collect::<Result<_, JobError>>()?,
        ),
        _ => return Err(JobError::new("Invalid pace attribute")),
    })
}

async fn associations(env: &Env<'_>, call: &Call) -> Result<(), JobError> {
    let mut courses = Vec::new();
    let mut skip_users = false;
    match (&call.receiver, call.args.as_slice()) {
        (R::ActiveRecord { class, id }, []) if class == "Course" => {
            if db::course_by_id(env.pool, *id).await?.is_none() {
                return Err(JobError::not_found("Course"));
            }
            courses.push(*id);
        }
        (_, [R::Array(records), options @ ..])
            if call.tag == "Course.update_account_associations" =>
        {
            for record in records {
                match record {
                    R::ActiveRecord { class, id } if class == "Course" => courses.push(*id),
                    R::Int(id) => courses.push(*id),
                    R::Nil => (),
                    _ => return Err(JobError::new("Expected a course or course ID")),
                }
            }
            skip_users = matches!(
                call.keyword("skip_user_account_associations"),
                Some(R::Bool(true))
            ) || matches!(options, [R::Hash(fields)] if fields.iter().any(|(k,v)| matches!(k, R::Symbol(key) if key == "skip_user_account_associations") && matches!(v, R::Bool(true))));
        }
        _ => return Err(JobError::new("Invalid course associations arguments")),
    };
    let changed =
        canvas_jobs::registry::update_course_associations(env, &courses, skip_users).await?;
    for id in changed {
        let gid = call.shard_id.unwrap_or(0) * canvas_core::id::IDS_PER_SHARD + id;
        let key = format!("{{cache_register/courses/{gid}}}/account_associations");
        canvas_web_core::throttle::redis(super::app(), &["DEL", &key]).await;
    }
    Ok(())
}

pub(super) async fn perform(env: &Env<'_>, call: &Call) -> Result<(), JobError> {
    use canvas_web_core::routes::calendar::tz::CalTz;
    use canvas_web_courses::routes::courses;
    match (call.tag.as_str(), call.args.as_slice()) {
        ("Course.do_batch_update", _) => return batch::perform(env, call).await,
        ("Course#bulk_assign_enrollment_paces", [_, selected, params]) => {
            let values = match selected {
                R::Array(values) => values.as_slice(),
                R::Nil => &[],
                single => std::slice::from_ref(single),
            };
            let ids: Vec<_> = values
                .iter()
                .filter_map(|value| match value {
                    R::Int(id) => Some(*id),
                    R::Str(id) => Some(canvas_web_core::api::paginate::ruby_to_i(id)),
                    _ => None,
                })
                .collect();
            let enrollments: Vec<(i64, i64, i64)> = sqlx::query_as(
                "SELECT e.course_id, e.user_id, c.root_account_id FROM enrollments e
         JOIN courses c ON c.id = e.course_id WHERE e.id = ANY($1) ORDER BY e.id",
            )
            .bind(&ids)
            .fetch_all(env.pool)
            .await?;
            return canvas_web_modules::routes::pacing::assign_enrollment_paces(
                env.pool,
                enrollments,
                &pace_param(params)?,
                env.now(),
            )
            .await
            .map_err(|e| JobError::new(e.0));
        }
        ("Course.update_account_associations" | "Course#update_account_associations", _) => {
            return associations(env, call).await;
        }
        ("CoursePacing::RemoveOverridesService.call", [R::Int(id)]) => {
            let Some(course) = db::course_by_id(env.pool, *id).await? else {
                return Ok(());
            };
            let rows = db::course_pacing_overrides(env.pool, *id).await?;
            if rows.is_empty() {
                return Ok(());
            }
            courses::remove_pacing_overrides_inline(
                env.pool,
                *id,
                course.root_account_id,
                &rows,
                &CalTz::utc(),
                env.now(),
            )
            .await
            .map_err(|e| JobError::new(e.0))?;
            for (_, assignment, _) in rows {
                let gid = call.shard_id.unwrap_or(0) * canvas_core::id::IDS_PER_SHARD + assignment;
                let key = format!("{{cache_register/assignments/{gid}}}/availability");
                canvas_web_core::throttle::redis(super::app(), &["DEL", &key]).await;
            }
            return Ok(());
        }
        (
            "ConditionalRelease::Service.release_mastery_paths_content_in_course",
            [R::ActiveRecord { class, id }],
        ) if class == "Course" => {
            let course = db::course_by_id(env.pool, *id)
                .await?
                .ok_or_else(|| JobError::not_found("Course"))?;
            return courses::release_mastery_paths_inline(
                env.pool,
                *id,
                course.root_account_id,
                &CalTz::utc(),
                env.now(),
            )
            .await
            .map_err(|e| JobError::new(e.0));
        }
        _ => {}
    }
    if call.tag == "CourseSection#delete_enrollments_if_deleted"
        && let R::ActiveRecord { id, .. } = &call.receiver
    {
        return sections::delete(env, *id, call.shard_id.unwrap_or(0)).await;
    }
    if call.tag == "CourseSection#ensure_enrollments_in_correct_section"
        && let R::ActiveRecord { id, .. } = &call.receiver
    {
        return sections::repair(env, *id).await;
    }
    if call.tag == "ContentExport#export" {
        let R::ActiveRecord { class, id } = &call.receiver else {
            return Err(JobError::new("Expected ContentExport"));
        };
        if class != "ContentExport" {
            return Err(JobError::new("Expected ContentExport"));
        }
        let version = match call.args.first() {
            Some(v) => {
                let opts = cartridge::importer::ruby_to_json(v);
                if opts.get("version").and_then(|s| s.as_str()) == Some("1.3") {
                    cartridge::Version::V13
                } else {
                    cartridge::Version::V11
                }
            }
            None => cartridge::Version::V11,
        };
        let deletions = call.args.first().and_then(|v| {
            cartridge::importer::ruby_to_json(v)
                .get("deletions")
                .cloned()
        });
        cartridge::export::run_content_export(
            env,
            *id,
            Some(call.job_id),
            version,
            deletions.as_ref(),
        )
        .await?;
        return Ok(());
    }
    if matches!(
        call.tag.as_str(),
        "EpubExport#export"
            | "EpubExport#mark_exported"
            | "EpubExport#generate"
            | "EpubExport#convert_to_epub"
            | "WebZipExport#export"
            | "WebZipExport#mark_exported"
            | "WebZipExport#generate"
            | "WebZipExport#convert_to_offline_web_zip"
    ) {
        let R::ActiveRecord { class, id } = &call.receiver else {
            return Err(JobError::new("Expected EpubExport or WebZipExport"));
        };
        if !matches!(class.as_str(), "EpubExport" | "WebZipExport") {
            return Err(JobError::new("Expected EpubExport or WebZipExport"));
        }
        return match call.tag.as_str() {
            "EpubExport#export" => cartridge::epub::run_epub_export(env, *id, false, call.shard_id).await,
            "WebZipExport#export" => cartridge::epub::run_epub_export(env, *id, true, call.shard_id).await,
            "EpubExport#mark_exported" | "WebZipExport#mark_exported" => {
                cartridge::epub::run_mark_exported(env, *id, call.shard_id).await
            }
            "EpubExport#generate" => cartridge::epub::run_generate(env, *id, false, call.shard_id).await,
            "WebZipExport#generate" => cartridge::epub::run_generate(env, *id, true, call.shard_id).await,
            "EpubExport#convert_to_epub" => cartridge::epub::run_convert_to_epub(env, *id).await,
            "WebZipExport#convert_to_offline_web_zip" => {
                cartridge::epub::run_convert_to_offline_web_zip(env, *id, call.shard_id).await
            }
            _ => unreachable!(),
        };
    }
    if call.tag == "ContentMigration#import_content" {
        let R::ActiveRecord { class, id } = &call.receiver else {
            return Err(JobError::new("Expected ContentMigration"));
        };
        if class != "ContentMigration" {
            return Err(JobError::new("Expected ContentMigration"));
        }
        cartridge::importer::perform_import_content(env, *id, call.job_id).await?;
        record_course_copy_audit(env, *id, call.job_id).await?;
        return Ok(());
    }
    if call.tag == "CC::Importer::CCWorker#perform" {
        let id = match (call.field("migration_id"), call.args.first()) {
            (Some(R::Int(id)), _) => *id,
            (_, Some(R::ActiveRecord { class, id })) if class == "ContentMigration" => *id,
            _ => return Err(JobError::new("Expected migration_id")),
        };
        // Ruby CCWorker#perform rescues conversion/import errors after
        // calling cm.fail_with_error!, so the delayed_job finishes cleanly
        // without duplicating migration_issues via on_permanent_failure.
        if cartridge::importer::perform_cc_worker(env, id, call.job_id).await.is_ok() {
            record_course_copy_audit(env, id, call.job_id).await?;
        }
        return Ok(());
    }
    if call.tag == "Canvas::Migration::Worker::CourseCopyWorker#perform" {
        let id = match (call.field("migration_id"), call.args.first()) {
            (Some(R::Int(id)), _) => *id,
            (_, Some(R::ActiveRecord { class, id })) if class == "ContentMigration" => *id,
            _ => return Err(JobError::new("Expected migration_id")),
        };
        cartridge::importer::perform_course_copy_worker(env, id, call.job_id).await?;
        record_course_copy_audit(env, id, call.job_id).await?;
        return Ok(());
    }
    if call.tag == QTI {
        if cartridge::convert::qti_converter_absent() {
            return archive::disabled_qti(env, call).await;
        }
        let id = match (call.field("migration_id"), call.args.first()) {
            (Some(R::Int(id)), _) => *id,
            (_, Some(R::ActiveRecord { class, id })) if class == "ContentMigration" => *id,
            _ => return Err(JobError::new("Expected migration_id")),
        };
        return cartridge::importer::perform_qti_worker_enabled(env, id, call.job_id).await;
    }
    if call.tag == report::TAG {
        return report::perform(env, call).await;
    }
    if call.tag == horizon::TAG {
        return horizon::perform(env, call).await;
    }
    if call.tag == archive::TAG {
        return archive::perform(env, call).await;
    }
    if call.tag == "ContentMigration#queue_migration" {
        return retry_migration(env, call).await;
    }
    if call.tag == cartridge::blueprint::PERFORM_EXPORTS_TAG {
        return cartridge::blueprint::perform_exports(env, call).await;
    }
    if call.tag == cartridge::blueprint::START_NEW_MIGRATION_TAG {
        return cartridge::blueprint::start_new_migration(env, call).await;
    }
    if call.tag == cartridge::blueprint::DESTROY_SUBSCRIPTIONS_TAG {
        return cartridge::blueprint::destroy_subscriptions(env, call).await;
    }
    if let R::ActiveRecord { class, id } = &call.receiver
        && class == "Course"
    {
        match call.method.as_str() {
            "ingest_horizon_content" => return ingest_horizon(env, *id).await,
            "sync_homeroom_enrollments" => {
                let progress = match call.args.as_slice() {
                    [] | [R::Nil] => None,
                    [R::ActiveRecord { class, id }] if class == "Progress" => Some(*id),
                    _ => return Err(JobError::new("Expected progress")),
                };
                return sync_homeroom_enrollments(env, *id, progress).await;
            }
            "send_final_grades_to_endpoint" => return publish(env, call).await,
            "clear_todo_list_cache" | "touch_admins" => return clear_todos(env, call, *id).await,
            "invite_uninvited_students" | "re_send_invitations!" => {
                let course = db::course_by_id(env.pool, *id)
                    .await?
                    .ok_or_else(|| JobError::not_found("Course"))?;
                let root = canvas_db::accounts::find(env.pool, course.root_account_id)
                    .await?
                    .ok_or_else(|| JobError::not_found("Account"))?;
                let clock = canvas_web_core::ctx::Clock::Frozen(env.now().and_utc());
                let ctx = canvas_web_core::ctx::Ctx::for_service(super::app(), clock, root);
                if call.method == "re_send_invitations!" {
                    let [R::ActiveRecord { class, id: sender }] = call.args.as_slice() else {
                        return Err(JobError::new("Expected invitation sender"));
                    };
                    if class != "User" {
                        return Err(JobError::new("Expected User"));
                    }
                    return resend(&ctx, &course, *sender, env.now())
                        .await
                        .map_err(|e| JobError::new(e.0));
                }
                return canvas_web_courses::routes::courses::invite_uninvited_students(&ctx, *id)
                    .await
                    .map_err(|e| JobError::new(e.0));
            }
            _ => {}
        }
    }
    process_states_for_ids(env, &enrollments(env, call).await?).await
}

pub(super) async fn process_states_for_ids(env: &Env<'_>, ids: &[i64]) -> Result<(), JobError> {
    for &id in ids {
        current_state::ensure_current(env.pool, id, env.now())
            .await
            .map_err(|e| JobError::new(e.0))?;
    }
    Ok(())
}

async fn resend(
    ctx: &canvas_web_core::ctx::Ctx,
    course: &db::CourseFull,
    sender: i64,
    now: chrono::NaiveDateTime,
) -> Result<(), canvas_web_core::api::Fallback> {
    use canvas_policy::{
        enrollment_facts::GroupScope,
        ids::{CourseId, UserId},
    };
    use canvas_web_core::notifications_enrollment::{EnrollmentBroadcast, EnrollmentSave};
    use canvas_web_core::routes::courses::Perm;
    let scope = GroupScope {
        courses: vec![CourseId(course.id)],
        users: vec![UserId(sender)],
        ..Default::default()
    };
    let mut permissions = Perm::load_for_context(ctx, &scope).await?;
    let mut invited = permissions
        .ask(|policy| {
            let Some(c) = policy.facts.courses.get(&CourseId(course.id)) else {
                return Vec::new();
            };
            policy
                .visible_student_enrollments(c, Some(UserId(sender)))
                .filter(|e| e.workflow_state == "invited")
                .map(|e| e.id)
                .collect::<Vec<_>>()
        })
        .await?;
    invited.sort_unstable();
    let pool = ctx.app.db.default_pool();
    for id in invited {
        let Some(e) =
            canvas_db::enrollments_store::enrollment_in_course(pool, course.id, id).await?
        else {
            continue;
        };
        if e.workflow_state != "invited" {
            continue;
        }
        let mut broadcast = EnrollmentBroadcast::default();
        let save = EnrollmentSave {
            user_id: e.user_id,
            user_registered: canvas_db::notify_enrollment_rows::user_registered(pool, e.user_id)
                .await?,
            kind: &e.kind,
            self_enrolled: e.self_enrolled == Some(true),
            course_id: course.id,
            course_created: course.workflow_state == "created",
            root_account_id: course.root_account_id,
            section_id: e.course_section_id,
            new_record: false,
            was: Some("invited"),
            state: "invited",
            effective: "invited",
            re_send: true,
        };
        // `re_send_confirmation!` saves the unchanged enrollment, so its
        // after_save `recalculate_enrollment_state` still runs.
        current_state::ensure_current(pool, id, now).await?;
        broadcast.plan(ctx, &save).await?;
        broadcast.send(ctx, id).await?;
    }
    Ok(())
}

async fn retry_migration(env: &Env<'_>, call: &Call) -> Result<(), JobError> {
    use canvas_web_core::routes::migrations as migration;
    let R::ActiveRecord { class, id } = &call.receiver else {
        return Err(JobError::new("Expected migration"));
    };
    if class != "ContentMigration" {
        return Err(JobError::new("Expected migration"));
    }
    let mut cm = canvas_db::migrations_rows::content_migration_by_id(env.pool, *id)
        .await?
        .ok_or_else(|| JobError::not_found("ContentMigration"))?;
    let settings: Option<String> =
        sqlx::query_scalar("SELECT settings FROM accounts WHERE id = $1")
            .bind(cm.root_account_id)
            .fetch_optional(env.pool)
            .await?
            .flatten();
    let ms = migration::yaml_hash_entries(cm.migration_settings.as_deref());
    let plugin = migration::find_migration_plugin(cm.migration_type.as_deref().unwrap_or_default())
        .map(|p| migration::QueuePlugin {
            worker: migration::Worker::Class(p.worker_class.to_owned()),
            skip_conversion_step: p.skip_conversion_step,
        });
    let retry = match call.keyword("retry_count") {
        None => None,
        Some(R::Int(count)) => {
            let time = match call.keyword("expires_at") {
                Some(R::Object { class, ivars }) if class == "ActiveSupport::TimeWithZone" => {
                    migration::hash_get(ivars, "utc")
                }
                value => value,
            };
            let Some(R::Time(time)) = time else {
                return Err(JobError::new("Expected migration expiration"));
            };
            let expires_at = canvas_web_core::routes::auth::login::yaml_time_to_naive_utc(*time)
                .ok_or_else(|| JobError::new("Invalid migration expiration"))?;
            Some(migration::MigrationRetry {
                count: *count,
                expires_at,
                plugin: call.args.first().cloned().unwrap_or(R::Nil),
            })
        }
        _ => return Err(JobError::new("Invalid migration retry count")),
    };
    migration::queue_migration_attempt(
        env.pool,
        env.now(),
        &mut cm,
        ms,
        plugin,
        settings.as_deref(),
        retry,
    )
    .await
    .map_err(|e| JobError::new(e.0))?
    .map_err(JobError::new)
}

async fn clear_todos(env: &Env<'_>, call: &Call, course: i64) -> Result<(), JobError> {
    let association = match call.args.as_slice() {
        [] if call.method == "touch_admins" => "admins",
        [R::Symbol(name) | R::Str(name)] => name.as_str(),
        _ => return Err(JobError::new("invalid association")),
    };
    let kinds: &[&str] = match association {
        "admins" => &["TaEnrollment", "TeacherEnrollment", "DesignerEnrollment"],
        "instructors" => &["TaEnrollment", "TeacherEnrollment"],
        _ => return Err(JobError::new("invalid association")),
    };
    let users: Vec<i64> = sqlx::query_scalar(
        "SELECT DISTINCT u.id FROM enrollments e JOIN users u ON u.id = e.user_id
         WHERE e.course_id = $1 AND e.workflow_state <> 'deleted' AND e.type = ANY($2)",
    )
    .bind(course)
    .bind(kinds)
    .fetch_all(env.pool)
    .await?;
    let offset = call.shard_id.unwrap_or(0) * canvas_core::id::IDS_PER_SHARD;
    for user in users {
        let gid = if user < canvas_core::id::IDS_PER_SHARD {
            offset + user
        } else {
            user
        };
        let key = format!("{{cache_register/users/{gid}}}/todo_list");
        canvas_web_core::throttle::redis(super::app(), &["DEL", &key]).await;
    }
    Ok(())
}

async fn flag_env<'a>(env: &'a Env<'_>, root: i64) -> Result<canvas_flags::Env<'a>, JobError> {
    let pool = env.pool;
    Ok(canvas_flags::Env {
        pool,
        registry: env.flags,
        local: env.local,
        site_admin_id: canvas_db::accounts::special(pool, "site_admin")
            .await?
            .map(|a| a.id),
        domain_root_account_id: Some(root),
    })
}

async fn ingest_horizon(env: &Env<'_>, id: i64) -> Result<(), JobError> {
    let course = db::course_by_id(env.pool, id)
        .await?
        .ok_or_else(|| JobError::not_found("Course"))?;
    if course.horizon_course {
        let flags = flag_env(env, course.root_account_id).await?;
        let account = canvas_db::feature_flags::ContextRef::Account(course.account_id);
        if let Some(target) = canvas_flags::Target::load(&flags, account).await?
            && flags
                .feature_enabled(&target, "horizon_course_setting")
                .await?
        {
            // The open-source lib/pine_client.rb only defines enabled?.
            // Course#ingest_horizon_content calls this missing method before
            // iterating either collection. Preserve the inst-jobs failure.
            return Err(JobError::raised(
                "NoMethodError",
                "undefined method 'allowed_attachment_content_types' for class PineClient",
            ));
        }
    }
    Ok(())
}

async fn publish(env: &Env<'_>, call: &Call) -> Result<(), JobError> {
    let R::ActiveRecord { class, id } = &call.receiver else {
        return Err(JobError::new("Expected course"));
    };
    let [
        R::ActiveRecord {
            class: user,
            id: publisher,
        },
        rest @ ..,
    ] = call.args.as_slice()
    else {
        return Err(JobError::new("Expected publishing user"));
    };
    if class != "Course" || user != "User" {
        return Err(JobError::new("Invalid publisher or course"));
    }
    let selected = match rest {
        [] | [R::Nil] => None,
        [R::Int(id)] => Some(vec![*id]),
        [R::Array(values)] => Some(ids(values)?),
        _ => return Err(JobError::new("Expected student IDs")),
    };
    let pool = env.pool;
    let course = db::course_by_id(pool, *id)
        .await?
        .ok_or_else(|| JobError::not_found("Course"))?;
    let enrollments: Vec<i64> = sqlx::query_scalar(
        "SELECT id FROM enrollments WHERE course_id = $1 AND type = 'StudentEnrollment'
           AND workflow_state NOT IN ('rejected','completed','deleted','inactive')
           AND ($2::bigint[] IS NULL OR user_id = ANY($2))",
    )
    .bind(id)
    .bind(&selected)
    .fetch_all(pool)
    .await?;
    let mut visible = canvas_db::gradebook_rows::admin_visible_student_ids(pool, *id).await?;
    if let Some(ids) = selected.filter(|ids| !ids.is_empty()) {
        visible.retain(|id| ids.contains(id));
    }
    canvas_db::grade_calculator::recompute_final_score(
        pool,
        &visible,
        *id,
        env.now(),
        Default::default(),
    )
    .await?;
    let Some((true, settings)) =
        canvas_db::gradebook_rows::plugin_setting_with_yaml(pool, "grade_export").await?
    else {
        let message = "final grade publishing disabled";
        db::set_grade_publication_status(pool, &enrollments, "error", Some(message)).await?;
        return Err(JobError::new(message));
    };
    let config = Settings::parse(settings.as_deref());
    let wait = grade_export::enabled(&config, "wait_for_success")
        && config
            .get("success_timeout")
            .and_then(|v| v.as_i64())
            .unwrap_or_else(|| {
                canvas_web_core::api::paginate::ruby_to_i(
                    config.str("success_timeout").unwrap_or("600"),
                )
            })
            > 0;
    let flags = flag_env(env, course.root_account_id).await?;
    let root = call.shard_id.unwrap_or(0) * canvas_core::id::IDS_PER_SHARD + course.root_account_id;
    let clock = canvas_web_core::ctx::Clock::Frozen(env.now().and_utc());
    if let Some((_, message)) = grade_export::send_recomputed_grades(
        &flags,
        clock,
        &course,
        *publisher,
        root,
        &config,
        &enrollments,
        wait,
    )
    .await
    .map_err(|e| JobError::new(e.0))?
    {
        return Err(JobError::new(message));
    }
    Ok(())
}

pub(super) async fn on_permanent_failure(
    env: &Env<'_>,
    call: &Call,
    error: &JobError,
) -> Result<(), sqlx::Error> {
    match call.tag.as_str() {
        "ContentExport#export" => {
            if let R::ActiveRecord { class, id } = &call.receiver
                && class == "ContentExport"
            {
                let _ = cartridge::export::fail_content_export(env, *id, error).await;
            }
        }
        "EpubExport#export"
        | "EpubExport#generate"
        | "WebZipExport#export"
        | "WebZipExport#generate" => {
            if let R::ActiveRecord { class, id } = &call.receiver
                && matches!(class.as_str(), "EpubExport" | "WebZipExport")
            {
                let _ = cartridge::epub::mark_as_failed(env, *id).await;
            }
        }
        "ContentMigration#import_content" => {
            if let R::ActiveRecord { class, id } = &call.receiver
                && class == "ContentMigration"
            {
                let _ =
                    cartridge::importer::fail_with_error(env, *id, error, None, "error")
                        .await;
            }
        }
        "CC::Importer::CCWorker#perform"
        | "Canvas::Migration::Worker::CourseCopyWorker#perform"
        | "Canvas::Migration::Worker::QtiWorker#perform"
        | "Canvas::Migration::Worker::ZipFileWorker#perform" => {
            let id = match (call.field("migration_id"), call.args.first()) {
                (Some(R::Int(id)), _) => Some(*id),
                (_, Some(R::ActiveRecord { class, id })) if class == "ContentMigration" => Some(*id),
                _ => None,
            };
            if let Some(id) = id {
                let _ =
                    cartridge::importer::fail_with_error(env, id, error, None, "error")
                        .await;
            }
        }
        cartridge::blueprint::PERFORM_EXPORTS_TAG => {
            if let R::ActiveRecord { class, id } = &call.receiver
                && class == "MasterCourses::MasterMigration"
            {
                let _ = cartridge::blueprint::fail_export_with_error(env, *id, &error.message).await;
            }
        }
        _ => {}
    }
    Ok(())
}

/// Port of `Auditors::Course.record_copied` called by `Importers::CourseContentImporter`
/// when a course copy migration finishes in `imported` state.
async fn record_course_copy_audit(env: &Env<'_>, cm_id: i64, job_id: i64) -> Result<(), JobError> {
    let row: Option<(Option<String>, i64, Option<i64>, Option<i64>, String, Option<String>)> =
        sqlx::query_as(
            "SELECT context_type, context_id, source_course_id, user_id, workflow_state, migration_settings
             FROM content_migrations WHERE id = $1",
        )
        .bind(cm_id)
        .fetch_optional(env.pool)
        .await?;
    let Some((context_type, dest_course_id, mut source_course_id, user_id, workflow_state, settings_raw)) = row else {
        return Ok(());
    };
    if workflow_state != "imported" || context_type.as_deref() != Some("Course") {
        return Ok(());
    }
    let mut source = "manual".to_string();
    if let Some(raw) = settings_raw.as_deref()
        && let Ok(R::Hash(entries) | R::HashWithIndifferentAccess(entries)) =
            canvas_jobs::ruby::yaml::decode_job(raw)
    {
        for (k, v) in entries {
            let key = match k {
                R::Str(s) | R::Symbol(s) => s,
                _ => continue,
            };
            if key == "source_course_id" && source_course_id.is_none() {
                source_course_id = match v {
                    R::Int(n) => Some(n),
                    R::Str(s) => s.parse::<i64>().ok(),
                    _ => None,
                };
            } else if key == "initiated_source" {
                match v {
                    R::Str(s) | R::Symbol(s) if !s.is_empty() => source = s,
                    _ => {}
                }
            }
        }
    }
    let Some(src_course_id) = source_course_id else {
        return Ok(());
    };
    let dest_acct: Option<i64> =
        sqlx::query_scalar("SELECT account_id FROM courses WHERE id = $1")
            .bind(dest_course_id)
            .fetch_optional(env.pool)
            .await?;
    let src_acct: Option<i64> =
        sqlx::query_scalar("SELECT account_id FROM courses WHERE id = $1")
            .bind(src_course_id)
            .fetch_optional(env.pool)
            .await?;
    let (Some(dest_acct), Some(src_acct)) = (dest_acct, src_acct) else {
        return Ok(());
    };
    let now = env.now();
    let mut conn = env.pool.acquire().await?;
    let u1 = canvas_web_core::file_store::generate_uuid();
    // `Shard.global_id_for`, and the job's request id
    let shard = env.current_shard_id().await?;
    let request_id = job_id.to_string();
    let d1 = format!(r#"{{"copied_from":{}}}"#, canvas_db::shards::global_id(shard, src_course_id));
    let _ = canvas_db::courses_rows::insert_course_audit_record(
        &mut conn,
        &canvas_db::courses_rows::CourseAuditRecord {
            uuid: &u1,
            account_id: dest_acct,
            course_id: dest_course_id,
            data_json: &d1,
            event_source: &source,
            event_type: "copied_from",
            request_id: &request_id,
            user_id,
            created_at: now,
        },
    )
    .await?;
    let u2 = canvas_web_core::file_store::generate_uuid();
    let d2 = format!(r#"{{"copied_to":{}}}"#, canvas_db::shards::global_id(shard, dest_course_id));
    let _ = canvas_db::courses_rows::insert_course_audit_record(
        &mut conn,
        &canvas_db::courses_rows::CourseAuditRecord {
            uuid: &u2,
            account_id: src_acct,
            course_id: src_course_id,
            data_json: &d2,
            event_source: &source,
            event_type: "copied_to",
            request_id: &request_id,
            user_id,
            created_at: now,
        },
    )
    .await?;
    Ok(())
}

#[cfg(test)]
use canvas_jobs::queue;
#[cfg(test)]
const EXPECTED_TABLES: usize = 9;
#[cfg(test)]
#[path = "../../../../scripts/jobs-courses/compare.rs"]
mod parity;

#[cfg(test)]
#[path = "courses/tests.rs"]
mod tests;

#[cfg(test)]
#[path = "../cartridge/pipeline_tests.rs"]
mod pipeline_tests;
