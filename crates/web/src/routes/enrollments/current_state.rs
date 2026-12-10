//! `EnrollmentState#ensure_current_state`: a read that finds a stale
//! `enrollment_states` row recalculates and saves it first, as Rails does
//! inside `Enrollment#state_based_on_date` and `#readable_state_based_on_date`.

use canvas_db::enrollment_state_rows::{self as rows, NewState};
use canvas_db::enrollments_store as store;
use canvas_db::PgPool;
use canvas_policy::facts::Settings;
use chrono::NaiveDateTime;

use crate::api::Fallback;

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

/// `EnrollmentState#ensure_current_state`: recalculate the state and the
/// access when stale, save, and touch the user when the state changed.
// write-safety: a rerun in Rails finds the state current and saves nothing
pub(crate) async fn ensure_current(pool: &PgPool, enrollment_id: i64, now: NaiveDateTime) -> Result<Current, Fallback> {
    for _attempt in 0..3 {
        let e = rows::enrollment_with_state(pool, enrollment_id).await?.ok_or(Fallback::NOT_FOUND)?;
        if !e.has_state {
            // `create_enrollment_state` (after_create) always made one
            return Err(Fallback("enrollment without an enrollment_states row"));
        }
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
        if !needs_recalculation(&stored, now) && e.state.is_some() {
            return Ok(cur);
        }
        let (mut started, mut until) = (e.state_started_at, e.state_valid_until);
        let course = store::course_by_id(pool, e.course_id).await?.ok_or(Fallback::NOT_FOUND)?;
        let restrictable = matches!(e.kind.as_str(), "StudentEnrollment" | "ObserverEnrollment");
        let mut access_is_current = e.access_is_current == Some(true);
        let state_stale = e.state_is_current != Some(true) || e.state_valid_until.is_some_and(|until| until < now);
        let mut state_changed = false;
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
            if e.temporary_enrollment_source_user_id.is_some()
                && state == "completed"
                && course.workflow_state != "completed"
                && matches!(e.workflow_state.as_str(), "invited" | "active")
            {
                // concludes, deactivates or destroys the enrollment by its pairing
                return Err(Fallback("temporary enrollment past its end"));
            }
            state_changed = e.state.as_deref() != Some(state.as_str());
            if state_changed && restrictable {
                access_is_current = false;
            }
            cur.state = state;
            (started, until) = (s0, s1);
        }
        if !access_is_current {
            cur.restricted_access = if !restrictable {
                false
            } else if matches!(cur.state.as_str(), "pending_active" | "pending_invited" | "creation_pending") {
                restrict_view(pool, &course, "restrict_student_future_view").await?
            } else if cur.state == "completed" {
                restrict_view(pool, &course, "restrict_student_past_view").await?
            } else {
                false
            };
        }
        let new = NewState {
            state: &cur.state,
            state_started_at: started,
            state_valid_until: until,
            restricted_access: cur.restricted_access,
            access_is_current: true,
        };
        let lock_version = e.lock_version.unwrap_or(0);
        if rows::save_state(pool, enrollment_id, lock_version, &new, now).await? {
            if state_changed {
                rows::touch_user(pool, e.user_id, now).await.map_err(Fallback::after_write)?;
            }
            return Ok(cur);
        }
        // `StaleObjectError`: reload and retry
    }
    // write-safety: all 3 optimistic-lock updates matched no row, so nothing was written
    Err(Fallback("enrollment state saved by another request"))
}

/// `Course#restrict_student_future_view?` / `#restrict_student_past_view?`:
/// inherited from the account chain unless the course sets it unlocked.
async fn restrict_view(pool: &PgPool, course: &store::CourseRow, key: &str) -> Result<bool, Fallback> {
    let chain = canvas_db::courses_rows::account_chain(pool, course.account_id).await?;
    crate::routes::courses::course_inherited_bool(&Settings::parse(course.settings.as_deref()), &chain, key, false)
}
