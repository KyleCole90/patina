//! Calendar and group membership work that can outlive the initiating request.
use super::{Call, Clock, Env, JobError, R, dates::field, lti_download::submitted_at};
use canvas_db::accounts;
use canvas_web_core::{Ctx, api};
use chrono::Timelike;

pub(super) async fn perform(env: &Env<'_>, call: &Call) -> Result<(), JobError> {
    match (&call.receiver, call.method.as_str()) {
        (R::ActiveRecord { id, .. }, "assign_unassigned_members") => assign(env, call, *id).await,
        (R::ActiveRecord { id, .. }, "touch") => {
            sqlx::query("UPDATE attachments SET updated_at=$2 WHERE id=$1")
                .bind(id)
                .bind(env.now())
                .execute(env.pool)
                .await?;
            Ok(())
        }
        (builder, "create_or_update_events") => timetable(env, builder, &call.args).await,
        _ => Err(JobError::new("Invalid course callback")),
    }
}

fn text<'a>(row: &'a R, name: &str) -> Option<&'a str> {
    if let Some(R::Str(s)) = field(row, name) {
        Some(s)
    } else {
        None
    }
}

async fn timetable(env: &Env<'_>, builder: &R, args: &[R]) -> Result<(), JobError> {
    let Some(R::ActiveRecord { class, id: course }) = field(builder, "course") else {
        return Err(JobError::new("Expected timetable course"));
    };
    let Some(R::ActiveRecord { class: kind, id }) = field(builder, "event_context") else {
        return Err(JobError::new("Expected event context"));
    };
    let [R::Array(events)] = args else {
        return Err(JobError::new("Expected timetable events"));
    };
    let codes: Vec<_> = events
        .iter()
        .map(|e| {
            text(e, "code")
                .filter(|s| !s.trim().is_empty())
                .ok_or_else(|| JobError::new("timetable codes can't be blank"))
        })
        .collect::<Result<_, _>>()?;
    let now = env.now();
    let mut tx = env.pool.begin().await?;
    // Serialize replacements for a context before checking existing codes.
    let (name, root): (String, i64) =
        sqlx::query_as("SELECT name,root_account_id FROM courses WHERE id=$1 FOR UPDATE")
            .bind(course)
            .fetch_optional(&mut *tx)
            .await?
            .ok_or_else(|| JobError::not_found(class))?;
    let course_code = format!("course_{course}");
    let (context_code, effective, touch) = match kind.as_str() {
        "Course" if id == course => (
            course_code.clone(),
            None,
            "UPDATE courses SET updated_at=$2 WHERE id=$1",
        ),
        "CourseSection" => (
            format!("course_section_{id}"),
            Some(course_code),
            "UPDATE course_sections SET updated_at=$2 WHERE id=$1",
        ),
        _ => return Err(JobError::new("Invalid timetable context")),
    };
    sqlx::query("UPDATE calendar_events SET workflow_state='deleted',deleted_at=$4 WHERE context_type=$1 AND context_id=$2 AND workflow_state='active' AND timetable_code IS NOT NULL AND NOT (timetable_code=ANY($3))")
        .bind(kind).bind(id).bind(&codes).bind(now).execute(&mut *tx).await?;
    let mut changed = false;
    for (e, code) in events.iter().zip(codes) {
        let time = |name| {
            field(e, name)
                .and_then(submitted_at)
                .ok_or_else(|| JobError::new("Invalid timetable date"))
        };
        let start = time("start_at")?;
        let end = time("end_at")?;
        let location = text(e, "location_name");
        let title = text(e, "title").unwrap_or(&name);
        let all_day = start == end && start.hour() == 0 && start.minute() == 0;
        let day = all_day.then_some(start.date());
        let existing:Option<i64>=sqlx::query_scalar("SELECT id FROM calendar_events WHERE context_type=$1 AND context_id=$2 AND timetable_code=$3 LIMIT 1").bind(kind).bind(id).bind(code).fetch_optional(&mut *tx).await?;
        if let Some(event) = existing {
            let rows=sqlx::query("UPDATE calendar_events SET title=$2,start_at=$3,end_at=$4,location_name=COALESCE($5,location_name),workflow_state='active',updated_at=$6,all_day=$7,all_day_date=COALESCE($8,all_day_date) WHERE id=$1 AND (title,start_at,end_at,location_name,workflow_state) IS DISTINCT FROM ($2,$3,$4,COALESCE($5,location_name),'active')")
                .bind(event).bind(title).bind(start).bind(end).bind(location).bind(now).bind(all_day).bind(day).execute(&mut *tx).await?;
            changed |= rows.rows_affected() != 0;
        } else {
            sqlx::query("INSERT INTO calendar_events (context_type,context_id,timetable_code,context_code,effective_context_code,title,location_name,start_at,end_at,root_account_id,workflow_state,all_day,all_day_date,created_at,updated_at) VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,'active',$11,$12,$13,$13)")
                .bind(kind).bind(id).bind(code).bind(&context_code).bind(&effective).bind(title).bind(location).bind(start).bind(end).bind(root).bind(all_day).bind(day).bind(now).execute(&mut *tx).await?;
            changed = true;
        }
    }
    if changed {
        sqlx::query(touch)
            .bind(id)
            .bind(now)
            .execute(&mut *tx)
            .await?;
    }
    tx.commit().await?;
    Ok(())
}
async fn assign(env: &Env<'_>, call: &Call, id: i64) -> Result<(), JobError> {
    let cat = canvas_db::groups_collab_store::find_active_group_category(env.pool, id)
        .await?
        .ok_or_else(|| JobError::not_found("GroupCategory"))?;
    let actor = match call.keyword("updating_user") {
        Some(R::ActiveRecord { class, id }) if class == "User" => Some(*id),
        _ => None,
    };
    let by_section = call.keyword("by_section") == Some(&R::Bool(true));
    let root = accounts::find(env.pool, cat.root_account_id)
        .await?
        .ok_or_else(|| JobError::not_found("Account"))?;
    let service = api::Call {
        ctx: Ctx::for_service(
            super::super::app(),
            Clock::Frozen(env.now().and_utc()),
            root,
        ),
        params: Default::default(),
        enc: Default::default(),
        origin: "http://localhost".into(),
    };
    if let Err(err) =
        canvas_web_groups::routes::groups_collab::assign_queued(&service, &cat, by_section, actor)
            .await
    {
        if let Some((pid, _)) =
            canvas_db::groups_collab_store::category_current_progress(env.pool, id).await?
        {
            let mut conn = env.pool.acquire().await?;
            canvas_jobs::progress::cancel(
                &mut conn,
                pid,
                Some(&format!("Error assigning members: {}", err.0)),
                env.now(),
            )
            .await?;
        }
    }
    Ok(())
}
