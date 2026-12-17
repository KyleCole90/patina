//! Assignment::BulkUpdate validates the full request before saving any dates.
use super::{Call, Env, JobError, R};
use canvas_core::yaml;
use canvas_db::{
    assignment_slm, assignment_versions as av, assignments_store as store, quizzes_store as quizzes,
};
use canvas_jobs::progress;
use canvas_web_core::routes::{
    assignments::{self, grading_periods as periods},
    calendar::tz::CalTz,
    quizzes::common::date_in_closed_grading_period,
};
use canvas_web_core::time_parse::WideTime;
use chrono::NaiveDateTime;

pub(super) fn field<'a>(row: &'a R, key: &str) -> Option<&'a R> {
    let entries = match row {
        R::Hash(entries)
        | R::HashWithIndifferentAccess(entries)
        | R::Object { ivars: entries, .. } => entries,
        _ => return None,
    };
    entries
        .iter()
        .find_map(|(k, v)| matches!(k,R::Str(s)|R::Symbol(s) if s==key).then_some(v))
}
fn record(row: &R, key: &str, kind: &str) -> Result<i64, JobError> {
    match field(row, key) {
        Some(R::ActiveRecord { class, id }) if class == kind => Ok(*id),
        _ => Err(JobError::new(format!(
            "Missing {key} in assignment bulk update"
        ))),
    }
}
fn id(row: &R) -> i64 {
    match field(row, "id") {
        Some(R::Int(n)) => *n,
        Some(R::Str(s)) => s.parse().unwrap_or_default(),
        _ => 0,
    }
}
const NAMES: [&str; 3] = ["due_at", "unlock_at", "lock_at"];
type Times = [Option<WideTime>; 3];
struct Change {
    assignment: store::AssignmentWriteMeta,
    dates: Times,
    leading: Vec<&'static str>,
    overrides: Vec<(i64, Times, [bool; 3])>,
}
fn cast(v: Option<&R>, now: NaiveDateTime) -> Option<WideTime> {
    match v {
        Some(R::Str(s)) => canvas_web_core::time_parse::wide_ar_cast(&CalTz::utc(), s, now),
        _ => None,
    }
}
fn error(assignment: i64, ov: Option<i64>, message: &str) -> R {
    let k = |name: &str| R::Str(name.into());
    let mut entries = vec![(k("assignment_id"), R::Int(assignment))];
    if let Some(id) = ov {
        entries.push((k("assignment_override_id"), R::Int(id)));
    }
    let detail = R::Hash(vec![
        (k("attribute"), R::Symbol("due_at".into())),
        (k("message"), k(message)),
        (k("type"), k(message)),
    ]);
    entries.push((
        k("errors"),
        R::Hash(vec![(k("due_at"), R::Array(vec![detail]))]),
    ));
    R::Hash(entries)
}
async fn failed(
    env: &Env<'_>,
    progress: i64,
    result: R,
    completion: Option<i64>,
) -> Result<(), JobError> {
    let mut conn = env.pool.acquire().await?;
    if let Some(percent) = completion {
        sqlx::query("UPDATE public.progresses SET completion=$2 WHERE id=$1")
            .bind(progress)
            .bind(percent)
            .execute(&mut *conn)
            .await?;
    }
    progress::fire(&mut conn, progress, progress::Event::Fail, env.now()).await?;
    progress::set_results(&mut conn, progress, &yaml::encode_ruby(&result), env.now()).await?;
    Ok(())
}
fn message(s: String) -> R {
    R::Hash(vec![(R::Str("message".into()), R::Str(s))])
}

pub(super) async fn perform(env: &Env<'_>, call: &Call) -> Result<(), JobError> {
    let course = record(&call.receiver, "context", "Course")?;
    let teacher = record(&call.receiver, "current_user", "User")?;
    let [
        R::ActiveRecord {
            id: progress,
            class,
        },
        R::Array(data),
    ] = call.args.as_slice()
    else {
        return Err(JobError::new("Invalid assignment dates"));
    };
    if class != "Progress" {
        return Err(JobError::new("Expected progress"));
    }
    let pool = env.pool;
    let now = env.now();
    let scope = canvas_web_grading::routes::gradebook::grading_scope(
        super::super::app(),
        env,
        course,
        teacher,
        true,
    )
    .await?;
    let periods = if !scope.admin && quizzes::course_has_grading_periods(pool, course).await? {
        quizzes::course_grading_periods(pool, course).await?
    } else {
        Vec::new()
    };
    let closed = |d| date_in_closed_grading_period(d, &periods, now);
    let mut changes = Vec::new();
    let mut errors = Vec::new();
    for row in data {
        let Some(R::Array(all)) = field(row, "all_dates") else {
            continue;
        };
        if all.is_empty() {
            continue;
        }
        let aid = id(row);
        let Some(assignment) = store::find_active_assignment_meta(pool, course, aid).await? else {
            return failed(
                env,
                *progress,
                message(format!("invalid assignment id {aid}")),
                None,
            )
            .await;
        };
        let old = [assignment.due_at, assignment.unlock_at, assignment.lock_at];
        let mut dates = old;
        let mut leading = vec!["context_id"];
        let base = |r: &R| !matches!(field(r, "base"), None | Some(R::Nil | R::Bool(false)));
        if let Some(r) = all.iter().find(|r| base(r)) {
            for (i, key) in NAMES.iter().enumerate() {
                if let Some(v) = field(r, key) {
                    dates[i] = cast(Some(v), now);
                    leading.push(*key);
                }
            }
        }
        if dates[0] != old[0]
            && !assignment.only_visible_to_overrides
            && !matches!(
                assignment.submission_types.as_deref(),
                Some("not_graded" | "wiki_page")
            )
        {
            if closed(old[0]) {
                errors.push(error(aid, None, periods::CHANGE_DUE_AT_IN_CLOSED))
            } else if closed(dates[0]) {
                errors.push(error(aid, None, periods::CHANGE_DUE_AT_TO_CLOSED))
            }
        }
        let mut overrides = Vec::new();
        for r in all.iter().filter(|r| !base(r)) {
            let oid = id(r);
            let Some((due_at, unlock_at, lock_at, due_set, unlock_set, lock_set)) =
                sqlx::query_as::<_, (Option<WideTime>, Option<WideTime>, Option<WideTime>, bool, bool, bool)>(
                    "SELECT due_at, unlock_at, lock_at, due_at_overridden, unlock_at_overridden, lock_at_overridden
                     FROM assignment_overrides WHERE id=$1 AND assignment_id=$2",
                ).bind(oid).bind(aid).fetch_optional(pool).await?
            else {
                return failed(
                    env,
                    *progress,
                    message(format!(
                        "invalid assignment override id {oid} for assignment {aid}"
                    )),
                    None,
                )
                .await;
            };
            let flags = NAMES.map(|k| field(r, k).is_some());
            let mut values = NAMES.map(|k| cast(field(r, k), now));
            values[0] =
                assignments::api_crud::assigned_wide_date(&CalTz::utc(), values[0], due_at, true);
            values[2] =
                assignments::api_crud::assigned_wide_date(&CalTz::utc(), values[2], lock_at, true);
            if values == [due_at, unlock_at, lock_at] && flags == [due_set, unlock_set, lock_set] {
                continue;
            }
            if closed(due_at) {
                errors.push(error(
                    aid,
                    Some(oid),
                    "Cannot change the due date of an override in a closed grading period",
                ))
            } else if closed(values[0]) {
                errors.push(error(
                    aid,
                    Some(oid),
                    "Cannot change an override due date to a date within a closed grading period",
                ))
            }
            overrides.push((oid, values, flags));
        }
        if dates != old || !overrides.is_empty() {
            changes.push(Change {
                assignment,
                dates,
                leading,
                overrides,
            })
        }
    }
    if !errors.is_empty() {
        let n = changes.len().max(1) as i64;
        return failed(env, *progress, R::Array(errors), Some((n - 1) * 50 / n)).await;
    }
    let mut ids = Vec::new();
    for change in changes {
        ids.push(change.assignment.id);
        save(env, change, scope.course.root_account_id).await?;
    }
    let count = ids.len();
    if count > 0 {
        if env.local {
            let run = assignment_slm::SlmRun {
                course_id: course,
                root_account_id: scope.course.root_account_id,
                assignment_ids: &ids,
                update_grades: true,
                deprioritize_nonactive: false,
                checkpoints: scope.checkpoints,
                executing_user: Some(teacher),
                late_policy: true,
            };
            assignment_slm::recompute(pool, &run, now)
                .await
                .map_err(|e| JobError::new(format!("{e:?}")))?;
        } else {
            assignments::enqueue_slm_recompute(
                pool,
                course,
                ids,
                true,
                Some(teacher),
                "Assignment::BulkUpdate#run",
                now,
            )
            .await
            .map_err(|e| JobError::new(e.0))?;
        }
    }
    let result = yaml::encode_ruby(&R::Hash(vec![(
        R::Str("updated_count".into()),
        R::Int(count as i64),
    )]));
    let mut conn = pool.acquire().await?;
    progress::set_results(&mut conn, *progress, &result, now).await?;
    Ok(())
}
async fn save(env: &Env<'_>, change: Change, root: i64) -> Result<(), JobError> {
    let pool = env.pool;
    let now = env.now();
    let a = change.assignment;
    let [due, unlock, lock] = change.dates;
    let changed = change.dates != [a.due_at, a.unlock_at, a.lock_at];
    let (day, date) = assignments::wide_all_day(due, a.due_at, a.all_day, a.all_day_date);
    let mut version = av::max_version_number(pool, "Assignment", a.id).await?;
    let mut tx = pool.begin().await?;
    sqlx::query("UPDATE public.assignments SET due_at=$2,unlock_at=$3,lock_at=$4,all_day=$5,all_day_date=$6,updated_at=$7 WHERE id=$1")
        .bind(a.id).bind(due).bind(unlock).bind(lock).bind(day).bind(date).bind(now).execute(&mut *tx).await?;
    if changed {
        let attrs = av::load_row_attrs(&mut tx, "assignments", a.id)
            .await
            .map_err(|e| JobError::new(format!("{e:?}")))?;
        version =
            av::insert_version(&mut tx, a.id, &attrs.version_yaml(&change.leading), now).await?;
    }
    for &(id, [d, u, l], [fd, fu, fl]) in &change.overrides {
        let (day, date) = assignments::wide_all_day(d, None, false, None);
        sqlx::query(
            "UPDATE public.assignment_overrides SET due_at=$2,unlock_at=$3,lock_at=$4,
            due_at_overridden=$5,unlock_at_overridden=$6,lock_at_overridden=$7,
            all_day=$8,all_day_date=$9,assignment_version=$10,updated_at=$11 WHERE id=$1",
        )
        .bind(id)
        .bind(d.map(assignments::api_crud::wide_micros))
        .bind(u)
        .bind(l.map(assignments::api_crud::wide_micros))
        .bind(fd)
        .bind(fu)
        .bind(fl)
        .bind(day)
        .bind(date)
        .bind(version)
        .bind(now)
        .execute(&mut *tx)
        .await?;
        let mut attrs = av::load_row_attrs(&mut tx, "assignment_overrides", id)
            .await
            .map_err(|e| JobError::new(format!("{e:?}")))?;
        for (key, value) in assignments::api_crud::precise_times(&[("due_at", d), ("lock_at", l)]) {
            attrs.set(key, value)
        }
        let yaml = attrs.version_yaml(&[
            "assignment_id",
            "due_at",
            "all_day",
            "all_day_date",
            "due_at_overridden",
            "unlock_at",
            "unlock_at_overridden",
            "lock_at",
            "lock_at_overridden",
        ]);
        av::insert_typed_version(
            &mut tx,
            "AssignmentOverride",
            id,
            &yaml,
            av::OVERRIDE_KEEP,
            now,
        )
        .await?;
    }
    sqlx::query("UPDATE public.assignment_groups SET updated_at=$2 WHERE id=$1")
        .bind(a.assignment_group_id)
        .bind(now)
        .execute(&mut *tx)
        .await?;
    sqlx::query("UPDATE public.courses SET updated_at=$2 WHERE id=$1")
        .bind(a.context_id)
        .bind(now)
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    if due != a.due_at {
        store::sync_due_date_smart_alert_for_type(pool, "Assignment", a.id, root, due, now).await?;
    }
    for (id, dates, _) in change.overrides {
        store::sync_due_date_smart_alert_for_type(
            pool,
            "AssignmentOverride",
            id,
            root,
            dates[0].map(assignments::api_crud::wide_micros),
            now,
        )
        .await?;
    }
    if changed && let Some((quiz, _)) = store::find_quiz_for_assignment(pool, a.id).await? {
        store::update_quiz_dates_only(
            pool,
            quiz,
            Some(a.id),
            due,
            unlock,
            lock,
            a.only_visible_to_overrides,
            &["due_at", "unlock_at", "lock_at"],
            now,
            |attrs| attrs.in_zone("UTC", |t| t),
        )
        .await?;
    }
    if env.local {
        notify(env, a.id).await?;
    } else {
        use canvas_jobs::ruby::{self, PerformableMethod, RubyJob, RubyOptions};
        let opts = RubyOptions {
            shard_id: ruby::shard_id_from_default(canvas_db::default_shard_id(pool).await?),
            ..Default::default()
        };
        let job = RubyJob::PerformableMethod(PerformableMethod::on_record(
            "Assignment",
            a.id,
            "do_notifications!",
        ));
        let mut conn = pool.acquire().await?;
        ruby::enqueue(&mut conn, &job, &opts, now)
            .await
            .map_err(|e| JobError::new(format!("{e:?}")))?;
    }
    Ok(())
}

/// A bulk edit saves without broadcasting, then dispatches the date-change
/// policy against the preceding version after all overrides are persisted.
pub(super) async fn notify(env: &Env<'_>, id: i64) -> Result<(), JobError> {
    use canvas_web_core::notifications::{AssignmentMsg, AssignmentNote};
    let pool = env.pool;
    let a = canvas_db::submissions_grading::load_grading_assignment(pool, id)
        .await?
        .ok_or_else(|| JobError::not_found("Assignment"))?;
    let Some(row) = store::find_active_assignment_meta(pool, a.context_id, id).await? else {
        return Ok(());
    };
    if row.workflow_state != "published"
        || !quizzes::course_active_now(pool, a.context_id, env.now()).await?
    {
        return Ok(());
    }
    let Some(raw)=sqlx::query_scalar::<_,String>("SELECT yaml FROM public.versions WHERE versionable_id=$1 AND versionable_type='Assignment' ORDER BY number DESC OFFSET 1 LIMIT 1")
        .bind(id).fetch_optional(pool).await? else{return Ok(())};
    let attrs = yaml::decode(&raw).map_err(|e| JobError::new(e.to_string()))?;
    let old = canvas_web_core::routes::quizzes::common::yaml_wide_dt(attrs.get("due_at"));
    let minute = |t: WideTime| t.unix_seconds().div_euclid(60);
    if old.map(minute) == row.due_at.map(minute) {
        return Ok(());
    }
    let course = canvas_db::serializer_rows::courses(pool, &[a.context_id])
        .await?
        .pop()
        .ok_or_else(|| JobError::not_found("Course"))?;
    let note = AssignmentNote::DueDateChanged;
    if course.workflow_state != "available"
        || !assignments::api_crud::preflight_note(pool, &course, note, env.now())
            .await
            .map_err(|e| JobError::new(e.0))?
    {
        return Ok(());
    }
    let root = canvas_db::accounts::find(pool, course.root_account_id)
        .await?
        .ok_or_else(|| JobError::not_found("Account"))?;
    let call = canvas_web_core::api::Call {
        ctx: canvas_web_core::Ctx::for_service(
            super::super::app(),
            super::Clock::Frozen(env.now().and_utc()),
            root,
        ),
        origin: "http://localhost".into(),
        params: Default::default(),
        enc: Default::default(),
    };
    let msg = AssignmentMsg {
        course_id: a.context_id,
        assignment_id: id,
        title: row.title.unwrap_or_default(),
        due_at: row.due_at,
    };
    assignments::api_crud::send_note(&call, course.root_account_id, note, &msg, false)
        .await
        .map_err(|e| JobError::new(e.0))
}
