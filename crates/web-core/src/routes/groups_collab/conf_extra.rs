//! The part of `routes::groups_collab::conf_extra` other areas use; the rest is in
//! rust/crates/web-groups/src/routes/groups_collab/conf_extra.rs.

use chrono::NaiveDateTime;

use super::bbb::{self, Bbb};
use crate::api::Fallback;

pub fn active_by_dates(
    now: NaiveDateTime,
    start: Option<crate::time_parse::WideTime>,
    end: Option<crate::time_parse::WideTime>,
    ended: Option<NaiveDateTime>,
) -> Option<bool> {
    if ended.is_some_and(|e| now > e) {
        return Some(false);
    }
    if start.is_some_and(|s| end.is_none_or(|e| s < now.into() && e > now.into())) || ended.is_some_and(|e| now < e) {
        return Some(true);
    }
    None
}

/// `WebConference#active?`, with the saves a status check makes (a new end
/// date, or closing an expired meeting).
pub async fn active_for_policy<'a>(
    ctx: &crate::ctx::Ctx,
    c: impl Into<super::conf_join::ConfRef<'a>>,
) -> Result<bool, Fallback> {
    active_with(ctx, c, None).await
}

/// [`active_for_policy`] on a conference object whose Wimba session is
/// already open (`@auth_cookie` is per object).
pub async fn active_with<'a>(
    ctx: &crate::ctx::Ctx,
    c: impl Into<super::conf_join::ConfRef<'a>>,
    session: Option<&super::wimba::Wimba>,
) -> Result<bool, Fallback> {
    use super::conf_join::{Conf, Status, check_active};
    let c = c.into();
    let now = ctx.clock.now_naive();
    if let Some(active) = active_by_dates(now, c.times.start_at, c.times.end_at, c.times.ended_at) {
        return Ok(active);
    }
    let pool = ctx.app.db.default_pool();
    let mut conf = Conf::from_ref(&c)?;
    let mut memo = None;
    let test_mode = ctx.app.test_mode;
    let (ctx_type, ctx_id) = (c.context_type, c.context_id);
    match c.kind {
        Some("BigBlueButtonConference") => {
            let bbb = Bbb::load(ctx).await?;
            check_active(pool, test_mode, Status::Bbb(&bbb), &mut conf, ctx_type, ctx_id, now, false, &mut memo).await
        }
        Some("WimbaConference") => {
            let loaded;
            let wimba = match session {
                Some(w) => w,
                None => {
                    loaded = super::wimba::Wimba::load(ctx).await?;
                    &loaded
                }
            };
            check_active(pool, test_mode, Status::Wimba(wimba), &mut conf, ctx_type, ctx_id, now, false, &mut memo).await
        }
        // `WebConference#conference_status` is `:active`
        _ => check_active(pool, test_mode, Status::Known(true), &mut conf, ctx_type, ctx_id, now, false, &mut memo).await,
    }
}
