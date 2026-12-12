//! `CoursesController#check_enrollment` and `#enrollment_invitation` for the
//! user's own pending invitation: Rails stores it in the session, then
//! either shows it (root setting `allow_invitation_previews`) or accepts it
//! (`Enrollment#accept!`). Logged-out invitations, `?invitation=` links to
//! someone else's enrollment, temporary users and multi-section invitations
//! go to Rails.

use canvas_db::courses_rows::{self as cdb, CourseFull, InvitationEnrollmentRow};
use canvas_db::enrollments_store as estore;
use canvas_db::page_env_store as pedb;

use crate::api::Fallback;
use crate::ctx::Ctx;
use crate::page::env_helpers::account_inherited_bool;
use crate::routes::auth::session_cookie::SessionHash;
use crate::routes::courses::settings::random_uuid;

pub(super) const PREVIEW_NOTICE: &str = "You've been invited to join this course.  You can look around, but you'll need to accept the enrollment invitation before you can participate.";

pub(super) fn accepted_notice(course: &CourseFull) -> String {
    format!("Invitation accepted!  Welcome to {}!", course.name.as_deref().unwrap_or_default())
}

pub(super) struct Pending {
    pub enrollment: InvitationEnrollmentRow,
    pub previews: bool,
}

/// `fetch_enrollment` for a logged-in user whose one enrollment in the
/// course is invited and current by date. `invitation`: the param, which
/// must name that enrollment. The session mustn't hold another invitation.
pub(super) async fn pending(
    ctx: &Ctx,
    course: &CourseFull,
    invitation: Option<&str>,
    sess: &SessionHash,
) -> Result<Option<Pending>, Fallback> {
    let pool = ctx.app.db.default_pool();
    let rows = match &ctx.login {
        Some(login) => cdb::course_user_invitation_enrollments(pool, course.id, login.user.id).await?,
        None => Vec::new(),
    };
    let pending = rows.iter().any(|r| matches!(r.workflow_state.as_str(), "invited" | "creation_pending"));
    if !pending {
        // `?invitation=` looks up an invited or rejected enrollment of anyone's
        let Some(uuid) = invitation.filter(|u| !u.is_empty()) else { return Ok(None) };
        return match cdb::course_enrollment_state_by_uuid(pool, course.id, uuid).await?.as_deref() {
            Some("invited" | "rejected") => Err(Fallback("invitation link to another enrollment")),
            _ => Ok(None),
        };
    }
    const UNPORTED: &str = "pending enrollment invitation";
    let [inv] = <[InvitationEnrollmentRow; 1]>::try_from(rows).map_err(|_| Fallback(UNPORTED))?;
    if inv.workflow_state != "invited"
        || inv.self_enrolled == Some(true)
        || inv.state.as_deref() != Some("invited")
        || inv.restricted_access != Some(false)
        || invitation.is_some_and(|u| !u.is_empty() && u != inv.uuid)
    {
        return Err(Fallback(UNPORTED));
    }
    if sess.get("accepted_enrollment_uuid").is_some()
        || sess.get_str("enrollment_uuid").is_some_and(|u| u != inv.uuid)
    {
        return Err(Fallback("invitation session state"));
    }
    let chain = pedb::account_chain_settings(pool, course.account_id).await?;
    let root = chain.iter().position(|a| a.parent_account_id.is_none()).ok_or(Fallback("root account"))?;
    let previews = account_inherited_bool(&chain[root..=root], "allow_invitation_previews", false);
    Ok(Some(Pending { enrollment: inv, previews }))
}

/// The session keys `check_enrollment` writes for a pending invitation.
pub(super) fn store_in_session(sess: &mut SessionHash, course_id: i64, inv: &InvitationEnrollmentRow) {
    sess.set_str("enrollment_uuid", &inv.uuid);
    sess.set_i64("enrollment_uuid_course_id", course_id);
    sess.set_str("permissions_key", &random_uuid());
}

/// `enrollment.accept!` (`"active"`) or `enrollment.reject!` (`"rejected"`),
/// with the writes of the enrollments API's accept and reject.
pub(super) async fn transition(ctx: &Ctx, course: &CourseFull, enrollment_id: i64, to: &str) -> Result<(), Fallback> {
    let pool = ctx.app.db.default_pool();
    let e = estore::enrollment_in_course(pool, course.id, enrollment_id).await?.ok_or(Fallback::NOT_FOUND)?;
    if estore::has_enrollment_write_side_effects(pool, course.id, e.user_id).await? {
        return Err(Fallback("invitation accept or reject with side effects"));
    }
    let now = ctx.clock.now_naive();
    let (state, start, until) = if to == "active" {
        let ecourse = estore::course_by_id(pool, course.id).await?.ok_or(Fallback::NOT_FOUND)?;
        let sec = estore::section_by_id(pool, e.course_section_id).await?.ok_or(Fallback::NOT_FOUND)?;
        let term = estore::term_by_id(pool, ecourse.root_account_id, ecourse.enrollment_term_id).await?;
        let overrides = estore::term_overrides(pool, &[ecourse.enrollment_term_id]).await?;
        crate::routes::enrollments::compute_enrollment_state(
            "active", &e.kind, e.start_at, e.end_at, &ecourse, &sec, term.as_ref(), &overrides, now,
        )
    } else {
        ("rejected".to_string(), None, None)
    };
    let mut tx = pool.begin().await?;
    estore::update_enrollment_workflow_state(&mut *tx, e.id, to, None, now).await?;
    estore::upsert_enrollment_state(&mut *tx, e.id, e.root_account_id, &state, start, until, false, now).await?;
    estore::touch_user(&mut *tx, e.user_id, now).await?;
    tx.commit().await?;
    // `accept`: `Enrollment.recompute_final_score_in_singleton` (inline outside production)
    if to == "active" && e.kind == "StudentEnrollment" {
        canvas_db::grade_calculator::recompute_final_score(pool, &[e.user_id], course.id, now, Default::default())
            .await
            .map_err(Fallback::after_write)?;
    }
    Ok(())
}
