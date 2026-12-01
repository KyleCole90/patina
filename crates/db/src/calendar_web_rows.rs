//! Queries for the calendar web pages that redirect into `/calendar2`
//! (`AppointmentGroupsController#web_index` and `#web_show`).

use sqlx::PgPool;

/// Whether `user_id` is in `@group.appointments_participants.pluck(:user_id)`
/// or `@group.users_with_reservations_through_group`.
pub async fn has_reservation(pool: &PgPool, ag_id: i64, user_id: i64) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT EXISTS (
           SELECT 1 FROM public.calendar_events ce
           JOIN public.calendar_events a ON a.id = ce.parent_calendar_event_id
           WHERE a.context_type = 'AppointmentGroup' AND a.context_id = $1
             AND a.workflow_state <> 'deleted' AND ce.workflow_state <> 'deleted'
             AND (ce.user_id = $2 OR (ce.context_type = 'Group' AND EXISTS (
               SELECT 1 FROM public.group_memberships gm
               WHERE gm.group_id = ce.context_id AND gm.workflow_state <> 'deleted' AND gm.user_id = $2))))",
    )
    .bind(ag_id)
    .bind(user_id)
    .fetch_one(pool)
    .await
}
