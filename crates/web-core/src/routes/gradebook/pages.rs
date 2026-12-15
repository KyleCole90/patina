//! The part of `routes::gradebook::pages` other areas use; the rest is in
//! rust/crates/web-grading/src/routes/gradebook/pages.rs.

use canvas_db::feature_flags::ContextRef;
use canvas_db::gradebook_rows::{GradingPeriodGroupRow, GradingPeriodRow};
use canvas_flags::{Env as FlagEnv, Target};
use canvas_policy::facts::Settings;
use serde_json::{Value, json};
use crate::api::Fallback;
use crate::page::{CourseShell, Shell};

pub fn period_json(
    p: &GradingPeriodRow,
    can_read: bool,
    can_manage: bool,
    can_create: bool,
    is_last: bool,
    now: chrono::NaiveDateTime,
) -> Result<Value, Fallback> {
    let close = p.close_date.unwrap_or(p.end_date);
    let t = |dt: chrono::NaiveDateTime| crate::api::json::time(dt.and_utc());
    Ok(json!({
        "id": p.id.to_string(),
        "title": p.title,
        "start_date": t(p.start_date),
        "end_date": t(p.end_date),
        "close_date": t(close),
        "weight": p.weight,
        "is_last": is_last,
        "is_closed": now > close,
        "permissions": {
            "read": can_read,
            "create": can_create,
            "update": can_manage,
            "delete": can_manage,
        },
    }))
}

pub fn grading_period_group_json(
    g: &GradingPeriodGroupRow,
    periods: Vec<Value>,
) -> Value {
    let t = |dt: chrono::NaiveDateTime| crate::api::json::time(dt.and_utc());
    json!({
        "id": g.id,
        "course_id": g.course_id,
        "account_id": g.account_id,
        "created_at": t(g.created_at),
        "updated_at": t(g.updated_at),
        "workflow_state": g.workflow_state,
        "title": g.title,
        "weighted": g.weighted,
        "display_totals_for_all_grading_periods": g.display_totals_for_all_grading_periods,
        "root_account_id": g.root_account_id,
        "grading_periods": periods,
    })
}

pub async fn flag_on(fenv: &FlagEnv<'_>, target_ref: ContextRef, flag: &str) -> Result<bool, Fallback> {
    let Some(t) = Target::load(fenv, target_ref)
        .await
        .map_err(crate::api::raised::db_err)?
    else {
        return Ok(false);
    };
    fenv.feature_enabled(&t, flag)
        .await
        .map_err(crate::api::raised::db_err)
}

pub async fn restrict_quantitative_data(
    pool: &canvas_db::PgPool,
    fenv: &FlagEnv<'_>,
    registry: &canvas_flags::Registry,
    course_settings: &Settings,
    root_account_id: i64,
    account_id: i64,
    user_id: i64,
    now: chrono::NaiveDateTime,
) -> Result<bool, Fallback> {
    if !course_settings.truthy("restrict_quantitative_data") {
        return Ok(false);
    }
    if !flag_on(fenv, ContextRef::Account(root_account_id), "restrict_quantitative_data").await? {
        return Ok(false);
    }
    use canvas_policy::Policy;
    use canvas_policy::ids::{AccountId, UserId};
    use canvas_policy::load::{Scope, load};
    let facts = load(
        pool,
        &Scope {
            users: vec![UserId(user_id)],
            accounts: vec![AccountId(account_id)],
            courses: vec![],
        },
    )
    .await?;
    let mut pf = crate::policy_flags::PolicyFlags::new(registry);
    let is_account_admin = if let Some(acc) = facts.accounts.get(&AccountId(account_id)) {
        pf.settle(fenv, |f| {
            Policy::new(&facts, f, now).grants(acc, Some(UserId(user_id)), "manage")
        })
        .await
        .map_err(crate::api::raised::db_err)?
    } else {
        false
    };
    Ok(!is_account_admin)
}

pub async fn build_grading_periods_json(
    pool: &canvas_db::PgPool,
    fenv: &FlagEnv<'_>,
    shell: &Shell,
    ctx: &CourseShell,
    gp_group: Option<&GradingPeriodGroupRow>,
    gp_rows: &[GradingPeriodRow],
    now: chrono::NaiveDateTime,
) -> Result<(Vec<Value>, Option<Value>), Fallback> {
    let (can_read, can_manage, can_create) = match gp_group.and_then(|g| g.account_id) {
        Some(acct_id) => {
            use canvas_policy::Policy;
            use canvas_policy::ids::{AccountId, UserId};
            use canvas_policy::load::{Scope, load};
            let facts = load(
                pool,
                &Scope {
                    users: vec![UserId(shell.user.id)],
                    accounts: vec![AccountId(acct_id), AccountId(shell.site_admin)],
                    courses: vec![],
                },
            )
            .await?;
            let Some(acct) = facts.accounts.get(&AccountId(acct_id)) else {
                return Ok((vec![], None));
            };
            let mut pf = crate::policy_flags::PolicyFlags::new(fenv.registry);
            let me = Some(UserId(shell.user.id));
            let acct_read = pf
                .settle(fenv, |f| Policy::new(&facts, f, now).grants(acct, me, "read"))
                .await
                .map_err(crate::api::raised::db_err)?;
            let associated = facts
                .user_accounts
                .iter()
                .any(|(u, a, _)| *u == UserId(shell.user.id) && *a == AccountId(acct_id));
            let acct_manage = pf
                .settle(fenv, |f| Policy::new(&facts, f, now).grants(acct, me, "manage"))
                .await
                .map_err(crate::api::raised::db_err)?;
            (acct_read || associated, acct_manage, acct_manage)
        }
        None => (ctx.can("read"), ctx.can("manage"), false),
    };
    let mut active_gps_json = Vec::with_capacity(gp_rows.len());
    let last_idx = gp_rows.len().saturating_sub(1);
    for (idx, p) in gp_rows.iter().enumerate() {
        active_gps_json.push(period_json(
            p,
            can_read,
            can_manage,
            can_create,
            idx == last_idx,
            now,
        )?);
    }
    let gp_set_json = gp_group.map(|g| grading_period_group_json(g, active_gps_json.clone()));
    Ok((active_gps_json, gp_set_json))
}
