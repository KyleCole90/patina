//! `Submission` save callbacks that write outside the submission row: the
//! stream item (`on_update_send_to_streams`), `touch_user`, and the jobs
//! `touch_graders`, `update_assignment`, `queue_websnap` and
//! `update_body_word_count_later` enqueue. `submissions_grading` runs them
//! from its one save path, so every grade and submit write gets them.

use canvas_core::yaml::{self, RubyValue as R};
use chrono::{Duration, NaiveDateTime};
use sqlx::PgPool;

use crate::submissions_grading::SubmissionFullRow;

/// `on_update_send_to_streams`' condition: graded in the last 5 minutes.
pub fn sends_to_stream(sub: &SubmissionFullRow, now: NaiveDateTime) -> bool {
    sub.graded_at.is_some_and(|g| g > (now - Duration::minutes(5)).into()) && sub.workflow_state != "deleted"
}

/// `on_update_send_to_streams { user_id if graded_at > 5.minutes.ago }`:
/// `StreamItem.generate_all(submission, [user_id])`. `leading` is the
/// in-memory attribute order (see `SubmissionFullRow::loaded_ruby_entries`).
pub async fn send_to_stream(
    pool: &PgPool,
    sub: &SubmissionFullRow,
    leading: &[&str],
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    if !sends_to_stream(sub, now) {
        return Ok(());
    }
    generate_all(pool, sub, leading, now).await
}

/// A new `SubmissionComment`'s `on_create_send_to_streams { submission.user_id }`
/// (an author other than the student, no provisional grade): the stream
/// item is the reloaded submission's (`StreamItem.root_object`).
pub async fn send_comment_to_stream(pool: &PgPool, submission_id: i64, now: NaiveDateTime) -> Result<(), sqlx::Error> {
    send_loaded_comment_to_stream(pool, submission_id, &["assignment_id", "group_id"], now).await
}

/// Stream a comment made on an already loaded submission. ActiveRecord
/// serializes the columns assigned on that instance ahead of the rest.
pub async fn send_loaded_comment_to_stream(
    pool: &PgPool, submission_id: i64, leading: &[&str], now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    match crate::submissions_grading::load_submission_by_id(pool, submission_id).await? {
        Some(sub) => generate_all_for(pool, &sub, leading, &[sub.user_id], now).await,
        None => Ok(()),
    }
}

/// `SubmissionComment`'s `on_create_send_to_streams` for arbitrary recipients
/// (e.g. `course.instructors_in_charge_of(author_id)` when the student comments).
pub async fn send_comment_to_stream_recipients(
    pool: &PgPool,
    submission_id: i64,
    recipients: &[i64],
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    if recipients.is_empty() {
        return Ok(());
    }
    let Some(sub) = crate::submissions_grading::load_submission_by_id(pool, submission_id).await? else {
        return Ok(());
    };
    stream_comment_on_loaded(pool, &sub, recipients, now).await
}

/// SubmissionComment broadcasts the submission instance it was given.
/// The database trigger has already changed last_comment_at by this point.
pub async fn stream_comment_on_loaded(
    pool: &PgPool,
    sub: &SubmissionFullRow,
    recipients: &[i64],
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    if recipients.is_empty() {
        return Ok(());
    }
    generate_all_for(pool, sub, &["assignment_id", "group_id"], recipients, now).await
}

/// `StreamItem.generate_all(submission, [submission.user_id])`.
async fn generate_all(
    pool: &PgPool,
    sub: &SubmissionFullRow,
    leading: &[&str],
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    generate_all_for(pool, sub, leading, &[sub.user_id], now).await
}

async fn generate_all_for(
    pool: &PgPool,
    sub: &SubmissionFullRow,
    leading: &[&str],
    recipients: &[i64],
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    generate(pool, sub, leading, recipients, None, now).await
}

/// IncomingMail touches the submission and notifies the instructors of
/// an unread comment without loading the usual assignment associations.
pub async fn send_mail_comment_to_stream(pool: &PgPool, id: i64, recipients: &[i64], now: NaiveDateTime) -> Result<(), sqlx::Error> {
    if recipients.is_empty() { return Ok(()); }
    if let Some(sub) = crate::submissions_grading::load_submission_by_id(pool, id).await? {
        generate_for_recipients(pool, &sub, &["updated_at"], recipients, Some("unread"), now).await?;
    }
    Ok(())
}

/// `instructor_state: None` is `StreamItem.object_unread_for_user`, each
/// recipient's own `Submission#read_state`.
pub async fn generate_for_recipients(
    pool: &PgPool, sub: &SubmissionFullRow, leading: &[&str], recipients: &[i64], instructor_state: Option<&str>, now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    generate(pool, sub, leading, recipients, instructor_state, now).await
}

/// `StreamItem.generate_all`: each instance's state is `submission.read_state(user)`
/// unless the caller fixes the other recipients' state.
async fn generate(
    pool: &PgPool, sub: &SubmissionFullRow, leading: &[&str], recipients: &[i64], instructor_state: Option<&str>, now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    let course_id = sub.course_id;
    let (data, suppress_assignment) = stream_data(pool, sub, leading, course_id).await?;

    // `generate_or_update`: regenerate the submission's item, or insert one
    let existing: Option<(i64, Option<String>, Option<String>, Option<i64>)> =
        sqlx::query_as("SELECT id, data, context_type, context_id FROM stream_items WHERE asset_type = 'Submission' AND asset_id = $1")
            .bind(sub.id)
            .fetch_optional(pool)
            .await?;
    let item_id = match existing {
        Some((id, old_data, old_ct, old_cid)) => {
            if old_data.as_deref() != Some(data.as_str())
                || old_ct.as_deref() != Some("Course")
                || old_cid != Some(course_id)
            {
                let mut scope = crate::shards::WriteScope::for_parent(pool, course_id).await?;
                sqlx::query("UPDATE stream_items SET data = $2, context_type = 'Course', context_id = $3, updated_at = $4 WHERE id = $1")
                    .bind(scope.stored(id)?)
                    .bind(&data)
                    .bind(scope.stored(course_id)?)
                    .bind(now)
                    .execute(&mut *scope.tx)
                    .await?;
                scope.tx.commit().await?;
            }
            id
        }
        None => {
            let mut scope = crate::shards::WriteScope::for_parent(pool, course_id).await?;
            let raw: i64 = sqlx::query_scalar(
                "INSERT INTO stream_items (data, created_at, updated_at, context_type, context_id, asset_type, asset_id)
                 VALUES ($1, $2, $2, 'Course', $3, 'Submission', $4) RETURNING id",
            )
            .bind(&data)
            .bind(now)
            .bind(scope.stored(course_id)?)
            .bind(scope.stored(sub.id)?)
            .fetch_one(&mut *scope.tx)
            .await?;
            let id = scope.returned(raw)?;
            scope.tx.commit().await?;
            id
        }
    };

    let mut states = std::collections::HashMap::new();
    for &uid in recipients {
        if uid == sub.user_id || instructor_state.is_none() {
            states.insert(uid, read_state(pool, sub, uid).await?);
        }
    }
    for (_, group) in crate::shards::group_by_shard(recipients) {
        let mut scope = crate::shards::WriteScope::for_parent(pool, group[0]).await?;
        let local_item_id = scope.stored(item_id)?;
        let local_course_id = scope.stored(course_id)?;
        let local_group = scope.stored_slice(&group)?;
        sqlx::query("DELETE FROM stream_item_instances WHERE stream_item_id = $1 AND user_id = ANY($2)")
            .bind(local_item_id)
            .bind(&local_group)
            .execute(&mut *scope.tx)
            .await?;
        for &uid in &group {
            let hidden = if uid == sub.user_id {
                sub.posted_at.is_none() || suppress_assignment
            } else {
                suppress_assignment
            };
            let state = states.get(&uid).copied().or(instructor_state).unwrap_or("read");
            sqlx::query(
                "INSERT INTO stream_item_instances (stream_item_id, user_id, hidden, workflow_state, context_type, context_id)
                 VALUES ($1, $2, $3, $4, 'Course', $5)",
            )
            .bind(local_item_id)
            .bind(scope.stored(uid)?)
            .bind(hidden)
            .bind(state)
            .bind(local_course_id)
            .execute(&mut *scope.tx)
            .await?;
        }
        // `touch_all_skip_locked`
        sqlx::query(
            "UPDATE users SET updated_at = $2 WHERE id IN (
               SELECT id FROM users WHERE id = ANY($1) ORDER BY id FOR NO KEY UPDATE SKIP LOCKED)",
        )
        .bind(&local_group)
        .bind(now)
        .execute(&mut *scope.tx)
        .await?;
        scope.tx.commit().await?;
    }
    Ok(())
}

/// `StreamItem.delete_all_for(submission, comment)`: a destroyed comment
/// regenerates its submission's item from a freshly loaded record.
pub async fn regenerate_stream_item(pool: &PgPool, submission_id: i64, now: NaiveDateTime) -> Result<(), sqlx::Error> {
    let existing: Option<(i64, Option<String>)> =
        sqlx::query_as("SELECT id, data FROM stream_items WHERE asset_type = 'Submission' AND asset_id = $1")
            .bind(submission_id)
            .fetch_optional(pool)
            .await?;
    let Some((item_id, old)) = existing else { return Ok(()) };
    let Some(sub) = crate::submissions_grading::load_submission_by_id(pool, submission_id).await? else {
        return Ok(());
    };
    let (data, _) = stream_data(pool, &sub, &[], sub.course_id).await?;
    if old.as_deref() == Some(data.as_str()) {
        return Ok(());
    }
    let mut scope = crate::shards::WriteScope::for_parent(pool, sub.course_id).await?;
    sqlx::query("UPDATE stream_items SET data = $2, updated_at = $3 WHERE id = $1")
        .bind(scope.stored(item_id)?)
        .bind(&data)
        .bind(now)
        .execute(&mut *scope.tx)
        .await?;
    scope.tx.commit().await
}

/// `StreamItem#generate_data` for a `Submission`.
pub async fn stream_data(pool: &PgPool, sub: &SubmissionFullRow, leading: &[&str], course_id: i64) -> Result<(String, bool), sqlx::Error> {
    #[derive(sqlx::FromRow)]
    struct Asg {
        title: Option<String>,
        due_at: Option<NaiveDateTime>,
        points_possible: Option<f64>,
        submission_types: Option<String>,
        group_category_id: Option<i64>,
        suppress_assignment: bool,
    }
    let asg: Asg = sqlx::query_as(
        "SELECT title, due_at, points_possible, submission_types, group_category_id,
                COALESCE(suppress_assignment, FALSE) AS suppress_assignment
         FROM assignments WHERE id = $1",
    )
    .bind(sub.assignment_id)
    .fetch_one(pool)
    .await?;
    let course_short: Option<String> = sqlx::query_scalar("SELECT course_code FROM courses WHERE id = $1")
        .bind(course_id)
        .fetch_optional(pool)
        .await?
        .flatten();
    let user_short: Option<String> = sqlx::query_scalar("SELECT COALESCE(short_name, name) FROM users WHERE id = $1")
        .bind(sub.user_id)
        .fetch_optional(pool)
        .await?
        .flatten();

    let opt_str = |v: Option<String>| v.map_or(R::Nil, R::Str);
    let mut res: Vec<(R, R)> = sub
        .loaded_ruby_entries(leading)
        .into_iter()
        .filter(|(k, _)| !matches!(k, R::Str(s) if s == "body"))
        .collect();
    // the document's times share the first one's zone (always written: created_at)
    let due_at = match asg.due_at {
        Some(t) => R::Object {
            class: "ActiveSupport::TimeWithZone".into(),
            ivars: vec![
                (R::Str("utc".into()), R::Time(ruby_time(t))),
                (R::Str("zone".into()), R::Alias(1)),
                (R::Str("time".into()), R::Time(ruby_time(t))),
            ],
        },
        None => R::Nil,
    };
    res.push((
        R::Str("assignment".into()),
        R::Hash(vec![
            (R::Str("id".into()), R::Int(sub.assignment_id)),
            (R::Str("title".into()), opt_str(asg.title)),
            (R::Str("due_at".into()), due_at),
            (R::Str("points_possible".into()), asg.points_possible.map_or(R::Nil, R::Float)),
            (R::Str("submission_types".into()), opt_str(asg.submission_types)),
            (R::Str("group_category_id".into()), asg.group_category_id.map_or(R::Nil, R::Int)),
        ]),
    ));
    res.push((R::Symbol("course_id".into()), R::Int(course_id)));
    res.push((R::Str("context_short_name".into()), R::Str(course_short.unwrap_or_default())));
    res.push((R::Str("type".into()), R::Str("Submission".into())));
    let target_shard = canvas_core::id::GlobalId(course_id).shard();
    if target_shard != 0 {
        let login = crate::shards::default_shard_id(pool).await?;
        if login != 0 {
            localize_ruby_ids(&mut res, login, target_shard)?;
        }
    }
    res.push((R::Str("user_short_name".into()), opt_str(user_short)));
    Ok((yaml::encode_ruby(&R::Hash(res)), asg.suppress_assignment))
}

/// `change_item_read_state`'s tail: `StreamItem.update_read_state_for_asset(self,
/// read_state(user), user.id)` after `ContentParticipation.participate`. The
/// item lives on the submission's shard, its instance on the user's.
pub(crate) async fn update_stream_read_state(pool: &PgPool, sub: &SubmissionFullRow) -> Result<(), sqlx::Error> {
    let state = read_state(pool, sub, sub.user_id).await?;
    let item = {
        let mut scope = crate::shards::WriteScope::for_parent(pool, sub.id).await?;
        let local: Option<i64> = sqlx::query_scalar(
            "SELECT id FROM stream_items WHERE asset_type = 'Submission' AND asset_id = $1 LIMIT 1",
        )
        .bind(scope.stored(sub.id)?)
        .fetch_optional(&mut *scope.tx)
        .await?;
        local.map(|id| scope.returned(id)).transpose()?
    };
    let Some(item) = item else { return Ok(()) };
    let mut scope = crate::shards::WriteScope::for_parent(pool, sub.user_id).await?;
    sqlx::query(
        "UPDATE stream_item_instances SET workflow_state = $3
         WHERE id = (SELECT id FROM stream_item_instances
                     WHERE stream_item_id = $1 AND user_id = $2 ORDER BY id LIMIT 1)
           AND workflow_state IS DISTINCT FROM $3",
    )
    .bind(scope.stored(item)?)
    .bind(scope.stored(sub.user_id)?)
    .bind(state)
    .execute(&mut *scope.tx)
    .await?;
    scope.tx.commit().await
}

/// [`update_stream_read_state`] for a submission the caller holds by id.
pub async fn sync_stream_read_state(pool: &PgPool, submission_id: i64) -> Result<(), sqlx::Error> {
    match crate::submissions_grading::load_submission_by_id(pool, submission_id).await? {
        Some(sub) => update_stream_read_state(pool, &sub).await,
        None => Ok(()),
    }
}

/// `Submission#read_state(user)`.
async fn read_state(pool: &PgPool, sub: &SubmissionFullRow, user_id: i64) -> Result<&'static str, sqlx::Error> {
    let states: Vec<String> = sqlx::query_scalar(
        "SELECT workflow_state FROM content_participations
         WHERE content_type = 'Submission' AND content_id = $1 AND user_id = $2",
    )
    .bind(sub.id)
    .bind(user_id)
    .fetch_all(pool)
    .await?;
    if !states.is_empty() {
        return Ok(if states.iter().any(|s| s == "unread") { "unread" } else { "read" });
    }
    let asg_deleted: bool =
        sqlx::query_scalar("SELECT workflow_state = 'deleted' FROM assignments WHERE id = $1")
            .bind(sub.assignment_id)
            .fetch_one(pool)
            .await?;
    if asg_deleted || sub.posted_at.is_none() {
        return Ok("read");
    }
    if sub.grade.is_some() || sub.score.is_some() {
        return Ok("unread");
    }
    let comments: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM submission_comments
         WHERE submission_id = $1 AND draft = FALSE AND hidden = FALSE AND provisional_grade_id IS NULL
           AND author_id <> $2)",
    )
    .bind(sub.id)
    .bind(sub.user_id)
    .fetch_one(pool)
    .await?;
    Ok(if comments { "unread" } else { "read" })
}

fn ruby_time(t: NaiveDateTime) -> yaml::Time {
    use chrono::{Datelike, Timelike};
    yaml::Time {
        year: t.year(),
        month: t.month() as u8,
        day: t.day() as u8,
        hour: t.hour() as u8,
        min: t.minute() as u8,
        sec: t.second() as u8,
        nsec: t.nanosecond(),
        utc: true,
        utc_offset: 0,
    }
}

/// `touch_user`.
// write-safety: `user.touch`; Rails' rerun touches it again
pub async fn touch_user(pool: &PgPool, user_id: i64, now: NaiveDateTime) -> Result<(), sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, user_id).await?;
    let __res = {
    sqlx::query("UPDATE users SET updated_at = $2 WHERE id = $1")
        .bind(scope.stored(user_id)?)
        .bind(now)
        .execute(&mut *scope.tx)
        .await
        .map(drop)

    }?;
    scope.tx.commit().await?;
    Ok(__res)
}

/// What a save changed, for the job callbacks.
pub struct SavedChanges {
    pub attempt_changed: bool,
    pub body_changed: bool,
    /// `Submission.suspend_callbacks(:update_assignment, :touch_graders)`
    pub suspend_assignment_callbacks: bool,
    /// `assignment_changed_not_sub`: `update_assignment` does nothing
    pub skip_update_assignment: bool,
}

/// The after_save jobs, in callback order: `update_body_word_count_later`,
/// `touch_graders`, `update_assignment`, `queue_websnap`.
pub async fn enqueue_after_save_jobs(
    pool: &PgPool,
    sub: &SubmissionFullRow,
    course_id: i64,
    root_account_id: i64,
    changes: &SavedChanges,
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    enqueue_after_save_jobs_with_graders(pool, sub, course_id, root_account_id, changes, true, now).await
}

pub async fn enqueue_after_save_jobs_with_graders(
    pool: &PgPool,
    sub: &SubmissionFullRow,
    course_id: i64,
    root_account_id: i64,
    changes: &SavedChanges,
    touch: bool,
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    let default_shard = crate::default_shard_id(pool).await?;
    let get_word_count_from_body =
        sub.body.is_some() && !matches!(sub.submission_type.as_deref(), Some("online_quiz" | "online_upload"));
    if changes.body_changed && get_word_count_from_body && site_admin_flag_on(pool, "use_body_word_count").await? {
        let ra_gid = crate::shards::global_id(default_shard, root_account_id);
        let sub_gid = crate::shards::global_id(default_shard, sub.id);
        let strand = format!("Submission#update_body_word_count/{ra_gid}");
        enqueue(
            pool,
            Job {
                class: "Submission",
                id: sub.id,
                method: "update_body_word_count",
                args: None,
                permanent_fail_cb: Some("set_body_word_count_to_zero"),
                priority: 10,
                run_at: now,
                strand: Some(&strand),
                singleton: format!("update_body_word_count{sub_gid}"),
                use_earliest: true,
            },
            default_shard,
            now,
        )
        .await?;
    }
    if changes.suspend_assignment_callbacks {
        return queue_websnap(pool, sub, changes, default_shard, now).await;
    }
    if touch {
        touch_graders(pool, course_id, now).await?;
    }
    if changes.skip_update_assignment {
        return queue_websnap(pool, sub, changes, default_shard, now).await;
    }
    // `update_assignment`
    let sub_gid = crate::shards::global_id(default_shard, sub.id);
    enqueue(
        pool,
        Job {
            class: "Submission",
            id: sub.id,
            method: "context_module_action",
            args: None,
            permanent_fail_cb: None,
            priority: 10,
            run_at: now,
            strand: None,
            singleton: format!("submission_context_module_action_{sub_gid}"),
            use_earliest: false,
        },
        default_shard,
        now,
    )
    .await?;
    queue_websnap(pool, sub, changes, default_shard, now).await
}

/// Bulk grading suspends this callback until all submissions have been saved.
pub async fn touch_graders(pool: &PgPool, course_id: i64, now: NaiveDateTime) -> Result<(), sqlx::Error> {
    let default_shard = crate::default_shard_id(pool).await?;
    let course_gid = crate::shards::global_id(default_shard, course_id);
    // `touch_graders`: `course.clear_todo_list_cache_later(:admins)`
    enqueue(
        pool,
        Job {
            class: "Course",
            id: course_id,
            method: "clear_todo_list_cache",
            args: Some(":admins"),
            permanent_fail_cb: None,
            priority: 10,
            run_at: now + Duration::seconds(15),
            strand: None,
            singleton: format!("course_clear_cache_{course_gid}_admins"),
            use_earliest: false,
        },
        default_shard,
        now,
    )
    .await
}

/// `queue_websnap`
async fn queue_websnap(
    pool: &PgPool,
    sub: &SubmissionFullRow,
    changes: &SavedChanges,
    default_shard: i64,
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    if sub.attachment_id.is_none()
        && changes.attempt_changed
        && sub.url.is_some()
        && sub.submission_type.as_deref() == Some("online_url")
    {
        let (local_id, shard_id) = record_shard_target(sub.id, default_shard);
        insert_job(
            pool,
            &handler("Submission", local_id, "get_web_snapshot", None, None),
            "Submission#get_web_snapshot",
            20,
            now,
            None,
            None,
            false,
            shard_id,
            now,
        )
        .await?;
    }
    Ok(())
}

/// An `allowed_on` Site Admin flag: on unless Site Admin turned it off.
async fn site_admin_flag_on(pool: &PgPool, feature: &str) -> Result<bool, sqlx::Error> {
    let Some(site_admin) = crate::accounts::special(pool, "site_admin").await? else {
        return Ok(true);
    };
    let off: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM feature_flags
         WHERE context_type = 'Account' AND context_id = $1 AND feature = $2 AND state = 'off')",
    )
    .bind(site_admin.id)
    .bind(feature)
    .fetch_one(pool)
    .await?;
    Ok(!off)
}

struct Job<'a> {
    class: &'a str,
    id: i64,
    method: &'a str,
    /// one symbol argument, as yaml (`:admins`)
    args: Option<&'a str>,
    permanent_fail_cb: Option<&'a str>,
    priority: i32,
    run_at: NaiveDateTime,
    strand: Option<&'a str>,
    singleton: String,
    /// inst-jobs' default `on_conflict: :use_earliest` (else `:loose`)
    use_earliest: bool,
}

fn record_shard_target(id: i64, default_shard: i64) -> (i64, Option<i64>) {
    let g = canvas_core::id::GlobalId(id);
    if g.shard() != 0 {
        (g.local(), Some(g.shard()))
    } else if default_shard != 0 {
        (id, Some(default_shard))
    } else {
        (id, None)
    }
}

/// `delay(singleton:)`: with `:loose` a queued singleton wins; with
/// `:use_earliest` it takes the earlier `run_at`.
async fn enqueue(pool: &PgPool, job: Job<'_>, default_shard: i64, now: NaiveDateTime) -> Result<(), sqlx::Error> {
    let tag = format!("{}#{}", job.class, job.method);
    let (local_id, shard_id) = record_shard_target(job.id, default_shard);
    let h = handler(job.class, local_id, job.method, job.args, job.permanent_fail_cb);
    insert_job(pool, &h, &tag, job.priority, job.run_at, job.strand, Some(&job.singleton), job.use_earliest, shard_id, now).await?;
    let _ = ENQUEUED.try_with(|s| s.borrow_mut().insert(job.singleton));
    Ok(())
}

tokio::task_local! {
    /// Singletons the submission save callbacks enqueued for this request.
    static ENQUEUED: std::cell::RefCell<std::collections::HashSet<String>>;
}

/// Serve one request with its own record of enqueued save callbacks.
pub async fn scope_request<F: std::future::Future>(f: F) -> F::Output {
    ENQUEUED.scope(Default::default(), f).await
}

/// Whether this request's `Submission` save already enqueued `singleton`:
/// Rails saves once, so a handler's own after-save enqueue must not repeat it.
pub fn enqueued_in_request(singleton: &str) -> bool {
    ENQUEUED.try_with(|s| s.borrow().contains(singleton)).unwrap_or(false)
}

/// A `Delayed::PerformableMethod` on a record, as Psych dumps it.
fn handler(class: &str, id: i64, method: &str, arg: Option<&str>, permanent_fail_cb: Option<&str>) -> String {
    let args = match arg {
        Some(a) => format!("args:\n- {a}\n"),
        None => "args: []\n".to_string(),
    };
    let pfc = permanent_fail_cb.map(|c| format!(":{c}")).unwrap_or_default();
    format!(
        "--- !ruby/struct:Delayed::PerformableMethod\nobject: !ruby/ActiveRecord:{class} {id}\nmethod: :{method}\n{args}kwargs: {{}}\nfail_cb: \npermanent_fail_cb: {pfc}\nsender: \nsender_is_object: true\nsender_is_class: true\n"
    )
}

#[allow(clippy::too_many_arguments)]
async fn insert_job(
    pool: &PgPool,
    handler: &str,
    tag: &str,
    priority: i32,
    run_at: NaiveDateTime,
    strand: Option<&str>,
    singleton: Option<&str>,
    use_earliest: bool,
    shard_id: Option<i64>,
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    let conflict = if singleton.is_some() && use_earliest {
        " ON CONFLICT (singleton) WHERE singleton IS NOT NULL AND locked_by IS NULL \
         DO UPDATE SET run_at = EXCLUDED.run_at WHERE EXCLUDED.run_at < delayed_jobs.run_at"
    } else if singleton.is_some() {
        " ON CONFLICT (singleton) WHERE singleton IS NOT NULL AND locked_by IS NULL DO NOTHING"
    } else {
        ""
    };
    let mut tx = crate::shards::job_transaction(pool).await?;
    sqlx::query(&format!(
        "INSERT INTO delayed_jobs
           (priority, handler, queue, run_at, created_at, updated_at, tag, max_attempts, strand, singleton, max_concurrent, shard_id)
         VALUES ($1, $2, 'canvas_queue', $3, $4, $4, $5, 1, $6, $7, 1, $8){conflict}"
    ))
    .bind(priority)
    .bind(handler)
    .bind(run_at)
    .bind(now)
    .bind(tag)
    .bind(strand)
    .bind(singleton)
    .bind(shard_id)
    .execute(&mut *tx)
    .await?;
    tx.commit().await
}

fn localize_ruby_ids(entries: &mut [(R, R)], login: i64, target: i64) -> Result<(), sqlx::Error> {
    for (k, v) in entries.iter_mut() {
        let name = match k {
            R::Str(s) | R::Symbol(s) => s.as_str(),
            _ => "",
        };
        match v {
            R::Int(n)
                if (name == "id" || name.ends_with("_id"))
                    && !matches!(name, "turnitin_id" | "shard_id" | "delayed_jobs_shard_id" | "media_comment_id" | "media_object_id" | "lti_user_id" | "anonymous_id") =>
            {
                *n = crate::shards::relative_to(*n, login, target)?;
            }
            R::Hash(inner) => localize_ruby_ids(inner, login, target)?,
            _ => {}
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    #[test]
    fn handler_like_psych() {
        assert_eq!(
            super::handler("Course", 7, "clear_todo_list_cache", Some(":admins"), None),
            "--- !ruby/struct:Delayed::PerformableMethod\nobject: !ruby/ActiveRecord:Course 7\nmethod: :clear_todo_list_cache\nargs:\n- :admins\nkwargs: {}\nfail_cb: \npermanent_fail_cb: \nsender: \nsender_is_object: true\nsender_is_class: true\n"
        );
    }
}

/// The extracted documents for one attempt are saved together. The body and
/// attachment rows use separate partial unique indexes.
pub async fn save_extracted_text(
    pool: &PgPool,
    id: i64,
    root_account_id: Option<i64>,
    submission_type: Option<&str>,
    attempt: i32,
    docs: Vec<(Option<i64>, bool, String)>,
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, id).await?;
    for (file, images, text) in docs {
        let index = if file.is_some() {
            "(submission_id,attachment_id,attempt) WHERE attachment_id IS NOT NULL"
        } else {
            "(submission_id,attempt) WHERE attachment_id IS NULL"
        };
        let sql=format!("INSERT INTO submission_texts (submission_id,attachment_id,root_account_id,text,contains_images,attempt,updated_at,created_at,submission_type)
            VALUES ($1,$2,$3,$4,$5,$6,$7,$7,$8) ON CONFLICT {index}
            DO UPDATE SET text=excluded.text,contains_images=excluded.contains_images,updated_at=excluded.updated_at,
                created_at=excluded.created_at,submission_type=excluded.submission_type,root_account_id=excluded.root_account_id");
        sqlx::query(&sql)
            .bind(scope.stored(id)?)
            .bind(scope.stored_opt(file)?)
            .bind(scope.stored_opt(root_account_id)?)
            .bind(text)
            .bind(images)
            .bind(attempt)
            .bind(now)
            .bind(submission_type)
            .execute(&mut *scope.tx)
            .await?;
    }
    scope.tx.commit().await
}

pub async fn extracted_text(pool: &PgPool, id: i64, attempt: i32) -> Result<(String, bool), sqlx::Error> {
    let rows = sqlx::query_as::<_, (Option<String>, Option<bool>)>(
        "SELECT text, contains_images FROM public.submission_texts WHERE submission_id=$1 AND attempt=$2 ORDER BY id",
    )
    .bind(id)
    .bind(attempt)
    .fetch_all(pool)
    .await?;
    let mut text = String::new();
    let mut images = false;
    for (part, has_images) in rows {
        if !text.is_empty() {
            text.push_str("\n\n");
        }
        text.push_str(part.as_deref().unwrap_or_default());
        images |= has_images.unwrap_or(false);
    }
    Ok((text, images))
}
