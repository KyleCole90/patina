//! `EnrollmentState#ensure_current_state`: a read that finds a stale
//! `enrollment_states` row recalculates and saves it first, as Rails does
//! inside `Enrollment#state_based_on_date` and `#readable_state_based_on_date`.

use canvas_db::enrollment_state_rows::{self as rows, NewState};
use canvas_db::enrollments_store as store;
use canvas_db::PgPool;
use canvas_policy::facts::Settings;
use chrono::NaiveDateTime;

use crate::api::Fallback;

/// `Enrollment::STATE_RANK` for both workflow and effective states.
pub(crate) fn state_rank(s: &str) -> Option<u8> {
    Some(match s {
        "active" => 0,
        "invited" | "creation_pending" => 1,
        "completed" => 2,
        "inactive" => 3,
        "rejected" => 4,
        "deleted" => 5,
        _ => return None,
    })
}

/// The stored columns a caller already read with the enrollment.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Stored<'a> {
    pub state: Option<&'a str>,
    pub restricted_access: Option<bool>,
    pub state_is_current: Option<bool>,
    pub access_is_current: Option<bool>,
    pub state_valid_until: Option<NaiveDateTime>,
}

/// A current `enrollment_states` row.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Current {
    pub state: String,
    pub restricted_access: bool,
}

impl Current {
    /// `EnrollmentState#get_effective_state`.
    pub fn effective(&self) -> &str {
        if self.restricted_access {
            "inactive"
        } else {
            match self.state.as_str() {
                "pending_invited" => "invited",
                "pending_active" => "accepted",
                s => s,
            }
        }
    }

    /// `EnrollmentState#get_display_state`.
    pub fn display(&self) -> &str {
        if matches!(self.state.as_str(), "pending_active" | "pending_invited" | "creation_pending") {
            "pending"
        } else {
            &self.state
        }
    }
}

/// `state_needs_recalculation? || !access_is_current?`.
fn needs_recalculation(s: &Stored<'_>, now: NaiveDateTime) -> bool {
    s.state_is_current != Some(true)
        || s.access_is_current != Some(true)
        || s.state_valid_until.is_some_and(|until| until < now)
}

/// `Enrollment#state_based_on_date` and the `enrollment_state` row it leaves.
pub(crate) struct BasedOnDate {
    pub effective: String,
    /// `enrollment_state.state` after any recalculation.
    pub state: Option<String>,
}

/// `Enrollment#state_based_on_date` from columns already read: the stored
/// state when current, otherwise [`ensure_current`] first.
pub(crate) async fn state_based_on_date(
    pool: &PgPool,
    enrollment_id: i64,
    workflow_state: &str,
    stored: Stored<'_>,
    now: NaiveDateTime,
) -> Result<BasedOnDate, Fallback> {
    if !matches!(workflow_state, "invited" | "active" | "completed") {
        return Ok(BasedOnDate { effective: workflow_state.to_string(), state: stored.state.map(str::to_string) });
    }
    let cur = current(pool, enrollment_id, stored, now).await?;
    Ok(BasedOnDate { effective: cur.effective().to_string(), state: Some(cur.state) })
}

/// The current row: `stored` when it needs no recalculation, otherwise
/// [`ensure_current`].
pub(crate) async fn current(
    pool: &PgPool,
    enrollment_id: i64,
    stored: Stored<'_>,
    now: NaiveDateTime,
) -> Result<Current, Fallback> {
    match stored.state {
        Some(state) if !needs_recalculation(&stored, now) => Ok(Current {
            state: state.to_string(),
            restricted_access: stored.restricted_access == Some(true),
        }),
        _ => ensure_current(pool, enrollment_id, now).await,
    }
}

/// Compute the state without saving it while a caller is still rendering.
pub(crate) async fn preview_current(pool: &PgPool, enrollment_id: i64, now: NaiveDateTime) -> Result<Current, Fallback> {
    let e = rows::enrollment_with_state(pool, enrollment_id).await?.ok_or(Fallback::NOT_FOUND)?;
    Ok(recalculate(pool, &e, now, false, false).await?.0)
}

/// `expire` runs a temporary enrollment's ending (`conclude`, `deactivate`
/// or `destroy` by its pairing) when its dates have passed; without it the
/// state is the one that ending leaves.
async fn recalculate(
    pool: &PgPool,
    e: &rows::EnrollmentWithState,
    now: NaiveDateTime,
    force: bool,
    expire: bool,
) -> Result<(Current, Option<NaiveDateTime>, Option<NaiveDateTime>), Fallback> {
    let stored = Stored {
        state: e.state.as_deref(),
        restricted_access: e.restricted_access,
        state_is_current: e.state_is_current,
        access_is_current: e.access_is_current,
        state_valid_until: e.state_valid_until,
    };
    let mut cur = Current {
        state: e.state.clone().unwrap_or_default(),
        restricted_access: e.restricted_access == Some(true),
    };
    if !force && !needs_recalculation(&stored, now) && e.state.is_some() {
        return Ok((cur, e.state_started_at, e.state_valid_until));
    }
    let (mut started, mut until) = (e.state_started_at, e.state_valid_until);
    let course = store::course_by_id(pool, e.course_id).await?.ok_or(Fallback::NOT_FOUND)?;
    let restrictable = matches!(e.kind.as_str(), "StudentEnrollment" | "ObserverEnrollment");
    let mut access_is_current = !force && e.access_is_current == Some(true);
    let mut expired = false;
    let state_stale = force || e.state.is_none() || e.state_is_current != Some(true)
        || e.state_valid_until.is_some_and(|until| until < now);
    if state_stale {
        let section = store::section_by_id(pool, e.course_section_id).await?.ok_or(Fallback::NOT_FOUND)?;
        let term = store::term_by_id(pool, course.root_account_id, course.enrollment_term_id).await?;
        let overrides = store::term_overrides(pool, &[course.enrollment_term_id]).await?;
        let (state, s0, s1) = super::compute_enrollment_state(
            &e.workflow_state,
            &e.kind,
            e.start_at,
            e.end_at,
            &course,
            &section,
            term.as_ref(),
            &overrides,
            now,
        );
        let mut state = state;
        if e.temporary_enrollment_source_user_id.is_some()
            && state == "completed"
            && course.workflow_state != "completed"
            && matches!(e.workflow_state.as_str(), "invited" | "active")
        {
            state = expire_temporary(pool, &course, e.id, expire, now).await?.to_string();
            expired = expire;
        }
        if restrictable && e.state.as_deref() != Some(state.as_str()) {
            access_is_current = false;
        }
        cur.state = state;
        (started, until) = (s0, s1);
    }
    if !access_is_current {
        // after a temporary enrollment's ending, nothing may proxy
        let answered = |f: Fallback| if expired { Fallback::after_write(f) } else { f };
        cur.restricted_access = if !restrictable {
            false
        } else if matches!(cur.state.as_str(), "pending_active" | "pending_invited" | "creation_pending") {
            restrict_view(pool, &course, "restrict_student_future_view").await.map_err(answered)?
        } else if cur.state == "completed" {
            restrict_view(pool, &course, "restrict_student_past_view").await.map_err(answered)?
        } else {
            false
        };
    }
    Ok((cur, started, until))
}

// write-safety: a rerun finds the enrollment ended and its state current
/// `calculate_state_based_on_dates` for a temporary enrollment past its
/// end: its pairing's `ending_enrollment_state` concludes, deactivates or
/// destroys it (when `expire`). Returns the state that leaves.
async fn expire_temporary(
    pool: &PgPool,
    course: &store::CourseRow,
    enrollment_id: i64,
    expire: bool,
    now: NaiveDateTime,
) -> Result<&'static str, Fallback> {
    let e = store::enrollment_in_course(pool, course.id, enrollment_id).await?.ok_or(Fallback::NOT_FOUND)?;
    let (event, state) = ending_of(pool, &e).await?;
    if expire {
        // no request zone here: a final grader's version is written in UTC
        super::callbacks::transition(pool, course, &e, event, &crate::routes::calendar::tz::CalTz::utc(), now).await?;
    }
    Ok(state)
}

/// The event and state a temporary enrollment's pairing ends it with.
async fn ending_of(pool: &PgPool, e: &store::EnrollmentRow) -> Result<(super::callbacks::Event, &'static str), Fallback> {
    use super::callbacks::Event;
    let ending = match e.temporary_enrollment_pairing_id {
        Some(id) => store::find_pairing(pool, e.root_account_id, id).await?.and_then(|p| p.ending_enrollment_state),
        None => None,
    };
    Ok(match ending.as_deref() {
        Some("completed") => (Event::Conclude, "completed"),
        Some("inactive") => (Event::Deactivate, "inactive"),
        _ => (Event::Destroy, "deleted"),
    })
}

/// [`ending_of`] for an enrollment of `course`, read before any write.
pub(crate) async fn temporary_ending(
    pool: &PgPool,
    course: &store::CourseRow,
    enrollment_id: i64,
) -> Result<(super::callbacks::Event, &'static str), Fallback> {
    let e = store::enrollment_in_course(pool, course.id, enrollment_id).await?.ok_or(Fallback::NOT_FOUND)?;
    ending_of(pool, &e).await
}

/// `EnrollmentState#ensure_current_state`: recalculate the state and the
/// access when stale, save, and touch the user when the state changed.
// write-safety: a rerun in Rails finds the state current and saves nothing
pub(crate) async fn ensure_current(pool: &PgPool, enrollment_id: i64, now: NaiveDateTime) -> Result<Current, Fallback> {
    let mut e = rows::enrollment_with_state(pool, enrollment_id).await?.ok_or(Fallback::NOT_FOUND)?;
    for attempt in 0..5 {
        let (cur, started, until) = recalculate(pool, &e, now, attempt > 0, true).await?;
        if e.workflow_state != "deleted" && matches!(cur.state.as_str(), "completed" | "inactive" | "deleted") {
            // a temporary enrollment's ending saved the enrollment (and its
            // state row) inside this recalculation; save over that
            let fresh = rows::enrollment_with_state(pool, enrollment_id).await.map_err(Fallback::after_write)?;
            if let Some(fresh) = fresh.filter(|f| f.workflow_state != e.workflow_state) {
                e = fresh;
            }
        }
        let state_changed = e.state.as_deref() != Some(cur.state.as_str());
        let new = NewState {
            state: &cur.state,
            state_started_at: started,
            state_valid_until: until,
            restricted_access: cur.restricted_access,
            access_is_current: true,
        };
        // Rails calls save! only when the forced recalculation changed something.
        if e.state.as_deref() == Some(new.state)
            && e.state_is_current == Some(true)
            && e.state_started_at == new.state_started_at
            && e.state_valid_until == new.state_valid_until
            && e.access_is_current == Some(true)
            && e.restricted_access == Some(new.restricted_access)
        {
            return Ok(cur);
        }
        let saved = if e.has_state {
            rows::save_state(pool, enrollment_id, e.lock_version.unwrap_or(0), &new, now).await?
        } else {
            rows::create_state(pool, enrollment_id, &new, now).await?
        };
        if saved {
            if state_changed {
                rows::touch_user(pool, e.user_id, now).await.map_err(Fallback::after_write)?;
            }
            return Ok(cur);
        }
        // `StaleObjectError`: reload after each conflict, even the last.
        e = rows::enrollment_with_state(pool, enrollment_id)
            .await
            .map_err(Fallback::after_write)?
            .ok_or(Fallback::after_write(Fallback::NOT_FOUND))?;
    }
    Ok(Current { state: e.state.unwrap_or_default(), restricted_access: e.restricted_access == Some(true) })
}

/// `Course#restrict_student_future_view?` / `#restrict_student_past_view?`:
/// inherited from the account chain unless the course sets it unlocked.
async fn restrict_view(pool: &PgPool, course: &store::CourseRow, key: &str) -> Result<bool, Fallback> {
    let chain = canvas_db::courses_rows::account_chain(pool, course.account_id).await?;
    crate::routes::courses::course_inherited_bool(&Settings::parse(course.settings.as_deref()), &chain, key, false)
}
