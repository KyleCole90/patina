//! The part of `routes::accounts::notifications` other areas use; the rest is in
//! rust/crates/web-accounts/src/routes/accounts/notifications.rs.

use std::collections::{HashMap, HashSet};
use canvas_core::yaml::{self, Value as YVal};
use canvas_db::accounts_ext_rows::{self as edb, AccountNotificationRow, NotificationRoleRow};
use canvas_db::accounts_rows::{self as adb, AccountRow};
use chrono::{Datelike, Duration, NaiveDateTime};
use crate::api;
use crate::api::Fallback;
use crate::ctx::Ctx;

pub async fn notifications_for_account(
    ctx: &Ctx,
    root_account: &AccountRow,
    all_visible_account_ids: Option<&[i64]>,
    include_near_past: bool,
    include_all: bool,
) -> Result<Vec<AccountNotificationRow>, Fallback> {
    let pool = ctx.app.db.default_pool();
    let site_admin = canvas_db::accounts::special(pool, "site_admin")
        .await?
        .map(|s| s.id);

    let mut account_ids: Vec<i64> = adb::account_chain(pool, root_account.id)
        .await?
        .into_iter()
        .map(|a| a.id)
        .collect();
    if let Some(sa) = site_admin {
        if !account_ids.contains(&sa) {
            account_ids.push(sa);
        }
    }
    if let Some(extra) = all_visible_account_ids {
        for &id in extra {
            if !account_ids.contains(&id) {
                account_ids.push(id);
            }
        }
    }

    let now = ctx.clock.now_naive();
    let start_at_max = if include_near_past {
        now
    } else {
        now.date().and_hms_opt(23, 59, 59).unwrap()
    };
    let end_at_min = if include_near_past {
        (now - Duration::days(125)).date().and_hms_opt(0, 0, 0).unwrap()
    } else {
        now.date().and_hms_opt(0, 0, 0).unwrap()
    };

    let mut rows = edb::load_notifications_for_accounts(
        pool,
        &account_ids,
        root_account.resolved_root_account_id(),
        include_all,
        start_at_max,
        end_at_min,
    )
    .await?;

    let allowed_services = parse_allowed_services(root_account.allowed_services.as_deref());
    rows.retain(|n| match &n.required_account_service {
        None => true,
        Some(svc) => allowed_services.contains(svc),
    });

    if !include_near_past && !include_all {
        rows.retain(|n| n.start_at <= now.into() && n.end_at >= now.into());
    } else if include_near_past && !include_all {
        let four_months_ago = subtract_months(now, 4);
        rows.retain(|n| {
            n.start_at <= now.into() && n.end_at >= four_months_ago.date().and_hms_opt(0, 0, 0).unwrap().into()
        });
    }

    Ok(rows)
}

/// Drops the user's closed notifications from `current`, first clearing
/// closed ids that are no longer current from the preference.
async fn drop_closed(ctx: &Ctx, user_id: i64, current: &mut Vec<AccountNotificationRow>) -> Result<(), Fallback> {
    let pool = ctx.app.db.default_pool();
    let closed = load_closed_notification_ids(pool, user_id).await?;
    if closed.is_empty() {
        return Ok(());
    }
    let current_ids: HashSet<i64> = current.iter().map(|n| n.id).collect();
    if closed.iter().any(|id| !current_ids.contains(id)) {
        let kept: Vec<i64> = closed.iter().copied().filter(|id| current_ids.contains(id)).collect();
        save_closed_notification_ids(pool, user_id, &kept, ctx.clock.now_naive()).await?;
    }
    let closed_set: HashSet<i64> = closed.into_iter().collect();
    current.retain(|n| !closed_set.contains(&n.id));
    Ok(())
}

/// `AccountNotification.for_user_and_account(user, root_account)`.
pub async fn notifications_for_user_and_account(
    ctx: &Ctx,
    user_id: i64,
    root_account: &AccountRow,
    include_near_past: bool,
) -> Result<Vec<AccountNotificationRow>, Fallback> {
    let pool = ctx.app.db.default_pool();
    let site_admin_id = canvas_db::accounts::special(pool, "site_admin")
        .await?
        .map(|s| s.id);
    let is_site_admin = site_admin_id == Some(root_account.id);

    let enrollments = edb::user_active_or_pending_enrollment_contexts(pool, user_id).await?;
    let account_users = edb::user_active_account_roles(pool, user_id).await?;

    let mut current = if is_site_admin {
        notifications_for_account(ctx, root_account, None, include_near_past, false).await?
    } else {
        let mut seed_ids: Vec<i64> = Vec::new();
        for e in &enrollments {
            if !seed_ids.contains(&e.course_account_id) {
                seed_ids.push(e.course_account_id);
            }
            if !seed_ids.contains(&e.course_root_account_id) {
                seed_ids.push(e.course_root_account_id);
            }
        }
        for au in &account_users {
            if !seed_ids.contains(&au.account_id) {
                seed_ids.push(au.account_id);
            }
        }
        let mut all_visible: Vec<i64> = Vec::new();
        for sid in seed_ids {
            for a in adb::account_chain(pool, sid).await? {
                if !all_visible.contains(&a.id) {
                    all_visible.push(a.id);
                }
            }
        }
        notifications_for_account(ctx, root_account, Some(&all_visible), include_near_past, false)
            .await?
    };

    if current.is_empty() {
        if !include_near_past {
            drop_closed(ctx, user_id, &mut current).await?;
        }
        return Ok(current);
    }

    let notif_ids: Vec<i64> = current.iter().map(|n| n.id).collect();
    let role_rows = edb::load_notification_roles(pool, &notif_ids).await?;
    let mut roles_by_notif: HashMap<i64, Vec<NotificationRoleRow>> = HashMap::new();
    for r in role_rows {
        roles_by_notif.entry(r.account_notification_id).or_default().push(r);
    }

    let mut all_role_ids: Vec<i64> = enrollments.iter().map(|e| e.role_id).collect();
    all_role_ids.extend(account_users.iter().map(|au| au.role_id));
    all_role_ids.sort_unstable();
    all_role_ids.dedup();
    let role_map: HashMap<i64, edb::SimpleRoleRow> =
        edb::find_simple_roles_by_ids(pool, &all_role_ids)
            .await?
            .into_iter()
            .map(|r| (r.id, r))
            .collect();

    let mut sub_account_cache: HashMap<i64, HashSet<i64>> = HashMap::new();
    let mut filtered = Vec::with_capacity(current.len());
    for ann in current {
        let ann_roles = roles_by_notif.get(&ann.id).map(Vec::as_slice).unwrap_or(&[]);
        if !ann_roles.is_empty() {
            let ann_is_site_admin = site_admin_id == Some(ann.account_id);
            let ann_is_root = ann.account_root_account_id.is_none_or(|id| id == 0);
            let ann_root = match ann.account_root_account_id {
                Some(r) if r != 0 => r,
                _ => ann.account_id,
            };

            let sub_set = if !ann_is_root {
                if let Some(s) = sub_account_cache.get(&ann.account_id) {
                    Some(s.clone())
                } else {
                    let mut subs = adb::all_sub_accounts_recursive_ids(pool, ann.account_id).await?;
                    subs.push(ann.account_id);
                    let set: HashSet<i64> = subs.into_iter().collect();
                    sub_account_cache.insert(ann.account_id, set.clone());
                    Some(set)
                }
            } else {
                None
            };

            let mut user_match_keys: HashSet<Option<String>> = HashSet::new();
            let mut has_any_enrollment = false;
            for e in &enrollments {
                let in_scope = if ann_is_site_admin {
                    true
                } else if ann_is_root {
                    e.course_root_account_id == ann_root
                } else {
                    e.course_root_account_id == ann_root
                        && sub_set.as_ref().is_some_and(|s| s.contains(&e.course_account_id))
                };
                if in_scope {
                    has_any_enrollment = true;
                    if let Some(r) = role_map.get(&e.role_id) {
                        user_match_keys.insert(Some(simple_role_match_key(r)));
                    }
                }
            }
            if !has_any_enrollment {
                user_match_keys.insert(None);
            }
            for au in &account_users {
                if ann_is_site_admin || au.root_account_id == ann_root {
                    if let Some(r) = role_map.get(&au.role_id) {
                        user_match_keys.insert(Some(simple_role_match_key(r)));
                    }
                }
            }

            let matched = ann_roles.iter().any(|ar| {
                let key = match (ar.role_id, &ar.role_name) {
                    (None, _) => None,
                    (Some(_), Some(name)) if is_built_in_role_name(name) => {
                        Some(format!("builtin:{name}"))
                    }
                    (Some(rid), _) => Some(format!("id:{rid}")),
                };
                user_match_keys.contains(&key)
            });
            if !matched {
                continue;
            }
        }
        filtered.push(ann);
    }
    current = filtered;

    if !include_near_past {
        drop_closed(ctx, user_id, &mut current).await?;
    }

    let now = ctx.clock.now_naive();
    let month = (now.year() - 1970) * 12 + now.month0() as i32;
    current.retain(|ann| {
        ann.months_in_display_cycle.is_none_or(|period| {
            period > 0 && user_id.rem_euclid(i64::from(period)) == i64::from(display_cohort(month, period))
        })
    });

    if current
        .iter()
        .any(|a| a.required_account_service.as_deref() == Some("account_survey_notifications"))
    {
        let include_students = root_account
            .settings
            .as_deref()
            .and_then(|s| yaml::decode(s).ok())
            .and_then(|v| {
                v.get("include_students_in_global_survey")
                    .and_then(|inner| inner.get("value"))
                    .and_then(YVal::as_bool)
            })
            .unwrap_or(false);
        if !include_students {
            let mut types: Vec<&str> = enrollments.iter().map(|e| e.enrollment_type.as_str()).collect();
            types.sort_unstable();
            types.dedup();
            if types == ["StudentEnrollment"] {
                current.retain(|a| {
                    a.required_account_service.as_deref() != Some("account_survey_notifications")
                });
            }
        }
    }

    current.sort_by(|a, b| a.end_at.cmp(&b.end_at));
    current.reverse();
    Ok(current)
}

/// AccountNotification.display_for_user? rotates the cohort monthly.
/// Random.new(period_number).rand(period) uses MT19937 seeded with one
/// word and rejection sampling of the low bits. Periods are 1..=48.
pub fn display_cohort(month: i32, period: i32) -> i32 {
    if period == 1 {
        return 0;
    }
    let mut state = [0u32; 624];
    state[0] = (month / period).unsigned_abs();
    for i in 1..624 {
        let prev = state[i - 1];
        state[i] = (prev ^ (prev >> 30)).wrapping_mul(1812433253).wrapping_add(i as u32);
    }
    let mask = (period as u32).next_power_of_two() - 1;
    for i in (0..624).cycle() {
        let joined = (state[i] & 0x80000000) | (state[(i + 1) % 624] & 0x7fffffff);
        let twist = if joined & 1 == 1 { 0x9908b0df } else { 0 };
        state[i] = state[(i + 397) % 624] ^ (joined >> 1) ^ twist;
        let mut y = state[i];
        y ^= y >> 11;
        y ^= (y << 7) & 0x9d2c5680;
        y ^= (y << 15) & 0xefc60000;
        y ^= y >> 18;
        let value = (y & mask) as i32;
        if value < period {
            return (value + month % period) % period;
        }
    }
    unreachable!()
}

pub fn simple_role_match_key(r: &edb::SimpleRoleRow) -> String {
    if r.workflow_state == "built_in" {
        format!("builtin:{}", r.name)
    } else {
        format!("id:{}", r.id)
    }
}

pub fn is_built_in_role_name(name: &str) -> bool {
    matches!(
        name,
        "AccountAdmin"
            | "StudentEnrollment"
            | "TeacherEnrollment"
            | "TaEnrollment"
            | "ObserverEnrollment"
            | "DesignerEnrollment"
            | "StudentViewEnrollment"
            | "RootAccountAdmin"
    )
}

pub fn parse_allowed_services(raw: Option<&str>) -> HashSet<String> {
    let mut out = HashSet::new();
    let Some(s) = raw else { return out };
    for part in s.split(',') {
        let trimmed = part.trim().trim_start_matches('+').trim_start_matches('-');
        if !trimmed.is_empty() && !part.trim().starts_with('-') {
            out.insert(trimmed.to_string());
        }
    }
    out
}

pub fn subtract_months(dt: NaiveDateTime, months: u32) -> NaiveDateTime {
    let total_months = dt.year() * 12 + (dt.month() as i32 - 1) - months as i32;
    let y = total_months.div_euclid(12);
    let m = (total_months.rem_euclid(12) + 1) as u32;
    let d = dt.day().min(28);
    chrono::NaiveDate::from_ymd_opt(y, m, d)
        .unwrap()
        .and_time(dt.time())
}

pub async fn load_closed_notification_ids(
    pool: &canvas_db::PgPool,
    user_id: i64,
) -> Result<Vec<i64>, Fallback> {
    let Some(raw) = edb::user_preferences_yaml(pool, user_id).await? else {
        return Ok(Vec::new());
    };
    let parsed = crate::api::raised::yaml(&raw)?;
    let Some(val) = parsed.get("closed_notifications") else {
        return Ok(Vec::new());
    };
    if matches!(val, YVal::Symbol(s) | YVal::Str(s) if s == "external") {
        let Some(ext_raw) = edb::get_user_preference_value(pool, user_id, "closed_notifications").await? else {
            return Ok(Vec::new());
        };
        let ext_val = crate::api::raised::yaml(&ext_raw)?;
        let Some(items) = ext_val.as_array() else {
            return Ok(Vec::new());
        };
        return closed_ids_from_user(pool, user_id, items.iter().filter_map(YVal::as_i64)).await;
    }
    let Some(items) = val.as_array() else {
        return Ok(Vec::new());
    };
    closed_ids_from_user(pool, user_id, items.iter().filter_map(YVal::as_i64)).await
}

/// `User#close_announcement` stores ids relative to the user's shard
/// (`shard.activate { closed << announcement.id }`); requests compare
/// login-relative ids.
async fn closed_ids_from_user(
    pool: &canvas_db::PgPool,
    user_id: i64,
    ids: impl Iterator<Item = i64>,
) -> Result<Vec<i64>, Fallback> {
    let (login, user_shard) = closed_ids_shards(pool, user_id).await?;
    Ok(ids
        .map(|id| canvas_db::shards::relative_to(id, user_shard, login))
        .collect::<Result<_, _>>()?)
}

async fn closed_ids_shards(pool: &canvas_db::PgPool, user_id: i64) -> Result<(i64, i64), Fallback> {
    let login = canvas_db::shards::default_shard_id(pool).await?;
    let user_shard = match canvas_core::id::GlobalId(user_id).shard() {
        0 => login,
        s => s,
    };
    Ok((login, user_shard))
}

// write-safety: drops ids of expired notifications; Rails' rerun finds them dropped
pub async fn save_closed_notification_ids(
    pool: &canvas_db::PgPool,
    user_id: i64,
    ids: &[i64],
    now: NaiveDateTime,
) -> Result<(), Fallback> {
    let raw = edb::user_preferences_yaml(pool, user_id).await?;
    let mut pairs: Vec<(YVal, YVal)> = match raw {
        Some(s) if !s.trim().is_empty() => match crate::api::raised::yaml(&s)? {
            YVal::Hash(h) | YVal::HashWithIndifferentAccess(h) => h,
            YVal::Nil => Vec::new(),
            YVal::Array(_) | YVal::Str(_) => return Err(Fallback::raised("TypeError",
                "no implicit conversion of Symbol into Integer".into())),
            other => return Err(Fallback::raised("NoMethodError",
                format!("undefined method '[]=' for {}", api::raised::yaml_key(&other)?))),
        },
        _ => Vec::new(),
    };
    let (login, user_shard) = closed_ids_shards(pool, user_id).await?;
    let mut stored = Vec::with_capacity(ids.len());
    for &id in ids {
        stored.push(YVal::Int(canvas_db::shards::relative_to(id, login, user_shard)?));
    }
    let seq = YVal::Array(stored);
    let pref_val = if ids.is_empty() {
        seq
    } else {
        let ext_yaml = yaml::encode(&seq);
        edb::upsert_user_preference_value(pool, user_id, "closed_notifications", &ext_yaml).await.map_err(Fallback::after_write)?;
        YVal::Symbol("external".into())
    };
    let key = YVal::Symbol("closed_notifications".into());
    if let Some(pos) = pairs.iter().position(|(k, _)| {
        matches!(k, YVal::Symbol(s) | YVal::Str(s) if s == "closed_notifications")
    }) {
        pairs[pos].1 = pref_val;
    } else {
        pairs.push((key, pref_val));
    }
    let dumped = yaml::encode(&YVal::Hash(pairs));
    edb::update_user_preferences_yaml(pool, user_id, &dumped, now).await.map_err(Fallback::after_write)?;
    Ok(())
}

