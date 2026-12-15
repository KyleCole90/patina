//! CoursesController#fetch_enrollment and the invitation transitions shared
//! by course show and the explicit accept/reject action.

use canvas_db::courses_rows::{self as cdb, CourseFull, InvitationEnrollmentRow};
use canvas_db::enrollments_store as estore;
use canvas_db::page_env_store as pedb;

use crate::api::Fallback;
use crate::ctx::Ctx;
use crate::page::env_helpers::account_inherited_bool;
use crate::routes::auth::session_cookie::SessionHash;
use crate::routes::courses::settings::random_uuid;

pub(super) fn preview_notice(locale: &str) -> String {
    crate::i18n::t(
        locale,
        "courses.notices.preview_course",
        "You've been invited to join this course.  You can look around, but you'll need to accept the enrollment invitation before you can participate.",
        &[],
    )
}

pub(super) fn accepted_notice(locale: &str, course: &CourseFull) -> String {
    crate::i18n::t(
        locale,
        "courses.notices.invitation_accepted",
        "Invitation accepted!  Welcome to %{course}!",
        &[("course", course.name.as_deref().unwrap_or_default())],
    )
}

pub(super) struct Pending {
    pub enrollment: InvitationEnrollmentRow,
    pub previews: bool,
    /// Show accepts every current invitation in section order by primary key.
    pub sections: Vec<(i64, String)>,
}

pub(super) async fn pending(
    ctx: &Ctx,
    course: &CourseFull,
    invitation: Option<&str>,
    sess: &SessionHash,
) -> Result<Option<Pending>, Fallback> {
    let pool = ctx.app.db.default_pool();
    let me = ctx.login.as_ref().map(|l| l.user.id);
    let link = invitation.filter(|u| !u.trim().is_empty());
    let session = sess
        .get_str("enrollment_uuid")
        .filter(|_| link.is_none() && sess.get_i64("enrollment_uuid_course_id") == Some(course.id));
    if me.is_none() && link.is_none() && session.is_none() {
        return Ok(None);
    }
    let mut rows =
        cdb::invitation_candidates(pool, course.id, me, link, session.as_deref()).await?;
    let mut index = rows
        .iter()
        .position(|r| Some(r.user_id) == me)
        .filter(|&i| {
            matches!(
                rows[i].workflow_state.as_str(),
                "invited" | "creation_pending"
            ) && link.is_none_or(|u| u == rows[i].uuid)
        });
    if let Some(uuid) = session
        && index.is_none_or(|i| rows[i].uuid != uuid)
    {
        index = rows
            .iter()
            .position(|r| r.uuid == uuid && r.workflow_state == "invited");
    }
    let Some(index) = index
        .or_else(|| rows.iter().position(|r| r.temporary))
        .or_else(|| {
            rows.iter().position(|r| {
                link == Some(r.uuid.as_str())
                    && matches!(r.workflow_state.as_str(), "invited" | "rejected")
            })
        })
    else {
        return Ok(None);
    };
    let sections = rows
        .iter()
        .filter(|r| {
            r.user_id == rows[index].user_id
                && ((r.restricted_access == Some(false)
                    && matches!(r.state.as_deref(), Some("invited" | "pending_invited")))
                    || (r.id == rows[index].id && r.workflow_state == "rejected"))
        })
        .map(|r| (r.id, r.uuid.clone()))
        .collect();
    let enrollment = rows.swap_remove(index);
    let chain = pedb::account_chain_settings(pool, course.account_id).await?;
    let root = chain.iter().find(|a| a.parent_account_id.is_none());
    let previews = account_inherited_bool(
        root.map(std::slice::from_ref).unwrap_or_default(),
        "allow_invitation_previews",
        false,
    );
    Ok(Some(Pending {
        enrollment,
        previews,
        sections,
    }))
}

pub(super) async fn reinvite(
    ctx: &Ctx,
    course: &CourseFull,
    inv: &InvitationEnrollmentRow,
) -> Result<(), Fallback> {
    if inv.workflow_state != "rejected" {
        return Ok(());
    }
    use crate::routes::enrollments::callbacks;
    let pool = ctx.app.db.default_pool();
    let course = estore::course_by_id(pool, course.id)
        .await?
        .ok_or(Fallback::NOT_FOUND)?;
    let row = estore::enrollment_in_course(pool, course.id, inv.id)
        .await?
        .ok_or(Fallback::NOT_FOUND)?;
    callbacks::transition(
        pool,
        &course,
        &row,
        callbacks::Event::Reinvite,
        &crate::routes::calendar::tz::CalTz::utc(),
        ctx.clock.now_naive(),
    )
    .await
}

/// A link can belong to another user. Only its owner can accept directly.
/// Confirmation handles temporary account merges.
pub(super) fn redirect_for(
    ctx: &Ctx,
    locale: &str,
    origin: &str,
    course_id: i64,
    inv: &InvitationEnrollmentRow,
    sess: &mut SessionHash,
    accepting: bool,
) -> Result<Option<String>, Fallback> {
    if inv.self_enrolled != Some(true) {
        if !accepting || ctx.login.as_ref().is_some_and(|l| l.user.id == inv.user_id) {
            return Ok(None);
        }
        if (ctx.login.is_none() && inv.registered) || inv.confirmation_code.is_none() {
            sess.set_str("return_to", &format!("{origin}/courses/{course_id}"));
            sess.flash_set(
                "notice",
                &crate::i18n::t(
                    locale,
                    "courses.notices.login_to_accept",
                    "You'll need to log in before you can accept the enrollment.",
                    &[],
                ),
            );
            let query = if ctx.login.is_some() {
                "?force_login=1"
            } else {
                ""
            };
            return Ok(Some(format!("{origin}/login{query}")));
        }
    }
    let code = inv.confirmation_code.as_deref().ok_or_else(|| {
        Fallback::raised(
            "NoMethodError",
            "undefined method `confirmation_code' for nil".into(),
        )
    })?;
    Ok(Some(format!(
        "{origin}/register/{code}?enrollment={}",
        inv.uuid
    )))
}

/// The session keys `check_enrollment` writes for a pending invitation.
pub(super) fn store_in_session(
    sess: &mut SessionHash,
    course_id: i64,
    inv: &InvitationEnrollmentRow,
) {
    sess.set_str("enrollment_uuid", &inv.uuid);
    sess.set_i64("enrollment_uuid_course_id", course_id);
    sess.set_str("permissions_key", &random_uuid());
}

/// `enrollment.accept!` (`"active"`) or `enrollment.reject!` (`"rejected"`),
/// with the writes of the enrollments API's accept and reject.
pub(super) async fn transition(
    ctx: &Ctx,
    course: &CourseFull,
    enrollment_id: i64,
    to: &str,
) -> Result<(), Fallback> {
    let pool = ctx.app.db.default_pool();
    let e = estore::enrollment_in_course(pool, course.id, enrollment_id)
        .await?
        .ok_or(Fallback::NOT_FOUND)?;
    let now = ctx.clock.now_naive();
    if to != "active" {
        // `reject!` and its save callbacks, as the enrollments API rejects
        if !crate::routes::enrollments::api::reject_invited_enrollment(pool, course.id, e.id, now)
            .await?
        {
            // write-safety: Ok(false) returns before any write.
            return Err(Fallback::raised("RuntimeError", "can't reject".into()));
        }
        return Ok(());
    }
    // Share the API's cached due date refresh for enrolled students.
    if !crate::routes::enrollments::api::accept_invited_enrollment(pool, course.id, e.id, now)
        .await?
    {
        // write-safety: Ok(false) returns before the transaction starts.
        return Err(Fallback::raised("RuntimeError", "can't accept".into()));
    }
    // `accept`: `Enrollment.recompute_final_score_in_singleton` (inline outside production)
    if e.kind == "StudentEnrollment" {
        canvas_db::grade_calculator::recompute_final_score(
            pool,
            &[e.user_id],
            course.id,
            now,
            Default::default(),
        )
        .await
        .map_err(Fallback::after_write)?;
    }
    Ok(())
}
