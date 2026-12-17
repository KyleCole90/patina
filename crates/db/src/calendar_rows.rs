//! Database queries and mutations for the `calendar` route group:
//! `calendar_events`, `appointment_groups`, `appointment_group_contexts`,
//! `appointment_group_sub_contexts`, account calendars, calendar contexts,
//! user preferences (`user_preference_values` / `users.preferences`), and
//! read-only checks on `assignments` for calendar event listing.

use chrono::NaiveDateTime;
use sqlx::{FromRow, PgPool, Postgres, QueryBuilder};

/// Row from `public.calendar_events`.
#[derive(Clone, Debug, PartialEq, FromRow)]
pub struct CalendarEventRow {
    pub id: i64,
    pub title: Option<String>,
    pub description: Option<String>,
    pub location_name: Option<String>,
    pub location_address: Option<String>,
    pub start_at: Option<crate::civil_date::WideTime>,
    pub end_at: Option<crate::civil_date::WideTime>,
    pub context_id: i64,
    pub context_type: String,
    pub workflow_state: String,
    pub created_at: NaiveDateTime,
    pub updated_at: NaiveDateTime,
    pub user_id: Option<i64>,
    pub all_day: Option<bool>,
    pub all_day_date: Option<crate::civil_date::CivilDate>,
    pub deleted_at: Option<NaiveDateTime>,
    pub context_code: Option<String>,
    pub time_zone_edited: Option<String>,
    pub parent_calendar_event_id: Option<i64>,
    pub effective_context_code: Option<String>,
    pub participants_per_appointment: Option<i32>,
    pub override_participants_per_appointment: Option<bool>,
    pub comments: Option<String>,
    pub timetable_code: Option<String>,
    pub web_conference_id: Option<i64>,
    pub root_account_id: Option<i64>,
    pub important_dates: bool,
    pub rrule: Option<String>,
    pub series_uuid: Option<String>,
    pub series_head: Option<bool>,
    pub blackout_date: bool,
}

const CE_COLS: &str = "id, title, description, location_name, location_address, \
    start_at, end_at, context_id, context_type, workflow_state, created_at, updated_at, \
    user_id, all_day, all_day_date, deleted_at, context_code, time_zone_edited, \
    parent_calendar_event_id, effective_context_code, participants_per_appointment, \
    override_participants_per_appointment, comments, timetable_code, web_conference_id, \
    root_account_id, important_dates, rrule, series_uuid::text AS series_uuid, \
    series_head, blackout_date";

/// Row from `public.appointment_groups`.
#[derive(Clone, Debug, FromRow)]
pub struct AppointmentGroupRow {
    pub id: i64,
    pub title: Option<String>,
    pub description: Option<String>,
    pub location_name: Option<String>,
    pub location_address: Option<String>,
    pub context_code: Option<String>,
    pub sub_context_code: Option<String>,
    pub workflow_state: String,
    pub created_at: NaiveDateTime,
    pub updated_at: NaiveDateTime,
    pub start_at: Option<crate::civil_date::WideTime>,
    pub end_at: Option<crate::civil_date::WideTime>,
    pub participants_per_appointment: Option<i32>,
    pub max_appointments_per_participant: Option<i32>,
    pub min_appointments_per_participant: Option<i32>,
    pub participant_visibility: Option<String>,
    pub allow_observer_signup: bool,
}

const AG_COLS: &str = "id, title, description, location_name, location_address, \
    context_code, sub_context_code, workflow_state, created_at, updated_at, \
    start_at, end_at, participants_per_appointment, max_appointments_per_participant, \
    min_appointments_per_participant, participant_visibility, allow_observer_signup";

#[derive(Clone, Debug, FromRow)]
pub struct AppointmentGroupContextRow {
    pub id: i64,
    pub appointment_group_id: Option<i64>,
    pub context_code: Option<String>,
    pub context_id: Option<i64>,
    pub context_type: Option<String>,
}

#[derive(Clone, Debug, FromRow)]
pub struct AppointmentGroupSubContextRow {
    pub id: i64,
    pub appointment_group_id: Option<i64>,
    pub sub_context_id: Option<i64>,
    pub sub_context_type: Option<String>,
    pub sub_context_code: Option<String>,
}

#[derive(Clone, Debug, FromRow)]
pub struct AccountCalRow {
    pub id: i64,
    pub name: Option<String>,
    pub parent_account_id: Option<i64>,
    pub root_account_id: i64,
    pub workflow_state: String,
    pub settings: Option<String>,
    pub default_locale: Option<String>,
    pub account_calendar_visible: bool,
    pub account_calendar_subscription_type: String,
}

#[derive(Clone, Debug, FromRow)]
pub struct CourseCalRow {
    pub id: i64,
    pub name: Option<String>,
    pub account_id: i64,
    pub root_account_id: i64,
    pub workflow_state: String,
    pub start_at: Option<NaiveDateTime>,
    pub conclude_at: Option<NaiveDateTime>,
    pub restrict_enrollments_to_course_dates: Option<bool>,
    pub enrollment_term_id: i64,
    pub is_public: Option<bool>,
    pub settings: Option<String>,
    pub locale: Option<String>,
    pub time_zone: Option<String>,
    pub horizon_course: Option<bool>,
}

#[derive(Clone, Debug, FromRow)]
pub struct TermDatesRow {
    pub id: i64,
    pub start_at: Option<NaiveDateTime>,
    pub end_at: Option<NaiveDateTime>,
}

#[derive(Clone, Debug, FromRow)]
pub struct SectionCalRow {
    pub id: i64,
    pub name: String,
    pub course_id: i64,
    pub workflow_state: String,
    pub root_account_id: i64,
}

#[derive(Clone, Debug, FromRow)]
pub struct GroupCalRow {
    pub id: i64,
    pub name: Option<String>,
    pub context_id: i64,
    pub context_type: String,
    pub group_category_id: Option<i64>,
    pub workflow_state: String,
    pub root_account_id: i64,
    pub non_collaborative: bool,
}

#[derive(Clone, Debug, FromRow)]
pub struct GroupCategoryCalRow {
    pub id: i64,
    pub name: Option<String>,
    pub context_id: Option<i64>,
    pub context_type: Option<String>,
    pub deleted_at: Option<NaiveDateTime>,
}

#[derive(Clone, Debug, FromRow)]
pub struct UserCalRow {
    pub id: i64,
    pub name: Option<String>,
    pub short_name: Option<String>,
    pub sortable_name: Option<String>,
    pub workflow_state: String,
    pub preferences: Option<String>,
    pub locale: Option<String>,
    pub browser_locale: Option<String>,
    pub time_zone: Option<String>,
    pub uuid: Option<String>,
}

#[derive(Clone, Debug, FromRow)]
pub struct EnrollmentCalRow {
    pub id: i64,
    pub user_id: i64,
    pub course_id: i64,
    pub course_section_id: i64,
    #[sqlx(rename = "type")]
    pub kind: String,
    pub role_id: i64,
    pub workflow_state: String,
    pub date_state: Option<String>,
    pub limit_privileges_to_course_section: bool,
    pub temporary_enrollment_source_user_id: Option<i64>,
    pub associated_user_id: Option<i64>,
    pub root_account_id: i64,
    pub course_workflow_state: String,
}

// ============================================================================
// Environment & safety checks
// ============================================================================

/// True when Postgres has more than one shard row in `switchman_shards`.
pub async fn multiple_shards(pool: &PgPool) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar("SELECT COUNT(*) > 1 FROM public.switchman_shards")
        .fetch_one(pool)
        .await
}

/// True when any of the named broadcast notifications exists in `public.notifications`.
pub async fn has_any_notification(pool: &PgPool, names: &[&str]) -> Result<bool, sqlx::Error> {
    if names.is_empty() {
        return Ok(false);
    }
    sqlx::query_scalar(
        "SELECT EXISTS (
            SELECT 1 FROM public.notifications
            WHERE name = ANY($1)
        )",
    )
    .bind(names)
    .fetch_one(pool)
    .await
}

/// True when any calendar or appointment-group broadcast notification exists.
pub async fn has_calendar_notifications(pool: &PgPool) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT EXISTS (
            SELECT 1 FROM public.notifications
            WHERE name IN (
                'New Event Created',
                'Event Date Changed',
                'Appointment Reserved By User',
                'Appointment Canceled By User',
                'Appointment Reserved For User',
                'Appointment Deleted For User',
                'Appointment Group Published',
                'Appointment Group Updated',
                'Appointment Group Deleted',
                'Web Conference Invitation'
            )
        )",
    )
    .fetch_one(pool)
    .await
}

// ============================================================================
// Calendar Events queries & mutations
// ============================================================================

pub async fn calendar_event_by_id(
    pool: &PgPool,
    id: i64,
) -> Result<Option<CalendarEventRow>, sqlx::Error> {
    let sql = format!("SELECT {CE_COLS} FROM public.calendar_events WHERE id = $1");
    sqlx::query_as(&sql).bind(id).fetch_optional(pool).await
}

/// `WebConference#calendar_event` selects the most recently updated link.
pub async fn calendar_event_for_conference(
    pool: &PgPool,
    conference: i64,
) -> Result<Option<CalendarEventRow>, sqlx::Error> {
    let sql = format!(
        "SELECT {CE_COLS} FROM public.calendar_events \
         WHERE web_conference_id = $1 ORDER BY updated_at DESC LIMIT 1"
    );
    sqlx::query_as(&sql).bind(conference).fetch_optional(pool).await
}

pub async fn calendar_events_by_ids(
    pool: &PgPool,
    ids: &[i64],
) -> Result<Vec<CalendarEventRow>, sqlx::Error> {
    if ids.is_empty() {
        return Ok(vec![]);
    }
    let sql = format!("SELECT {CE_COLS} FROM public.calendar_events WHERE id = ANY($1) ORDER BY id");
    sqlx::query_as(&sql).bind(ids).fetch_all(pool).await
}

pub async fn calendar_events_by_parent_ids(
    pool: &PgPool,
    parent_ids: &[i64],
) -> Result<Vec<CalendarEventRow>, sqlx::Error> {
    if parent_ids.is_empty() {
        return Ok(vec![]);
    }
    let sql = format!(
        "SELECT {CE_COLS} FROM public.calendar_events \
         WHERE parent_calendar_event_id = ANY($1) AND workflow_state <> 'deleted' \
         ORDER BY id"
    );
    sqlx::query_as(&sql).bind(parent_ids).fetch_all(pool).await
}

pub async fn calendar_events_in_series(
    pool: &PgPool,
    series_uuid: &str,
    for_update: bool,
    from_start_at: Option<crate::civil_date::WideTime>,
) -> Result<Vec<CalendarEventRow>, sqlx::Error> {
    let mut qb: QueryBuilder<Postgres> = QueryBuilder::new(format!(
        "SELECT {CE_COLS} FROM public.calendar_events WHERE series_uuid = "
    ));
    qb.push_bind(series_uuid).push("::uuid");
    if for_update {
        qb.push(" AND workflow_state NOT IN ('deleted', 'locked')");
    } else {
        qb.push(" AND workflow_state <> 'deleted'");
    }
    if let Some(start) = from_start_at {
        qb.push(" AND start_at >= ").push_bind(start);
    }
    qb.push(" ORDER BY id ASC");
    qb.build_query_as().fetch_all(pool).await
}

/// Date filter for `CalendarEvent` scopes.
#[derive(Clone, Copy, Debug)]
pub enum DateFilter {
    All,
    Undated,
    Between(NaiveDateTime, NaiveDateTime),
}

/// Filter options for `CalendarEvent.active` index queries.
pub struct CalendarEventQuery<'a> {
    /// When `Some(user_asset)`, uses `for_user_and_context_codes`; when `None`,
    /// uses `for_context_codes`.
    pub user_asset: Option<&'a str>,
    pub context_codes: &'a [String],
    pub section_codes: &'a [String],
    pub date_filter: DateFilter,
    pub important_dates: bool,
    pub blackout_date: bool,
}

/// Runs `CalendarEvent.active.order(:start_at, :id)` with context/date/flag filters.
pub async fn list_calendar_events(
    pool: &PgPool,
    q: &CalendarEventQuery<'_>,
) -> Result<Vec<CalendarEventRow>, sqlx::Error> {
    let mut qb: QueryBuilder<Postgres> = QueryBuilder::new(format!(
        "SELECT {CE_COLS} FROM public.calendar_events WHERE workflow_state <> 'deleted'"
    ));

    if let Some(user_asset) = q.user_asset {
        // CalendarEvent.for_user_and_context_codes(user, codes, section_codes)
        let mut group_codes: Vec<&str> = Vec::new();
        let mut non_group_codes: Vec<&str> = Vec::new();
        for c in q.context_codes {
            if is_ag_code(c) {
                group_codes.push(c.as_str());
            } else {
                non_group_codes.push(c.as_str());
            }
        }
        if group_codes.is_empty() && non_group_codes.is_empty() {
            return Ok(vec![]);
        }
        let mut eff_codes: Vec<String> = Vec::with_capacity(1 + q.section_codes.len());
        eff_codes.push(user_asset.to_string());
        for s in q.section_codes {
            if !eff_codes.contains(s) {
                eff_codes.push(s.clone());
            }
        }
        let mut all_codes: Vec<String> = q.context_codes.to_vec();
        for c in &eff_codes {
            if !all_codes.contains(c) {
                all_codes.push(c.clone());
            }
        }
        qb.push(" AND context_code = ANY(").push_bind(all_codes).push(")");
        qb.push(" AND (");
        let mut need_or = false;
        if !non_group_codes.is_empty() {
            let non_group: Vec<String> = non_group_codes.iter().map(|s| (*s).to_string()).collect();
            qb.push("(context_code = ANY(")
                .push_bind(non_group)
                .push(") AND effective_context_code IS NULL)");
            need_or = true;
        }
        if !group_codes.is_empty() {
            if need_or {
                qb.push(" OR ");
            }
            let groups: Vec<String> = group_codes.iter().map(|s| (*s).to_string()).collect();
            qb.push("(context_code = ANY(").push_bind(groups).push("))");
            need_or = true;
        }
        if !non_group_codes.is_empty() {
            if need_or {
                qb.push(" OR ");
            }
            qb.push("(context_code = ANY(")
                .push_bind(eff_codes)
                .push(") AND (");
            for (i, code) in non_group_codes.iter().enumerate() {
                if i > 0 {
                    qb.push(" OR ");
                }
                // Matches Canvas `wildcard("calendar_events.effective_context_code", code, delimiter: ",")`
                // Exact comma-delimited token match (case-insensitive via ILIKE or exact string match).
                qb.push("effective_context_code = ")
                    .push_bind((*code).to_string())
                    .push(" OR effective_context_code LIKE ")
                    .push_bind(format!("{code},%"))
                    .push(" OR effective_context_code LIKE ")
                    .push_bind(format!("%,{code}"))
                    .push(" OR effective_context_code LIKE ")
                    .push_bind(format!("%,{code},%"));
            }
            qb.push("))");
        }
        qb.push(")");
    } else {
        if q.context_codes.is_empty() {
            return Ok(vec![]);
        }
        qb.push(" AND context_code = ANY(")
            .push_bind(q.context_codes.to_vec())
            .push(")");
    }

    match q.date_filter {
        DateFilter::All => {}
        DateFilter::Undated => {
            qb.push(" AND start_at IS NULL AND end_at IS NULL");
        }
        DateFilter::Between(start, end) => {
            qb.push(" AND start_at <= ")
                .push_bind(end)
                .push(" AND end_at >= ")
                .push_bind(start);
        }
    }
    if q.important_dates {
        qb.push(" AND important_dates = true");
    }
    if q.blackout_date {
        qb.push(" AND blackout_date = true");
    }
    qb.push(" ORDER BY start_at ASC, id ASC");
    qb.build_query_as().fetch_all(pool).await
}

fn is_ag_code(code: &str) -> bool {
    code.strip_prefix("appointment_group_")
        .is_some_and(|rest| !rest.is_empty() && rest.bytes().all(|b| b.is_ascii_digit()))
}

/// `CalendarEvent#child_event_participants_scope.order(:id)` -> user IDs.
pub async fn calendar_event_participant_ids(
    pool: &PgPool,
    parent_event_id: i64,
) -> Result<Vec<i64>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT id FROM public.users
         WHERE id IN (
             SELECT user_id FROM public.calendar_events
             WHERE parent_calendar_event_id = $1
               AND workflow_state <> 'deleted'
               AND user_id IS NOT NULL
             UNION
             SELECT context_id FROM public.calendar_events
             WHERE parent_calendar_event_id = $1
               AND workflow_state <> 'deleted'
               AND user_id IS NULL
               AND context_type = 'User'
         )
         ORDER BY id ASC",
    )
    .bind(parent_event_id)
    .fetch_all(pool)
    .await
}

/// Parameters for inserting a new row into `public.calendar_events`.
pub struct NewCalendarEvent<'a> {
    pub title: Option<&'a str>,
    pub description: Option<&'a str>,
    pub location_name: Option<&'a str>,
    pub location_address: Option<&'a str>,
    pub start_at: Option<crate::civil_date::WideTime>,
    pub end_at: Option<crate::civil_date::WideTime>,
    pub context_id: i64,
    pub context_type: &'a str,
    pub workflow_state: &'a str,
    pub user_id: Option<i64>,
    pub all_day: Option<bool>,
    pub all_day_date: Option<crate::civil_date::CivilDate>,
    pub context_code: &'a str,
    pub time_zone_edited: Option<&'a str>,
    pub parent_calendar_event_id: Option<i64>,
    pub effective_context_code: Option<&'a str>,
    pub participants_per_appointment: Option<i32>,
    pub override_participants_per_appointment: Option<bool>,
    pub comments: Option<&'a str>,
    pub root_account_id: Option<i64>,
    pub important_dates: bool,
    pub rrule: Option<&'a str>,
    pub series_uuid: Option<&'a str>,
    pub series_head: Option<bool>,
    pub blackout_date: bool,
    pub now: NaiveDateTime,
}

pub async fn insert_calendar_event(
    pool: &PgPool,
    e: &NewCalendarEvent<'_>,
) -> Result<CalendarEventRow, sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, e.context_id).await?;
    let mut __res: CalendarEventRow = {
    let sql = format!(
        "INSERT INTO calendar_events (
            title, description, location_name, location_address,
            start_at, end_at, context_id, context_type, workflow_state,
            created_at, updated_at, user_id, all_day, all_day_date,
            context_code, time_zone_edited, parent_calendar_event_id,
            effective_context_code, participants_per_appointment,
            override_participants_per_appointment, comments, root_account_id,
            important_dates, rrule, series_uuid, series_head, blackout_date
        ) VALUES (
            $1, $2, $3, $4,
            $5, $6, $7, $8, $9,
            $10, $10, $11, $12, $13,
            $14, $15, $16,
            $17, $18,
            $19, $20, $21,
            $22, $23, $24::uuid, $25, $26
        ) RETURNING {CE_COLS}"
    );
    sqlx::query_as(&sql)
        .bind(e.title)
        .bind(e.description)
        .bind(e.location_name)
        .bind(e.location_address)
        .bind(e.start_at)
        .bind(e.end_at)
        .bind(scope.stored(e.context_id)?)
        .bind(e.context_type)
        .bind(e.workflow_state)
        .bind(e.now)
        .bind(scope.stored_opt(e.user_id)?)
        .bind(e.all_day)
        .bind(e.all_day_date)
        .bind(e.context_code)
        .bind(e.time_zone_edited)
        .bind(scope.stored_opt(e.parent_calendar_event_id)?)
        .bind(e.effective_context_code)
        .bind(e.participants_per_appointment)
        .bind(e.override_participants_per_appointment)
        .bind(e.comments)
        .bind(scope.stored_opt(e.root_account_id)?)
        .bind(e.important_dates)
        .bind(e.rrule)
        .bind(e.series_uuid)
        .bind(e.series_head)
        .bind(e.blackout_date)
        .fetch_one(&mut *scope.tx)
        .await

    }?;
    __res.id = scope.returned(__res.id)?;
    __res.context_id = scope.returned(__res.context_id)?;
    __res.user_id = scope.returned_opt(__res.user_id)?;
    __res.parent_calendar_event_id = scope.returned_opt(__res.parent_calendar_event_id)?;
    __res.web_conference_id = scope.returned_opt(__res.web_conference_id)?;
    __res.root_account_id = scope.returned_opt(__res.root_account_id)?;
    scope.tx.commit().await?;
    Ok(__res)
}

pub async fn update_calendar_event_row(
    pool: &PgPool,
    row: &CalendarEventRow,
    now: NaiveDateTime,
) -> Result<CalendarEventRow, sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, row.id).await?;
    let mut __res: CalendarEventRow = {
    let sql = format!(
        "UPDATE calendar_events SET
            title = $2,
            description = $3,
            location_name = $4,
            location_address = $5,
            start_at = $6,
            end_at = $7,
            context_id = $8,
            context_type = $9,
            workflow_state = $10,
            updated_at = $11,
            user_id = $12,
            all_day = $13,
            all_day_date = $14,
            context_code = $15,
            time_zone_edited = $16,
            effective_context_code = $17,
            participants_per_appointment = $18,
            override_participants_per_appointment = $19,
            comments = $20,
            root_account_id = $21,
            important_dates = $22,
            rrule = $23,
            series_uuid = $24::uuid,
            series_head = $25,
            blackout_date = $26
         WHERE id = $1
         RETURNING {CE_COLS}"
    );
    sqlx::query_as(&sql)
        .bind(scope.stored(row.id)?)
        .bind(&row.title)
        .bind(&row.description)
        .bind(&row.location_name)
        .bind(&row.location_address)
        .bind(row.start_at)
        .bind(row.end_at)
        .bind(scope.stored(row.context_id)?)
        .bind(&row.context_type)
        .bind(&row.workflow_state)
        .bind(now)
        .bind(scope.stored_opt(row.user_id)?)
        .bind(row.all_day)
        .bind(row.all_day_date)
        .bind(&row.context_code)
        .bind(&row.time_zone_edited)
        .bind(&row.effective_context_code)
        .bind(row.participants_per_appointment)
        .bind(row.override_participants_per_appointment)
        .bind(&row.comments)
        .bind(scope.stored_opt(row.root_account_id)?)
        .bind(row.important_dates)
        .bind(&row.rrule)
        .bind(&row.series_uuid)
        .bind(row.series_head)
        .bind(row.blackout_date)
        .fetch_one(&mut *scope.tx)
        .await

    }?;
    __res.id = scope.returned(__res.id)?;
    __res.context_id = scope.returned(__res.context_id)?;
    __res.user_id = scope.returned_opt(__res.user_id)?;
    __res.parent_calendar_event_id = scope.returned_opt(__res.parent_calendar_event_id)?;
    __res.web_conference_id = scope.returned_opt(__res.web_conference_id)?;
    __res.root_account_id = scope.returned_opt(__res.root_account_id)?;
    scope.tx.commit().await?;
    Ok(__res)
}

pub async fn soft_delete_calendar_event(
    pool: &PgPool,
    id: i64,
    now: NaiveDateTime,
) -> Result<CalendarEventRow, sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, id).await?;
    let mut __res: CalendarEventRow = {
    let sql = format!(
        "UPDATE calendar_events
         SET workflow_state = 'deleted', deleted_at = $2, web_conference_id = NULL, updated_at = $2
         WHERE id = $1
         RETURNING {CE_COLS}"
    );
    sqlx::query_as(&sql).bind(scope.stored(id)?).bind(now).fetch_one(&mut *scope.tx).await

    }?;
    __res.id = scope.returned(__res.id)?;
    __res.context_id = scope.returned(__res.context_id)?;
    __res.user_id = scope.returned_opt(__res.user_id)?;
    __res.parent_calendar_event_id = scope.returned_opt(__res.parent_calendar_event_id)?;
    __res.web_conference_id = scope.returned_opt(__res.web_conference_id)?;
    __res.root_account_id = scope.returned_opt(__res.root_account_id)?;
    scope.tx.commit().await?;
    Ok(__res)
}

pub async fn set_calendar_event_workflow_state(
    pool: &PgPool,
    id: i64,
    state: &str,
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, id).await?;
    let __res = {
    sqlx::query(
        "UPDATE calendar_events SET workflow_state = $2, updated_at = $3 WHERE id = $1",
    )
    .bind(scope.stored(id)?)
    .bind(state)
    .bind(now)
    .execute(&mut *scope.tx)
    .await
    .map(drop)

    }?;
    scope.tx.commit().await?;
    Ok(__res)
}

pub async fn cache_child_event_ranges(
    pool: &PgPool,
    parent_id: i64,
) -> Result<(), sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, parent_id).await?;
    let __res = {
    sqlx::query(
        "UPDATE calendar_events
         SET start_at = sub.min_start, end_at = sub.max_end
         FROM (
             SELECT MIN(start_at) AS min_start, MAX(end_at) AS max_end
             FROM calendar_events
             WHERE parent_calendar_event_id = $1 AND workflow_state <> 'deleted'
         ) sub
         WHERE id = $1 AND (sub.min_start IS NOT NULL OR sub.max_end IS NOT NULL)",
    )
    .bind(scope.stored(parent_id)?)
    .execute(&mut *scope.tx)
    .await
    .map(drop)

    }?;
    scope.tx.commit().await?;
    Ok(__res)
}

pub async fn sync_child_events_from_parent(
    pool: &PgPool,
    parent: &CalendarEventRow,
) -> Result<(), sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, parent.id).await?;
    // Locked child events also sync start_at/end_at
    sqlx::query(
        "UPDATE calendar_events
         SET title = $2, description = $3, location_name = $4, location_address = $5,
             important_dates = $6, start_at = $7, end_at = $8
         WHERE parent_calendar_event_id = $1 AND workflow_state = 'locked'",
    )
    .bind(scope.stored(parent.id)?)
    .bind(&parent.title)
    .bind(&parent.description)
    .bind(&parent.location_name)
    .bind(&parent.location_address)
    .bind(parent.important_dates)
    .bind(parent.start_at)
    .bind(parent.end_at)
    .execute(&mut *scope.tx)
    .await?;

    // Unlocked child events sync cascaded attributes only
    sqlx::query(
        "UPDATE calendar_events
         SET title = $2, description = $3, location_name = $4, location_address = $5,
             important_dates = $6
         WHERE parent_calendar_event_id = $1 AND workflow_state NOT IN ('deleted', 'locked')",
    )
    .bind(scope.stored(parent.id)?)
    .bind(&parent.title)
    .bind(&parent.description)
    .bind(&parent.location_name)
    .bind(&parent.location_address)
    .bind(parent.important_dates)
    .execute(&mut *scope.tx)
    .await?;
    scope.tx.commit().await?;
    Ok(())
}

pub async fn touch_context(
    pool: &PgPool,
    context_type: &str,
    context_id: i64,
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    let table = match context_type {
        "Course" => "public.courses",
        "User" => "public.users",
        "Group" => "public.groups",
        "CourseSection" => "public.course_sections",
        "Account" => "public.accounts",
        "AppointmentGroup" => "public.appointment_groups",
        _ => return Ok(()),
    };
    let sql = format!("UPDATE {table} SET updated_at = $2 WHERE id = $1");
    sqlx::query(&sql).bind(context_id).bind(now).execute(pool).await.map(drop)
}

// ============================================================================
// Appointment Groups queries & mutations
// ============================================================================

pub async fn appointment_group_by_id(
    pool: &PgPool,
    id: i64,
) -> Result<Option<AppointmentGroupRow>, sqlx::Error> {
    let sql = format!("SELECT {AG_COLS} FROM public.appointment_groups WHERE id = $1");
    sqlx::query_as(&sql).bind(id).fetch_optional(pool).await
}

pub async fn appointment_groups_by_ids(
    pool: &PgPool,
    ids: &[i64],
) -> Result<Vec<AppointmentGroupRow>, sqlx::Error> {
    if ids.is_empty() {
        return Ok(vec![]);
    }
    let sql = format!(
        "SELECT {AG_COLS} FROM public.appointment_groups WHERE id = ANY($1) ORDER BY id ASC"
    );
    sqlx::query_as(&sql).bind(ids).fetch_all(pool).await
}

pub async fn appointment_group_contexts_for_groups(
    pool: &PgPool,
    ag_ids: &[i64],
) -> Result<Vec<AppointmentGroupContextRow>, sqlx::Error> {
    if ag_ids.is_empty() {
        return Ok(vec![]);
    }
    sqlx::query_as(
        "SELECT id, appointment_group_id, context_code, context_id, context_type
         FROM public.appointment_group_contexts
         WHERE appointment_group_id = ANY($1)
         ORDER BY id ASC",
    )
    .bind(ag_ids)
    .fetch_all(pool)
    .await
}

pub async fn appointment_group_sub_contexts_for_groups(
    pool: &PgPool,
    ag_ids: &[i64],
) -> Result<Vec<AppointmentGroupSubContextRow>, sqlx::Error> {
    if ag_ids.is_empty() {
        return Ok(vec![]);
    }
    sqlx::query_as(
        "SELECT id, appointment_group_id, sub_context_id, sub_context_type, sub_context_code
         FROM public.appointment_group_sub_contexts
         WHERE appointment_group_id = ANY($1)
         ORDER BY id ASC",
    )
    .bind(ag_ids)
    .fetch_all(pool)
    .await
}

pub async fn appointment_group_appointments(
    pool: &PgPool,
    ag_ids: &[i64],
) -> Result<Vec<CalendarEventRow>, sqlx::Error> {
    if ag_ids.is_empty() {
        return Ok(vec![]);
    }
    let sql = format!(
        "SELECT {CE_COLS} FROM public.calendar_events \
         WHERE context_type = 'AppointmentGroup' AND context_id = ANY($1) \
           AND workflow_state <> 'deleted' \
         ORDER BY start_at ASC, id ASC"
    );
    sqlx::query_as(&sql).bind(ag_ids).fetch_all(pool).await
}

/// `AppointmentGroup.reservable_by(user, restrict_to_codes)` with optional `.current`.
pub async fn reservable_appointment_group_ids(
    pool: &PgPool,
    student_primary: &[String],
    student_secondary: &[String],
    all_primary: &[String],
    all_secondary: &[String],
    include_past: bool,
    now: NaiveDateTime,
) -> Result<Vec<i64>, sqlx::Error> {
    let mut qb: QueryBuilder<Postgres> = QueryBuilder::new(
        "SELECT DISTINCT ag.id FROM public.appointment_groups ag
         JOIN public.appointment_group_contexts agc ON ag.id = agc.appointment_group_id
         LEFT JOIN public.appointment_group_sub_contexts sc ON ag.id = sc.appointment_group_id
         WHERE ag.workflow_state = 'active' AND (",
    );
    qb.push("(agc.context_code = ANY(")
        .push_bind(student_primary.to_vec())
        .push(") AND (sc.sub_context_code IS NULL OR sc.sub_context_code = ANY(")
        .push_bind(student_secondary.to_vec())
        .push("))) OR (ag.allow_observer_signup = true AND agc.context_code = ANY(")
        .push_bind(all_primary.to_vec())
        .push(") AND (sc.sub_context_code IS NULL OR sc.sub_context_code = ANY(")
        .push_bind(all_secondary.to_vec())
        .push("))))");
    if !include_past {
        qb.push(" AND ag.end_at >= ").push_bind(now);
    }
    qb.push(" ORDER BY ag.id ASC");
    qb.build_query_scalar().fetch_all(pool).await
}

/// `AppointmentGroup.manageable_by(user, restrict_to_codes)` with optional `.current_or_undated`
/// or `.intersecting(start, end)`.
pub async fn manageable_appointment_group_ids(
    pool: &PgPool,
    full_codes: &[String],
    limited_codes: &[String],
    secondary_codes: &[String],
    include_past: bool,
    now: NaiveDateTime,
    intersecting: Option<(NaiveDateTime, NaiveDateTime)>,
) -> Result<Vec<i64>, sqlx::Error> {
    let mut all_primary: Vec<String> = full_codes.to_vec();
    all_primary.extend(limited_codes.iter().cloned());
    if all_primary.is_empty() {
        return Ok(vec![]);
    }
    let mut qb: QueryBuilder<Postgres> = QueryBuilder::new(
        "SELECT DISTINCT ag.id FROM public.appointment_groups ag
         JOIN public.appointment_group_contexts agc ON ag.id = agc.appointment_group_id
         LEFT JOIN public.appointment_group_sub_contexts sc ON ag.id = sc.appointment_group_id
         WHERE ag.workflow_state <> 'deleted'
           AND agc.context_code = ANY(",
    );
    qb.push_bind(all_primary)
        .push(") AND (agc.context_code = ANY(")
        .push_bind(full_codes.to_vec())
        .push(") OR sc.sub_context_code = ANY(")
        .push_bind(secondary_codes.to_vec())
        .push("))");
    if let Some((start, end)) = intersecting {
        qb.push(" AND ag.start_at < ")
            .push_bind(end)
            .push(" AND ag.end_at > ")
            .push_bind(start);
    } else if !include_past {
        qb.push(" AND (ag.end_at >= ")
            .push_bind(now)
            .push(" OR ag.end_at IS NULL)");
    }
    qb.push(" ORDER BY ag.id ASC");
    qb.build_query_scalar().fetch_all(pool).await
}

pub async fn insert_appointment_group(
    pool: &PgPool,
    row: &AppointmentGroupRow,
    now: NaiveDateTime,
) -> Result<AppointmentGroupRow, sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, row.id).await?;
    let mut __res: AppointmentGroupRow = {
    let sql = format!(
        "INSERT INTO appointment_groups (
            title, description, location_name, location_address,
            workflow_state, created_at, updated_at, start_at, end_at,
            participants_per_appointment, max_appointments_per_participant,
            min_appointments_per_participant, participant_visibility, allow_observer_signup
        ) VALUES ($1, $2, $3, $4, $5, $6, $6, $7, $8, $9, $10, $11, $12, $13)
        RETURNING {AG_COLS}"
    );
    sqlx::query_as(&sql)
        .bind(&row.title)
        .bind(&row.description)
        .bind(&row.location_name)
        .bind(&row.location_address)
        .bind(&row.workflow_state)
        .bind(now)
        .bind(row.start_at)
        .bind(row.end_at)
        .bind(row.participants_per_appointment)
        .bind(row.max_appointments_per_participant)
        .bind(row.min_appointments_per_participant)
        .bind(&row.participant_visibility)
        .bind(row.allow_observer_signup)
        .fetch_one(&mut *scope.tx)
        .await

    }?;
    __res.id = scope.returned(__res.id)?;
    scope.tx.commit().await?;
    Ok(__res)
}

pub async fn update_appointment_group(
    pool: &PgPool,
    row: &AppointmentGroupRow,
    now: NaiveDateTime,
) -> Result<AppointmentGroupRow, sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, row.id).await?;
    let mut __res: AppointmentGroupRow = {
    let sql = format!(
        "UPDATE appointment_groups SET
            title = $2,
            description = $3,
            location_name = $4,
            location_address = $5,
            workflow_state = $6,
            updated_at = $7,
            start_at = $8,
            end_at = $9,
            participants_per_appointment = $10,
            max_appointments_per_participant = $11,
            min_appointments_per_participant = $12,
            participant_visibility = $13,
            allow_observer_signup = $14
         WHERE id = $1
         RETURNING {AG_COLS}"
    );
    sqlx::query_as(&sql)
        .bind(scope.stored(row.id)?)
        .bind(&row.title)
        .bind(&row.description)
        .bind(&row.location_name)
        .bind(&row.location_address)
        .bind(&row.workflow_state)
        .bind(now)
        .bind(row.start_at)
        .bind(row.end_at)
        .bind(row.participants_per_appointment)
        .bind(row.max_appointments_per_participant)
        .bind(row.min_appointments_per_participant)
        .bind(&row.participant_visibility)
        .bind(row.allow_observer_signup)
        .fetch_one(&mut *scope.tx)
        .await

    }?;
    __res.id = scope.returned(__res.id)?;
    scope.tx.commit().await?;
    Ok(__res)
}

pub async fn insert_appointment_group_context(
    pool: &PgPool,
    ag_id: i64,
    context_type: &str,
    context_id: i64,
    context_code: &str,
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, context_id).await?;
    let __res = {
    sqlx::query(
        "INSERT INTO appointment_group_contexts
         (appointment_group_id, context_type, context_id, context_code, created_at, updated_at)
         VALUES ($1, $2, $3, $4, $5, $5)",
    )
    .bind(scope.stored(ag_id)?)
    .bind(context_type)
    .bind(scope.stored(context_id)?)
    .bind(context_code)
    .bind(now)
    .execute(&mut *scope.tx)
    .await
    .map(drop)

    }?;
    scope.tx.commit().await?;
    Ok(__res)
}

pub async fn insert_appointment_group_sub_context(
    pool: &PgPool,
    ag_id: i64,
    sub_context_type: Option<&str>,
    sub_context_id: Option<i64>,
    sub_context_code: &str,
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, ag_id).await?;
    let __res = {
    sqlx::query(
        "INSERT INTO appointment_group_sub_contexts
         (appointment_group_id, sub_context_type, sub_context_id, sub_context_code, created_at, updated_at)
         VALUES ($1, $2, $3, $4, $5, $5)",
    )
    .bind(scope.stored(ag_id)?)
    .bind(sub_context_type)
    .bind(scope.stored_opt(sub_context_id)?)
    .bind(sub_context_code)
    .bind(now)
    .execute(&mut *scope.tx)
    .await
    .map(drop)

    }?;
    scope.tx.commit().await?;
    Ok(__res)
}

pub async fn update_appointment_group_cached_dates(
    pool: &PgPool,
    ag_id: i64,
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, ag_id).await?;
    let __res = {
    sqlx::query(
        "UPDATE appointment_groups
         SET start_at = sub.min_start, end_at = sub.max_end, updated_at = $2
         FROM (
             SELECT MIN(start_at) AS min_start, MAX(end_at) AS max_end
             FROM calendar_events
             WHERE context_type = 'AppointmentGroup' AND context_id = $1 AND workflow_state <> 'deleted'
         ) sub
         WHERE id = $1",
    )
    .bind(scope.stored(ag_id)?)
    .bind(now)
    .execute(&mut *scope.tx)
    .await
    .map(drop)

    }?;
    scope.tx.commit().await?;
    Ok(__res)
}

pub async fn sync_appointment_group_events(
    pool: &PgPool,
    ag: &AppointmentGroupRow,
    root_account_id: Option<i64>,
    effective_context_code: Option<&str>,
) -> Result<(), sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, root_account_id.unwrap_or(0)).await?;
    if let Some(ecc) = effective_context_code {
        sqlx::query(
            "UPDATE calendar_events
             SET title = $2, description = $3, location_name = $4, location_address = $5,
                 root_account_id = COALESCE($6, root_account_id),
                 effective_context_code = $7
             WHERE context_type = 'AppointmentGroup' AND context_id = $1 AND workflow_state <> 'deleted'",
        )
        .bind(scope.stored(ag.id)?)
        .bind(&ag.title)
        .bind(&ag.description)
        .bind(&ag.location_name)
        .bind(&ag.location_address)
        .bind(scope.stored_opt(root_account_id)?)
        .bind(ecc)
        .execute(&mut *scope.tx)
        .await?;
    } else {
        sqlx::query(
            "UPDATE calendar_events
             SET title = $2, description = $3, location_name = $4, location_address = $5
             WHERE context_type = 'AppointmentGroup' AND context_id = $1 AND workflow_state <> 'deleted'",
        )
        .bind(scope.stored(ag.id)?)
        .bind(&ag.title)
        .bind(&ag.description)
        .bind(&ag.location_name)
        .bind(&ag.location_address)
        .execute(&mut *scope.tx)
        .await?;
    }
    // Also sync reservation child events
    sqlx::query(
        "UPDATE calendar_events child
         SET title = $2, description = $3, location_name = $4, location_address = $5
         FROM calendar_events parent
         WHERE child.parent_calendar_event_id = parent.id
           AND parent.context_type = 'AppointmentGroup' AND parent.context_id = $1
           AND child.workflow_state IN ('active', 'locked')",
    )
    .bind(scope.stored(ag.id)?)
    .bind(&ag.title)
    .bind(&ag.description)
    .bind(&ag.location_name)
    .bind(&ag.location_address)
    .execute(&mut *scope.tx)
    .await?;
    scope.tx.commit().await?;
    Ok(())
}

// ============================================================================
// Account Calendars queries & mutations
// ============================================================================

const ACCT_COLS: &str = "id, name, parent_account_id, root_account_id, workflow_state, \
    settings, default_locale, account_calendar_visible, account_calendar_subscription_type";

pub async fn account_cal_by_id(
    pool: &PgPool,
    id: i64,
) -> Result<Option<AccountCalRow>, sqlx::Error> {
    let sql = format!("SELECT {ACCT_COLS} FROM public.accounts WHERE id = $1");
    sqlx::query_as(&sql).bind(id).fetch_optional(pool).await
}

pub async fn account_cals_by_ids(
    pool: &PgPool,
    ids: &[i64],
) -> Result<Vec<AccountCalRow>, sqlx::Error> {
    if ids.is_empty() {
        return Ok(vec![]);
    }
    let sql = format!("SELECT {ACCT_COLS} FROM public.accounts WHERE id = ANY($1) ORDER BY id ASC");
    sqlx::query_as(&sql).bind(ids).fetch_all(pool).await
}

/// `Account.sub_account_ids_recursive(parent_id)`: active descendants only (excludes `parent_id`).
pub async fn sub_account_ids_recursive(
    pool: &PgPool,
    parent_id: i64,
) -> Result<Vec<i64>, sqlx::Error> {
    sqlx::query_scalar(
        "WITH RECURSIVE t AS (
             SELECT id, parent_account_id FROM public.accounts
             WHERE workflow_state = 'active' AND parent_account_id = $1
             UNION
             SELECT a.id, a.parent_account_id FROM public.accounts a
             INNER JOIN t ON a.parent_account_id = t.id
             WHERE a.workflow_state = 'active'
         )
         SELECT id FROM t",
    )
    .bind(parent_id)
    .fetch_all(pool)
    .await
}

/// Direct `sub_accounts` (`workflow_state <> 'deleted'`) of `parent_id`.
pub async fn direct_sub_accounts(
    pool: &PgPool,
    parent_id: i64,
) -> Result<Vec<AccountCalRow>, sqlx::Error> {
    let sql = format!(
        "SELECT {ACCT_COLS} FROM public.accounts \
         WHERE parent_account_id = $1 AND workflow_state <> 'deleted' \
         ORDER BY LOWER(COALESCE(name, '')), id ASC"
    );
    sqlx::query_as(&sql).bind(parent_id).fetch_all(pool).await
}

/// Active accounts matching `ids`, optional `visible`, optional `ILIKE` search term.
pub async fn search_active_accounts(
    pool: &PgPool,
    ids: &[i64],
    visible: Option<bool>,
    search_term: Option<&str>,
) -> Result<Vec<AccountCalRow>, sqlx::Error> {
    if ids.is_empty() {
        return Ok(vec![]);
    }
    let mut qb: QueryBuilder<Postgres> = QueryBuilder::new(format!(
        "SELECT {ACCT_COLS} FROM public.accounts WHERE workflow_state = 'active' AND id = ANY("
    ));
    qb.push_bind(ids.to_vec()).push(")");
    if let Some(vis) = visible {
        qb.push(" AND account_calendar_visible = ").push_bind(vis);
    }
    if let Some(term) = search_term {
        let escaped = escape_like(term);
        qb.push(" AND LOWER(name) LIKE ")
            .push_bind(format!("%{}%", escaped.to_lowercase()))
            .push(" ESCAPE '\\'");
    }
    qb.push(" ORDER BY LOWER(COALESCE(name, '')), id ASC");
    qb.build_query_as().fetch_all(pool).await
}

fn escape_like(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '\\' | '%' | '_' => {
                out.push('\\');
                out.push(c);
            }
            _ => out.push(c),
        }
    }
    out
}

/// Counts of direct non-deleted sub-accounts per parent account id.
pub async fn sub_account_counts(
    pool: &PgPool,
    account_ids: &[i64],
) -> Result<Vec<(i64, i64)>, sqlx::Error> {
    if account_ids.is_empty() {
        return Ok(vec![]);
    }
    sqlx::query_as(
        "SELECT parent_account_id, COUNT(*)
         FROM public.accounts
         WHERE parent_account_id = ANY($1) AND workflow_state <> 'deleted'
         GROUP BY parent_account_id",
    )
    .bind(account_ids)
    .fetch_all(pool)
    .await
}

/// `User#all_account_calendars`: active accounts with `account_calendar_visible = true`
/// that the user is associated with (via `user_account_associations`) or is an active
/// `account_user` of a visible ancestor of.
pub async fn user_all_account_calendars(
    pool: &PgPool,
    user_id: i64,
) -> Result<Vec<AccountCalRow>, sqlx::Error> {
    let active_admin_vis: Vec<i64> = sqlx::query_scalar(
        "SELECT DISTINCT a.id
         FROM public.accounts a
         INNER JOIN public.account_users au ON au.account_id = a.id
         WHERE au.user_id = $1 AND au.workflow_state = 'active'
           AND a.workflow_state = 'active' AND a.account_calendar_visible = true",
    )
    .bind(user_id)
    .fetch_all(pool)
    .await?;

    let mut ids: Vec<i64> = sqlx::query_scalar(
        "SELECT DISTINCT account_id FROM public.user_account_associations WHERE user_id = $1",
    )
    .bind(user_id)
    .fetch_all(pool)
    .await?;

    for aid in active_admin_vis {
        ids.push(aid);
        let desc = sub_account_ids_recursive(pool, aid).await?;
        ids.extend(desc);
    }
    ids.sort_unstable();
    ids.dedup();
    if ids.is_empty() {
        return Ok(vec![]);
    }
    let sql = format!(
        "SELECT {ACCT_COLS} FROM public.accounts \
         WHERE id = ANY($1) AND workflow_state = 'active' AND account_calendar_visible = true \
         ORDER BY id ASC"
    );
    sqlx::query_as(&sql).bind(&ids).fetch_all(pool).await
}

/// `"accounts"."id" = 1`, `IN (1, 2)` or `1=0`: how Arel renders `where(id: list)`.
fn arel_id_in(list: &[i64]) -> String {
    match list {
        [] => "1=0".to_string(),
        [one] => format!("\"accounts\".\"id\" = {one}"),
        many => format!(
            "\"accounts\".\"id\" IN ({})",
            many.iter().map(i64::to_string).collect::<Vec<_>>().join(", ")
        ),
    }
}

/// `User#enabled_account_calendars`: `all_account_calendars` (associated
/// accounts plus the sub-accounts of calendar-visible accounts the user
/// administers) narrowed to `pref_ids` or auto-subscribed ones. The SQL is
/// the one Rails sends, with no ORDER BY, so rows come back in the same order.
pub async fn enabled_account_calendars(
    pool: &PgPool,
    user_id: i64,
    pref_ids: &[i64],
) -> Result<Vec<AccountCalRow>, sqlx::Error> {
    let admin_accounts: Vec<i64> = sqlx::query_scalar(
        "SELECT \"accounts\".\"id\" FROM \"public\".\"accounts\" WHERE (accounts.workflow_state<>'deleted') \
         AND \"accounts\".\"id\" IN (SELECT \"account_users\".\"account_id\" FROM \"public\".\"account_users\" \
         WHERE \"account_users\".\"user_id\" = $1 AND \"account_users\".\"workflow_state\" = 'active') \
         AND \"accounts\".\"account_calendar_visible\" = TRUE",
    )
    .bind(user_id)
    .fetch_all(pool)
    .await?;
    let mut ids: Vec<i64> = sqlx::query_scalar(
        "SELECT \"accounts\".\"id\" FROM \"public\".\"accounts\" INNER JOIN \"public\".\"user_account_associations\" \
         ON \"accounts\".\"id\" = \"user_account_associations\".\"account_id\" \
         WHERE \"user_account_associations\".\"user_id\" = $1",
    )
    .bind(user_id)
    .fetch_all(pool)
    .await?;
    for aid in admin_accounts {
        // `Account.sub_account_ids_recursive`: active descendants, not the account itself
        let desc: Vec<i64> = sqlx::query_scalar(
            "WITH RECURSIVE t AS ( \
               SELECT id, parent_account_id FROM public.accounts \
               WHERE workflow_state <> 'deleted' AND parent_account_id = $1 \
               UNION \
               SELECT a.id, a.parent_account_id FROM public.accounts a \
               INNER JOIN t ON a.parent_account_id = t.id WHERE a.workflow_state <> 'deleted' \
             ) SELECT id FROM t",
        )
        .bind(aid)
        .fetch_all(pool)
        .await?;
        ids.extend(desc);
    }
    let sql = format!(
        "SELECT {ACCT_COLS} FROM \"public\".\"accounts\" WHERE (accounts.workflow_state<>'deleted') AND {} \
         AND \"accounts\".\"account_calendar_visible\" = TRUE \
         AND ({} OR \"accounts\".\"account_calendar_subscription_type\" = 'auto')",
        arel_id_in(&ids),
        arel_id_in(pref_ids),
    );
    sqlx::query_as(&sql).fetch_all(pool).await
}

/// Checks `user.associated_accounts.active.where(id: account_id, account_calendar_visible: true).exists?`.
pub async fn user_has_visible_associated_account(
    pool: &PgPool,
    user_id: i64,
    account_id: i64,
) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT EXISTS (
            SELECT 1 FROM public.user_account_associations uaa
            INNER JOIN public.accounts a ON a.id = uaa.account_id
            WHERE uaa.user_id = $1 AND a.id = $2
              AND a.workflow_state = 'active' AND a.account_calendar_visible = true
        )",
    )
    .bind(user_id)
    .bind(account_id)
    .fetch_one(pool)
    .await
}

pub async fn update_account_calendar(
    pool: &PgPool,
    id: i64,
    visible: Option<bool>,
    sub_type: Option<&str>,
    now: NaiveDateTime,
) -> Result<AccountCalRow, sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, id).await?;
    let mut __res: AccountCalRow = {
    let sql = format!(
        "UPDATE accounts
         SET account_calendar_visible = COALESCE($2, account_calendar_visible),
             account_calendar_subscription_type = COALESCE($3, account_calendar_subscription_type),
             updated_at = $4
         WHERE id = $1
         RETURNING {ACCT_COLS}"
    );
    sqlx::query_as(&sql)
        .bind(scope.stored(id)?)
        .bind(visible)
        .bind(sub_type)
        .bind(now)
        .fetch_one(&mut *scope.tx)
        .await

    }?;
    __res.id = scope.returned(__res.id)?;
    __res.parent_account_id = scope.returned_opt(__res.parent_account_id)?;
    __res.root_account_id = scope.returned(__res.root_account_id)?;
    scope.tx.commit().await?;
    Ok(__res)
}

pub async fn bulk_update_account_calendars_visible(
    pool: &PgPool,
    ids: &[i64],
    visible: bool,
) -> Result<(), sqlx::Error> {
    if ids.is_empty() {
        return Ok(());
    }

    let mut scope = crate::shards::WriteScope::for_any(pool, ids).await?;
    let __res = {    sqlx::query(
        "UPDATE accounts SET account_calendar_visible = $2
         WHERE workflow_state = 'active' AND id = ANY($1)",
    )
    .bind(scope.stored_slice(ids)?)
    .bind(visible)
    .execute(&mut *scope.tx)
    .await
    .map(drop)

    }?;
    scope.tx.commit().await?;
    Ok(__res)
}

pub async fn bulk_update_account_calendars_subscription(
    pool: &PgPool,
    ids: &[i64],
    sub_type: &str,
) -> Result<(), sqlx::Error> {
    if ids.is_empty() {
        return Ok(());
    }

    let mut scope = crate::shards::WriteScope::for_any(pool, ids).await?;
    let __res = {    sqlx::query(
        "UPDATE accounts SET account_calendar_subscription_type = $2
         WHERE workflow_state = 'active' AND id = ANY($1)",
    )
    .bind(scope.stored_slice(ids)?)
    .bind(sub_type)
    .execute(&mut *scope.tx)
    .await
    .map(drop)

    }?;
    scope.tx.commit().await?;
    Ok(__res)
}

// ============================================================================
// Courses, Sections, Groups, Users, Enrollments, Preferences
// ============================================================================

const COURSE_COLS: &str = "id, name, account_id, root_account_id, workflow_state, \
    start_at, conclude_at, restrict_enrollments_to_course_dates, enrollment_term_id, \
    is_public, settings, locale, time_zone, horizon_course";

pub async fn courses_by_ids(
    pool: &PgPool,
    ids: &[i64],
) -> Result<Vec<CourseCalRow>, sqlx::Error> {
    if ids.is_empty() {
        return Ok(vec![]);
    }
    let sql = format!("SELECT {COURSE_COLS} FROM public.courses WHERE id = ANY($1) ORDER BY id ASC");
    sqlx::query_as(&sql).bind(ids).fetch_all(pool).await
}

/// Course IDs in Postgres heap order (no `ORDER BY`), matching
/// `ActiveRecord::Base.find_all_by_asset_string` -> `Course.where(id: ...).first`.
pub async fn course_ids_heap_order(
    pool: &PgPool,
    ids: &[i64],
) -> Result<Vec<i64>, sqlx::Error> {
    if ids.is_empty() {
        return Ok(vec![]);
    }
    sqlx::query_scalar("SELECT id FROM public.courses WHERE id = ANY($1)")
        .bind(ids)
        .fetch_all(pool)
        .await
}

pub async fn terms_by_ids(
    pool: &PgPool,
    ids: &[i64],
) -> Result<Vec<TermDatesRow>, sqlx::Error> {
    if ids.is_empty() {
        return Ok(vec![]);
    }
    sqlx::query_as(
        "SELECT id, start_at, end_at FROM public.enrollment_terms WHERE id = ANY($1)",
    )
    .bind(ids)
    .fetch_all(pool)
    .await
}

pub async fn sections_by_ids(
    pool: &PgPool,
    ids: &[i64],
) -> Result<Vec<SectionCalRow>, sqlx::Error> {
    if ids.is_empty() {
        return Ok(vec![]);
    }
    sqlx::query_as(
        "SELECT id, name, course_id, workflow_state, root_account_id
         FROM public.course_sections WHERE id = ANY($1) ORDER BY id ASC",
    )
    .bind(ids)
    .fetch_all(pool)
    .await
}

pub async fn active_sections_for_courses(
    pool: &PgPool,
    course_ids: &[i64],
) -> Result<Vec<SectionCalRow>, sqlx::Error> {
    let mut sections = active_sections_in_association_order(pool, course_ids).await?;
    sections.sort_unstable_by_key(|s| s.id);
    Ok(sections)
}

/// CalendarsController uses course_sections.active.pluck without an ORDER BY.
pub async fn active_sections_in_association_order(
    pool: &PgPool,
    course_ids: &[i64],
) -> Result<Vec<SectionCalRow>, sqlx::Error> {
    if course_ids.is_empty() {
        return Ok(vec![]);
    }
    sqlx::query_as(
        "SELECT id, name, course_id, workflow_state, root_account_id
         FROM public.course_sections
         WHERE course_id = ANY($1) AND workflow_state = 'active'",
    )
    .bind(course_ids)
    .fetch_all(pool)
    .await
}

/// `course.course_sections` ids, in the order of Rails' unordered
/// association query, which runs verbatim.
pub async fn course_section_ids_unordered(pool: &PgPool, course_id: i64) -> Result<Vec<i64>, sqlx::Error> {
    sqlx::query("SELECT \"course_sections\".* FROM \"public\".\"course_sections\" WHERE \"course_sections\".\"course_id\" = $1")
        .bind(course_id)
        .fetch_all(pool)
        .await?
        .iter()
        .map(|r| sqlx::Row::try_get::<i64, _>(r, "id"))
        .collect()
}

pub async fn all_sections_for_courses(
    pool: &PgPool,
    course_ids: &[i64],
) -> Result<Vec<SectionCalRow>, sqlx::Error> {
    if course_ids.is_empty() {
        return Ok(vec![]);
    }
    sqlx::query_as(
        "SELECT id, name, course_id, workflow_state, root_account_id
         FROM public.course_sections
         WHERE course_id = ANY($1)
         ORDER BY id ASC",
    )
    .bind(course_ids)
    .fetch_all(pool)
    .await
}

pub async fn groups_by_ids(
    pool: &PgPool,
    ids: &[i64],
) -> Result<Vec<GroupCalRow>, sqlx::Error> {
    if ids.is_empty() {
        return Ok(vec![]);
    }
    sqlx::query_as(
        "SELECT id, name, context_id, context_type, group_category_id, workflow_state,
                root_account_id, non_collaborative
         FROM public.groups WHERE id = ANY($1) ORDER BY id ASC",
    )
    .bind(ids)
    .fetch_all(pool)
    .await
}

pub async fn group_categories_by_ids(
    pool: &PgPool,
    ids: &[i64],
) -> Result<Vec<GroupCategoryCalRow>, sqlx::Error> {
    if ids.is_empty() {
        return Ok(vec![]);
    }
    sqlx::query_as(
        "SELECT id, name, context_id, context_type, deleted_at
         FROM public.group_categories WHERE id = ANY($1) ORDER BY id ASC",
    )
    .bind(ids)
    .fetch_all(pool)
    .await
}

pub async fn groups_in_categories(
    pool: &PgPool,
    cat_ids: &[i64],
) -> Result<Vec<GroupCalRow>, sqlx::Error> {
    if cat_ids.is_empty() {
        return Ok(vec![]);
    }
    // Match Rails' `sub_contexts.map(&:groups).flatten.uniq`: GroupCategory#groups
    // has no ORDER BY and no workflow_state scope, so send the same WHERE and
    // plan it per call (unnamed statement), as Rails does, to get its row order.
    let mut out = Vec::new();
    let mut seen = std::collections::HashSet::new();
    for &cat_id in cat_ids {
        let rows: Vec<GroupCalRow> = sqlx::query_as(
            "SELECT id, name, context_id, context_type, group_category_id, workflow_state,
                    root_account_id, non_collaborative
             FROM public.groups
             WHERE groups.group_category_id = $1",
        )
        .bind(cat_id)
        .persistent(false)
        .fetch_all(pool)
        .await?;
        for r in rows {
            if seen.insert(r.id) {
                out.push(r);
            }
        }
    }
    Ok(out)
}

pub async fn users_by_ids(
    pool: &PgPool,
    ids: &[i64],
) -> Result<Vec<UserCalRow>, sqlx::Error> {
    if ids.is_empty() {
        return Ok(vec![]);
    }
    sqlx::query_as(
        "SELECT id, name, short_name, sortable_name, workflow_state, preferences,
                locale, browser_locale, time_zone, uuid
         FROM public.users WHERE id = ANY($1) ORDER BY id ASC",
    )
    .bind(ids)
    .fetch_all(pool)
    .await
}

/// `user.current_groups` (collaborative, accepted membership, non-deleted group).
pub async fn user_current_groups(
    pool: &PgPool,
    user_id: i64,
    only_group_ids: Option<&[i64]>,
    observed_course_ids: Option<&[i64]>,
) -> Result<Vec<GroupCalRow>, sqlx::Error> {
    let mut qb: QueryBuilder<Postgres> = QueryBuilder::new(
        "SELECT g.id, g.name, g.context_id, g.context_type, g.group_category_id,
                g.workflow_state, g.root_account_id, g.non_collaborative
         FROM public.groups g
         INNER JOIN public.group_memberships gm ON gm.group_id = g.id
         WHERE gm.user_id = ",
    );
    qb.push_bind(user_id)
        .push(" AND gm.workflow_state = 'accepted' AND g.workflow_state <> 'deleted' AND g.non_collaborative = false");
    if let Some(ids) = only_group_ids {
        qb.push(" AND g.id = ANY(").push_bind(ids.to_vec()).push(")");
    }
    if let Some(cids) = observed_course_ids {
        qb.push(" AND g.context_type = 'Course' AND g.context_id = ANY(")
            .push_bind(cids.to_vec())
            .push(")");
    }
    qb.push(" ORDER BY g.id ASC");
    qb.build_query_as().fetch_all(pool).await
}

/// `user.groups` (collaborative, non-deleted membership, non-deleted group) for `appointment_context_codes`.
pub async fn user_groups_categories(
    pool: &PgPool,
    user_id: i64,
) -> Result<Vec<i64>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT g.group_category_id
         FROM public.groups g
         INNER JOIN public.group_memberships gm ON gm.group_id = g.id
         WHERE gm.user_id = $1
           AND gm.workflow_state <> 'deleted'
           AND g.workflow_state <> 'deleted'
           AND g.non_collaborative = false
           AND g.group_category_id IS NOT NULL",
    )
    .bind(user_id)
    .fetch_all(pool)
    .await
}

/// `Course.joins(enrollments: :enrollment_state).merge(Enrollment.for_user(user).current.active_by_date)`
pub async fn user_pertinent_courses(
    pool: &PgPool,
    user_id: i64,
    only_course_ids: Option<&[i64]>,
    observed_course_ids: Option<&[i64]>,
) -> Result<Vec<CourseCalRow>, sqlx::Error> {
    let mut qb: QueryBuilder<Postgres> = QueryBuilder::new(format!(
        "SELECT DISTINCT c.id, c.name, c.account_id, c.root_account_id, c.workflow_state,
                c.start_at, c.conclude_at, c.restrict_enrollments_to_course_dates,
                c.enrollment_term_id, c.is_public, c.settings, c.locale, c.time_zone, c.horizon_course
         FROM public.courses c
         INNER JOIN public.enrollments e ON e.course_id = c.id
         INNER JOIN public.enrollment_states es ON es.enrollment_id = e.id
         WHERE e.user_id = "
    ));
    qb.push_bind(user_id)
        .push(
            " AND e.workflow_state = 'active'
              AND es.state = 'active'
              AND (c.workflow_state = 'available'
                   OR (c.workflow_state IN ('created', 'claimed')
                       AND e.type IN ('TeacherEnrollment','TaEnrollment','DesignerEnrollment','StudentViewEnrollment')))",
        );
    if let Some(ids) = only_course_ids {
        qb.push(" AND c.id = ANY(").push_bind(ids.to_vec()).push(")");
    }
    if let Some(cids) = observed_course_ids {
        qb.push(" AND e.course_id = ANY(").push_bind(cids.to_vec()).push(")");
    }
    qb.push(" ORDER BY c.id ASC");
    qb.build_query_as().fetch_all(pool).await
}

/// `user.enrollments.current_and_invited` with `enrollment_states.state` and `courses.workflow_state`.
pub async fn user_currentish_enrollments(
    pool: &PgPool,
    user_id: i64,
) -> Result<Vec<EnrollmentCalRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT e.id, e.user_id, e.course_id, e.course_section_id, e.type, e.role_id,
                e.workflow_state, es.state AS date_state,
                e.limit_privileges_to_course_section,
                e.temporary_enrollment_source_user_id,
                e.associated_user_id, e.root_account_id,
                c.workflow_state AS course_workflow_state
         FROM public.enrollments e
         INNER JOIN public.courses c ON c.id = e.course_id
         LEFT JOIN public.enrollment_states es ON es.enrollment_id = e.id
         WHERE e.user_id = $1
           AND (
             (e.workflow_state = 'active' AND (
                c.workflow_state = 'available'
                OR (c.workflow_state IN ('created', 'claimed')
                    AND e.type IN ('TeacherEnrollment','TaEnrollment','DesignerEnrollment','StudentViewEnrollment'))
             ))
             OR
             (e.workflow_state = 'invited' AND (
                c.workflow_state = 'available'
                OR (c.workflow_state <> 'deleted'
                    AND e.type IN ('TeacherEnrollment','TaEnrollment','DesignerEnrollment','StudentViewEnrollment'))
             ))
           )
         ORDER BY e.id ASC",
    )
    .bind(user_id)
    .fetch_all(pool)
    .await
}

/// `user.observer_enrollments.active_or_pending.where(associated_user_id: observee_id).pluck(:course_id)`
pub async fn observed_course_ids(
    pool: &PgPool,
    observer_id: i64,
    observee_id: i64,
) -> Result<Vec<i64>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT DISTINCT course_id FROM public.enrollments
         WHERE user_id = $1
           AND type = 'ObserverEnrollment'
           AND associated_user_id = $2
           AND workflow_state NOT IN ('rejected', 'completed', 'deleted', 'inactive')",
    )
    .bind(observer_id)
    .bind(observee_id)
    .fetch_all(pool)
    .await
}

/// `user.favorite_context_ids("Course")`
pub async fn user_favorite_course_ids(
    pool: &PgPool,
    user_id: i64,
) -> Result<Vec<i64>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT context_id FROM public.favorites
         WHERE user_id = $1 AND context_type = 'Course'",
    )
    .bind(user_id)
    .fetch_all(pool)
    .await
}

/// `user.student_enrollments.active.joins(:course).select("courses.account_id")`;
/// `Enrollment.active` is every state but deleted.
pub async fn user_active_student_course_account_ids(
    pool: &PgPool,
    user_id: i64,
) -> Result<Vec<i64>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT DISTINCT c.account_id
         FROM public.enrollments e
         INNER JOIN public.courses c ON c.id = e.course_id
         WHERE e.user_id = $1
           AND e.type IN ('StudentEnrollment', 'StudentViewEnrollment')
           AND e.workflow_state <> 'deleted'",
    )
    .bind(user_id)
    .fetch_all(pool)
    .await
}

/// `UserPreferenceValue` single-row lookup (`sub_key IS NULL`).
pub async fn user_preference_value(
    pool: &PgPool,
    user_id: i64,
    key: &str,
) -> Result<Option<String>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT value FROM public.user_preference_values
         WHERE user_id = $1 AND key = $2 AND sub_key IS NULL",
    )
    .bind(user_id)
    .bind(key)
    .fetch_optional(pool)
    .await
    .map(|opt| opt.flatten())
}

/// All `user_preference_values` rows for a `use_sub_keys: true` key (e.g. `course_nicknames`).
pub async fn user_preference_sub_values(
    pool: &PgPool,
    user_id: i64,
    key: &str,
) -> Result<Vec<(String, Option<String>)>, sqlx::Error> {
    sqlx::query_as(
        "SELECT sub_key, value FROM public.user_preference_values
         WHERE user_id = $1 AND key = $2 AND sub_key IS NOT NULL",
    )
    .bind(user_id)
    .bind(key)
    .fetch_all(pool)
    .await
}

/// Upserts a `user_preference_values` row with `sub_key IS NULL`.
pub async fn upsert_user_preference_value(
    pool: &PgPool,
    user_id: i64,
    key: &str,
    yaml_value: &str,
) -> Result<(), sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, user_id).await?;
    let __res = {
    // Partial unique index `index_user_preference_values_on_key_no_sub_key` on (user_id, key) WHERE sub_key IS NULL
    sqlx::query(
        "INSERT INTO user_preference_values (user_id, key, sub_key, value)
         VALUES ($1, $2, NULL, $3)
         ON CONFLICT (user_id, key) WHERE sub_key IS NULL
         DO UPDATE SET value = EXCLUDED.value",
    )
    .bind(scope.stored(user_id)?)
    .bind(key)
    .bind(yaml_value)
    .execute(&mut *scope.tx)
    .await
    .map(drop)

    }?;
    scope.tx.commit().await?;
    Ok(__res)
}

pub async fn update_user_preferences_column(
    pool: &PgPool,
    user_id: i64,
    preferences_yaml: &str,
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, user_id).await?;
    let __res = {
    sqlx::query("UPDATE users SET preferences = $2, updated_at = $3 WHERE id = $1")
        .bind(scope.stored(user_id)?)
        .bind(preferences_yaml)
        .bind(now)
        .execute(&mut *scope.tx)
        .await
        .map(drop)

    }?;
    scope.tx.commit().await?;
    Ok(__res)
}

/// Fast read-only check on `public.assignments` to see whether any non-deleted assignment
/// (or sub_assignment) exists in the given courses. Used by `calendar_events_api#index`
/// so empty `type=assignment` / `type=sub_assignment` requests return `[]` in Rust without
/// needing `assignment_json`.
pub async fn any_active_assignments_in_courses(
    pool: &PgPool,
    course_ids: &[i64],
    sub_assignment: bool,
) -> Result<bool, sqlx::Error> {
    if course_ids.is_empty() {
        return Ok(false);
    }
    if sub_assignment {
        sqlx::query_scalar(
            "SELECT EXISTS (
                SELECT 1 FROM public.assignments
                WHERE context_type = 'Course'
                  AND context_id = ANY($1)
                  AND type = 'SubAssignment'
                  AND workflow_state <> 'deleted'
            )",
        )
        .bind(course_ids)
        .fetch_one(pool)
        .await
    } else {
        sqlx::query_scalar(
            "SELECT EXISTS (
                SELECT 1 FROM public.assignments
                WHERE context_type = 'Course'
                  AND context_id = ANY($1)
                  AND (type IS NULL OR type = 'Assignment')
                  AND workflow_state <> 'deleted'
            )",
        )
        .bind(course_ids)
        .fetch_one(pool)
        .await
    }
}

/// `Course#participating_students_by_date` (or `CourseSection#participating_students_by_date`)
/// for `AppointmentGroup#possible_participants`.
pub async fn participating_student_ids(
    pool: &PgPool,
    course_ids: &[i64],
    section_ids: Option<&[i64]>,
) -> Result<Vec<i64>, sqlx::Error> {
    if let Some(sids) = section_ids {
        if sids.is_empty() {
            return Ok(vec![]);
        }
        sqlx::query_scalar(
            "SELECT DISTINCT e.user_id
             FROM public.enrollments e
             INNER JOIN public.enrollment_states es ON es.enrollment_id = e.id
             WHERE e.course_section_id = ANY($1)
               AND e.type = 'StudentEnrollment'
               AND e.workflow_state = 'active'
               AND es.state = 'active'",
        )
        .bind(sids)
        .fetch_all(pool)
        .await
    } else {
        if course_ids.is_empty() {
            return Ok(vec![]);
        }
        sqlx::query_scalar(
            "SELECT DISTINCT e.user_id
             FROM public.enrollments e
             INNER JOIN public.enrollment_states es ON es.enrollment_id = e.id
             INNER JOIN public.courses c ON c.id = e.course_id
             WHERE e.course_id = ANY($1)
               AND c.workflow_state = 'available'
               AND e.type = 'StudentEnrollment'
               AND e.workflow_state = 'active'
               AND es.state = 'active'",
        )
        .bind(course_ids)
        .fetch_all(pool)
        .await
    }
}

/// Active assignment groups `(course_id, id, name)` for `calendars#show`.
pub async fn active_assignment_groups_for_courses(
    pool: &PgPool,
    course_ids: &[i64],
) -> Result<Vec<(i64, i64, String)>, sqlx::Error> {
    if course_ids.is_empty() {
        return Ok(vec![]);
    }
    sqlx::query_as(
        "SELECT context_id, id, COALESCE(name, '')
         FROM public.assignment_groups
         WHERE context_type = 'Course' AND context_id = ANY($1) AND workflow_state <> 'deleted'
         ORDER BY position ASC, id ASC",
    )
    .bind(course_ids)
    .fetch_all(pool)
    .await
}

/// Course IDs among `course_ids` that already have at least one `assignment_groups` row
/// (any workflow_state), matching `Course.require_assignment_groups`.
pub async fn course_ids_with_any_assignment_group(
    pool: &PgPool,
    course_ids: &[i64],
) -> Result<Vec<i64>, sqlx::Error> {
    if course_ids.is_empty() {
        return Ok(vec![]);
    }
    sqlx::query_scalar(
        "SELECT DISTINCT context_id
         FROM public.assignment_groups
         WHERE context_type = 'Course' AND context_id = ANY($1)",
    )
    .bind(course_ids)
    .fetch_all(pool)
    .await
}

/// Creates the default `"Assignments"` group for a course that has no assignment groups yet,
/// matching `Course#require_assignment_group` in English locale.
pub async fn create_default_assignment_group(
    pool: &PgPool,
    course_id: i64,
    root_account_id: i64,
    now: NaiveDateTime,
) -> Result<i64, sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, course_id).await?;
    let context_code = format!("course_{course_id}");
    let id: i64 = sqlx::query_scalar(
        "INSERT INTO assignment_groups (
           name, default_assignment_name, position, group_weight,
           context_id, context_type, context_code, root_account_id,
           workflow_state, created_at, updated_at
         ) VALUES ('Assignments', 'Assignment', 1, 0.0, $1, 'Course', $2, $3, 'available', $4, $4)
         RETURNING id",
    )
    .bind(scope.stored(course_id)?)
    .bind(&context_code)
    .bind(scope.stored(root_account_id)?)
    .bind(now)
    .fetch_one(&mut *scope.tx)
    .await?;

    sqlx::query("UPDATE courses SET updated_at = $1 WHERE id = $2")
        .bind(now)
        .bind(scope.stored(course_id)?)
        .execute(&mut *scope.tx)
        .await?;

    let __res = scope.returned(id)?;
    scope.tx.commit().await?;
    Ok(__res)
}

/// Active group categories `(course_id, id, name)` for `calendars#show`.
pub async fn active_group_categories_for_courses(
    pool: &PgPool,
    course_ids: &[i64],
) -> Result<Vec<(i64, i64, String)>, sqlx::Error> {
    if course_ids.is_empty() {
        return Ok(vec![]);
    }
    sqlx::query_as(
        "SELECT context_id, id, COALESCE(name, '')
         FROM public.group_categories
         WHERE context_type = 'Course' AND context_id = ANY($1)
           AND deleted_at IS NULL AND non_collaborative = FALSE
         ORDER BY id ASC",
    )
    .bind(course_ids)
    .fetch_all(pool)
    .await
}

/// Lightweight assignment reference returned by `list_calendar_assignments` and
/// `calendar_assignment_by_id`.
#[derive(Clone, Debug, FromRow)]
pub struct CalendarAssignmentStub {
    pub id: i64,
    pub context_id: i64,
    pub due_at: Option<crate::civil_date::WideTime>,
    pub parent_assignment_id: Option<i64>,
    pub workflow_state: String,
    pub has_sub_assignments: bool,
    pub time_zone_edited: Option<String>,
}

/// Filter options for `CalendarEventsApiController#assignment_scope`.
pub struct CalendarAssignmentQuery<'a> {
    pub view_unpublished_courses: &'a [i64],
    pub published_only_courses: &'a [i64],
    pub checkpoint_courses: &'a [i64],
    pub sub_assignment: bool,
    pub submission_types: &'a [String],
    pub exclude_submission_types: &'a [String],
    pub date_filter: DateFilter,
    pub important_dates: bool,
}

/// Lists active, non-suppressed assignments (or sub-assignments) matching
/// `CalendarEventsApiController#assignment_scope` in `ORDER BY due_at, id`.
pub async fn list_calendar_assignments(
    pool: &PgPool,
    q: &CalendarAssignmentQuery<'_>,
) -> Result<Vec<CalendarAssignmentStub>, sqlx::Error> {
    if q.view_unpublished_courses.is_empty() && q.published_only_courses.is_empty() {
        return Ok(vec![]);
    }
    let mut qb: QueryBuilder<Postgres> = QueryBuilder::new(
        "SELECT a.id, a.context_id, a.due_at, a.parent_assignment_id, a.workflow_state, \
                a.has_sub_assignments, a.time_zone_edited \
         FROM public.assignments a \
         WHERE a.context_type = 'Course' \
           AND a.workflow_state <> 'deleted' \
           AND a.suppress_assignment = FALSE",
    );
    if q.sub_assignment {
        qb.push(" AND a.type = 'SubAssignment'");
    } else {
        qb.push(" AND (a.type IS NULL OR a.type = 'Assignment')");
    }

    // Course visibility partition: view_unpublished vs published-only
    qb.push(" AND (");
    let mut need_or = false;
    if !q.view_unpublished_courses.is_empty() {
        qb.push("a.context_id = ANY(")
            .push_bind(q.view_unpublished_courses)
            .push(")");
        need_or = true;
    }
    if !q.published_only_courses.is_empty() {
        if need_or {
            qb.push(" OR ");
        }
        qb.push("(a.context_id = ANY(")
            .push_bind(q.published_only_courses)
            .push(") AND a.workflow_state = 'published')");
    }
    qb.push(")");

    if !q.sub_assignment && !q.checkpoint_courses.is_empty() {
        qb.push(" AND NOT (a.context_id = ANY(")
            .push_bind(q.checkpoint_courses)
            .push(") AND a.has_sub_assignments = TRUE)");
    }

    if !q.exclude_submission_types.is_empty() {
        qb.push(" AND (a.submission_types IS NULL OR NOT (a.submission_types = ANY(")
            .push_bind(q.exclude_submission_types)
            .push(")))");
    } else if !q.submission_types.is_empty() {
        qb.push(" AND a.submission_types = ANY(")
            .push_bind(q.submission_types)
            .push(")");
    }

    match q.date_filter {
        DateFilter::All => {}
        DateFilter::Undated => {
            qb.push(" AND a.due_at IS NULL");
        }
        DateFilter::Between(start, end) => {
            qb.push(" AND ((a.due_at >= ")
                .push_bind(start)
                .push(" AND a.due_at <= ")
                .push_bind(end)
                .push(") OR EXISTS (SELECT 1 FROM public.assignment_overrides ao \
                        WHERE ao.assignment_id = a.id \
                          AND ao.due_at_overridden = TRUE \
                          AND ao.due_at >= ")
                .push_bind(start)
                .push(" AND ao.due_at <= ")
                .push_bind(end)
                .push("))");
        }
    }

    if q.important_dates {
        qb.push(" AND a.important_dates = TRUE");
    }

    qb.push(" ORDER BY a.due_at ASC NULLS LAST, a.id ASC");
    qb.build_query_as().fetch_all(pool).await
}

/// Fetches a single assignment (or sub-assignment) stub by ID for `show` (`assignment_<id>`).
pub async fn calendar_assignment_by_id(
    pool: &PgPool,
    id: i64,
) -> Result<Option<CalendarAssignmentStub>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, context_id, due_at, parent_assignment_id, workflow_state,
                has_sub_assignments, time_zone_edited
         FROM public.assignments
         WHERE id = $1",
    )
    .bind(id)
    .fetch_optional(pool)
    .await
}

/// Active submissions `(id, assignment_id, submitted_at, submission_type)` for a user and assignments.
pub async fn user_submissions_for_assignments(
    pool: &PgPool,
    user_id: i64,
    assignment_ids: &[i64],
) -> Result<Vec<(i64, i64, Option<NaiveDateTime>, Option<String>)>, sqlx::Error> {
    if assignment_ids.is_empty() {
        return Ok(vec![]);
    }
    sqlx::query_as(
        "SELECT id, assignment_id, submitted_at, submission_type
         FROM public.submissions
         WHERE user_id = $1
           AND assignment_id = ANY($2)
           AND workflow_state <> 'deleted'",
    )
    .bind(user_id)
    .bind(assignment_ids)
    .fetch_all(pool)
    .await
}

/// Matches `DatesOverridable.precache_enrollments_for_multiple_assignments`.
/// Returns distinct `(course_id, type, associated_user_id)` rows for active enrollments.
pub async fn precache_user_course_enrollments(
    pool: &PgPool,
    user_id: i64,
    course_ids: &[i64],
) -> Result<Vec<(i64, String, Option<i64>)>, sqlx::Error> {
    if course_ids.is_empty() {
        return Ok(vec![]);
    }
    sqlx::query_as(
        "SELECT DISTINCT e.course_id, e.type, e.associated_user_id
         FROM public.enrollments e
         WHERE e.user_id = $1
           AND e.course_id = ANY($2)
           AND e.workflow_state = 'active'
           AND (
               e.associated_user_id IS NULL
               OR EXISTS (
                   SELECT 1 FROM public.enrollments e2
                   WHERE e2.type IN ('StudentEnrollment', 'StudentViewEnrollment')
                     AND e2.workflow_state NOT IN ('rejected', 'completed', 'deleted', 'inactive')
                     AND e2.user_id = e.associated_user_id
                     AND e2.course_id = e.course_id
               )
           )",
    )
    .bind(user_id)
    .bind(course_ids)
    .fetch_all(pool)
    .await
}

/// All observer enrollments `(course_id, associated_user_id)` for a user
/// (`user.observer_enrollments.pluck(:course_id, :associated_user_id)`).
pub async fn user_all_observer_enrollments(
    pool: &PgPool,
    user_id: i64,
) -> Result<Vec<(i64, Option<i64>)>, sqlx::Error> {
    sqlx::query_as(
        "SELECT course_id, associated_user_id
         FROM public.enrollments
         WHERE user_id = $1
           AND type = 'ObserverEnrollment'
           AND workflow_state <> 'deleted'",
    )
    .bind(user_id)
    .fetch_all(pool)
    .await
}

/// Updates only `rrule` and `updated_at` on a calendar event (used when shortening
/// the front half of a recurring series).
/// `updating_user=`'s `self.user ||= user`. Because `CalendarEvent` aliases
/// `user` to `context_user` (`context if context_type == "User"`), the reader
/// is nil for non-User contexts so `self.user = user` always sets `user_id`,
/// while for `User` contexts `self.user` is truthy so `user_id` is left alone.
pub async fn fill_calendar_event_user(pool: &PgPool, id: i64, user_id: impl Into<Option<i64>>) -> Result<(), sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, id).await?;
    let __res = {
    sqlx::query("UPDATE calendar_events SET user_id = $2 WHERE id = $1 AND context_type <> 'User'")
        .bind(scope.stored(id)?)
        .bind(user_id.into())
        .execute(&mut *scope.tx)
        .await
        .map(drop)

    }?;
    scope.tx.commit().await?;
    Ok(__res)
}

/// A front-half event's shortened `rrule`; `updating_user=` also fills a
/// missing `user_id`.
pub async fn update_calendar_event_rrule(
    pool: &PgPool,
    id: i64,
    rrule: &str,
    updating_user: i64,
    now: NaiveDateTime,
) -> Result<CalendarEventRow, sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, id).await?;
    let mut __res: CalendarEventRow = {
    let sql = format!(
        "UPDATE calendar_events SET rrule = $2, updated_at = $3, user_id = COALESCE(user_id, $4) WHERE id = $1 RETURNING {CE_COLS}"
    );
    sqlx::query_as(&sql)
        .bind(scope.stored(id)?)
        .bind(rrule)
        .bind(now)
        .bind(scope.stored(updating_user)?)
        .fetch_one(&mut *scope.tx)
        .await

    }?;
    __res.id = scope.returned(__res.id)?;
    __res.context_id = scope.returned(__res.context_id)?;
    __res.user_id = scope.returned_opt(__res.user_id)?;
    __res.parent_calendar_event_id = scope.returned_opt(__res.parent_calendar_event_id)?;
    __res.web_conference_id = scope.returned_opt(__res.web_conference_id)?;
    __res.root_account_id = scope.returned_opt(__res.root_account_id)?;
    scope.tx.commit().await?;
    Ok(__res)
}

/// First enrollment type per course (`context.enrollments.where(user_id:).first&.type`).
pub async fn user_first_enrollment_type_by_course(
    pool: &PgPool,
    user_id: i64,
    course_ids: &[i64],
) -> Result<Vec<(i64, String)>, sqlx::Error> {
    if course_ids.is_empty() {
        return Ok(vec![]);
    }
    sqlx::query_as(
        "SELECT DISTINCT ON (course_id) course_id, type
         FROM public.enrollments
         WHERE user_id = $1 AND course_id = ANY($2)
         ORDER BY course_id, id ASC",
    )
    .bind(user_id)
    .bind(course_ids)
    .fetch_all(pool)
    .await
}

/// `User#has_student_enrollment?` (single-shard).
pub async fn user_has_student_enrollment(pool: &PgPool, user_id: i64) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT EXISTS (
           SELECT 1 FROM public.enrollments
           WHERE user_id = $1
             AND type IN ('StudentEnrollment', 'StudentViewEnrollment')
             AND workflow_state NOT IN ('rejected', 'inactive', 'deleted')
         )",
    )
    .bind(user_id)
    .fetch_one(pool)
    .await
}

/// Whether any web-conferencing plugin is enabled in `plugin_settings`.
pub async fn any_enabled_web_conference_plugin(pool: &PgPool) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT EXISTS (
           SELECT 1 FROM public.plugin_settings
           WHERE disabled IS NOT TRUE
             AND name IN (
               'big_blue_button', 'wiziq', 'webex', 'zoom',
               'microsoft_teams', 'google_meet', 'adobe_connect', 'gotomeeting'
             )
         )",
    )
    .fetch_one(pool)
    .await
}

/// Whether a web-conferencing plugin other than BigBlueButton and Wimba is
/// enabled in `plugin_settings`.
pub async fn any_enabled_web_conference_plugin_except_bbb(pool: &PgPool) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT EXISTS (
           SELECT 1 FROM public.plugin_settings
           WHERE disabled IS NOT TRUE
             AND name IN (
               'wiziq', 'webex', 'zoom', 'microsoft_teams', 'google_meet',
               'adobe_connect', 'gotomeeting', 'dimdim'
             )
         )",
    )
    .fetch_one(pool)
    .await
}

/// Updates `courses.settings` (used by `set_course_timetable`).
pub async fn update_course_settings(
    pool: &PgPool,
    course_id: i64,
    settings_yaml: &str,
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, course_id).await?;
    let __res = {
    sqlx::query("UPDATE courses SET settings = $2, updated_at = $3 WHERE id = $1")
        .bind(scope.stored(course_id)?)
        .bind(settings_yaml)
        .bind(now)
        .execute(&mut *scope.tx)
        .await
        .map(drop)

    }?;
    scope.tx.commit().await?;
    Ok(__res)
}

/// Soft-deletes timetable calendar events for course sections not in an updated timetable.
pub async fn soft_delete_section_timetable_events(
    pool: &PgPool,
    section_ids: &[i64],
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    if section_ids.is_empty() {
        return Ok(());
    }

    let mut scope = crate::shards::WriteScope::for_any(pool, section_ids).await?;
    let __res = {    sqlx::query(
        "UPDATE calendar_events
         SET workflow_state = 'deleted', deleted_at = $2
         WHERE workflow_state IN ('active', 'locked')
           AND timetable_code IS NOT NULL
           AND context_type = 'CourseSection'
           AND context_id = ANY($1)",
    )
    .bind(scope.stored_slice(section_ids)?)
    .bind(now)
    .execute(&mut *scope.tx)
    .await
    .map(drop)

    }?;
    scope.tx.commit().await?;
    Ok(__res)
}

/// True if any active `media_object` with `media_id` in `media_ids` has a `media_tracks` row.
pub async fn any_media_tracks_for_media_ids(
    pool: &PgPool,
    media_ids: &[String],
) -> Result<bool, sqlx::Error> {
    if media_ids.is_empty() {
        return Ok(false);
    }
    let row: Option<i32> = sqlx::query_scalar(
        "SELECT 1
         FROM public.media_objects mo
         JOIN public.media_tracks mt ON mt.media_object_id = mo.id
         WHERE mo.media_id = ANY($1)
           AND mo.workflow_state <> 'deleted'
         LIMIT 1",
    )
    .bind(media_ids)
    .fetch_optional(pool)
    .await?;
    Ok(row.is_some())
}

/// `course.active_course_sections` as `set_course_timetable` reads them:
/// `(id, sis_source_id, start_at, end_at)`.
pub async fn timetable_sections(
    pool: &PgPool,
    course_id: i64,
) -> Result<Vec<(i64, Option<String>, Option<NaiveDateTime>, Option<NaiveDateTime>)>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, sis_source_id, start_at, end_at FROM public.course_sections
         WHERE course_id = $1 AND workflow_state <> 'deleted' ORDER BY id",
    )
    .bind(course_id)
    .fetch_all(pool)
    .await
}

/// `api_find(CourseSection, "<sis column>:<value>")` (or, with `course_id`,
/// `api_find(course.active_course_sections, ...)`): the lowest matching id,
/// by `sis_source_id` (`sis_section_id`) or `integration_id`
/// (`sis_integration_id`) within `root_account_id`.
pub async fn section_id_by_sis(
    pool: &PgPool,
    course_id: Option<i64>,
    integration: bool,
    value: &str,
    root_account_id: i64,
) -> Result<Option<i64>, sqlx::Error> {
    let col = if integration { "integration_id" } else { "sis_source_id" };
    let active = if course_id.is_some() { "course_id = $3 AND workflow_state <> 'deleted'" } else { "$3::bigint IS NULL" };
    sqlx::query_scalar(&format!(
        "SELECT id FROM public.course_sections WHERE {col} = $1 AND root_account_id = $2 AND {active} \
         ORDER BY id LIMIT 1"
    ))
    .bind(value)
    .bind(root_account_id)
    .bind(course_id)
    .fetch_optional(pool)
    .await
}

/// `User#account`'s pseudonym: the account of the user's first undeleted
/// pseudonym (`has_one :pseudonym`, ordered by position).
pub async fn user_pseudonym_account_id(pool: &PgPool, user_id: i64) -> Result<Option<i64>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT account_id FROM public.pseudonyms WHERE user_id = $1 AND workflow_state <> 'deleted' \
         ORDER BY position, id LIMIT 1",
    )
    .bind(user_id)
    .fetch_optional(pool)
    .await
}

/// The web conferences calendar events point at.
pub async fn web_conferences_by_ids(
    pool: &PgPool,
    ids: &[i64],
) -> Result<Vec<crate::groups_collab_store::WebConferenceRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT wc.id, wc.title, wc.conference_type, wc.conference_key, wc.context_id, wc.context_type,
                wc.user_id, wc.started_at, wc.description, wc.duration, wc.created_at, wc.updated_at,
                wc.ended_at, wc.start_at, wc.end_at, wc.type AS kind, wc.settings, wc.root_account_id
         FROM public.web_conferences wc WHERE wc.id = ANY($1) ORDER BY wc.id",
    )
    .bind(ids)
    .fetch_all(pool)
    .await
}

/// `PluginSetting.find_by_name(name)&.disabled`.
pub async fn plugin_setting_disabled(pool: &PgPool, name: &str) -> Result<Option<bool>, sqlx::Error> {
    sqlx::query_scalar("SELECT disabled FROM public.plugin_settings WHERE name = $1 ORDER BY id LIMIT 1")
        .bind(name)
        .fetch_optional(pool)
        .await
        .map(Option::flatten)
}

/// `calendar_event.web_conference = conference` (or `nil`), saved with the event.
pub async fn set_calendar_event_web_conference(
    pool: &PgPool,
    event_id: i64,
    web_conference_id: Option<i64>,
) -> Result<(), sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, web_conference_id.unwrap_or(0)).await?;
    let __res = {
    sqlx::query("UPDATE calendar_events SET web_conference_id = $2 WHERE id = $1")
        .bind(scope.stored(event_id)?)
        .bind(scope.stored_opt(web_conference_id)?)
        .execute(&mut *scope.tx)
        .await
        .map(drop)

    }?;
    scope.tx.commit().await?;
    Ok(__res)
}

/// `(@context_enrollment || @context).feed_code` for a course or group calendar:
/// the user's membership (`membership_for_user`) when there is one.
pub async fn context_feed_code(
    pool: &PgPool,
    context_type: &str,
    context_id: i64,
    user_id: i64,
) -> Result<Option<String>, sqlx::Error> {
    let (member_sql, member_kind, own_sql, own_kind) = match context_type {
        "Course" => (
            "SELECT uuid FROM public.enrollments WHERE course_id = $1 AND user_id = $2 AND workflow_state <> 'deleted' ORDER BY workflow_state, id LIMIT 1",
            "enrollment",
            "SELECT uuid FROM public.courses WHERE id = $1",
            "course",
        ),
        _ => (
            "SELECT uuid FROM public.group_memberships WHERE group_id = $1 AND user_id = $2 AND workflow_state <> 'deleted' ORDER BY id LIMIT 1",
            "group_membership",
            "SELECT uuid FROM public.groups WHERE id = $1",
            "group",
        ),
    };
    let member: Option<Option<String>> =
        sqlx::query_scalar(member_sql).bind(context_id).bind(user_id).fetch_optional(pool).await?;
    if let Some(Some(uuid)) = member {
        return Ok(Some(format!("{member_kind}_{uuid}")));
    }
    let own: Option<Option<String>> = sqlx::query_scalar(own_sql).bind(context_id).fetch_optional(pool).await?;
    Ok(own.flatten().map(|uuid| format!("{own_kind}_{uuid}")))
}
