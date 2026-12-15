//! The part of `routes::dashboard::cards` other areas use; the rest is in
//! rust/crates/web-users/src/routes/dashboard/cards.rs.

use std::collections::{HashMap, HashSet};
use canvas_db::dashboard_rows::{self as db, MenuCourseRow};
use canvas_policy::enrollment_facts::GroupScope;
use canvas_policy::ids::{AccountId, CourseId, UserId};

use super::ascii_natural_cmp;
use crate::api::{Call, Fallback};

// ============================================================================
// Shared menu_courses + CourseForMenuPresenter
// ============================================================================

/// Compute `User#menu_courses` (matching `app/models/user.rb:3384`).
pub async fn load_menu_courses(
    call: &Call,
    user_id: i64,
    observee_user_id: Option<i64>,
    limit_override: Option<usize>,
) -> Result<(Vec<MenuCourseRow>, HashSet<i64>), Fallback> {
    menu_courses(&call.ctx, user_id, observee_user_id, limit_override).await
}

/// `User#menu_courses(nil, observee_user:, limit:)`.
pub async fn menu_courses(
    ctx: &crate::ctx::Ctx,
    user_id: i64,
    observee_user_id: Option<i64>,
    limit_override: Option<usize>,
) -> Result<(Vec<MenuCourseRow>, HashSet<i64>), Fallback> {
    let pool = ctx.app.db.default_pool();
    let limit = match limit_override {
        Some(l) => l,
        None => canvas_db::settings::get(pool, "menu_course_limit")
            .await?
            .and_then(|s| s.trim().parse().ok())
            .unwrap_or(20),
    };
    let fav_ids_vec = db::favorite_context_ids(pool, user_id, "Course").await?;
    let fav_set: HashSet<i64> = fav_ids_vec.iter().copied().collect();

    let mut courses =
        db::courses_with_primary_enrollment(pool, user_id, None, observee_user_id).await?;
    let mut favorites = if fav_ids_vec.is_empty() {
        vec![]
    } else {
        db::courses_with_primary_enrollment(pool, user_id, Some(&fav_ids_vec), observee_user_id)
            .await?
    };

    // Non-ASCII names take their ICU order from Postgres
    let icu_ranks: Option<HashMap<i64, i64>> = if courses
        .iter()
        .chain(favorites.iter())
        .any(|c| !c.name.as_deref().unwrap_or("").is_ascii())
    {
        let all: Vec<&_> = courses.iter().chain(favorites.iter()).collect();
        let names: Vec<String> = all.iter().map(|c| c.name.clone().unwrap_or_default()).collect();
        let ranks = db::icu_numeric_ranks(pool, &names).await?;
        Some(all.iter().zip(ranks).map(|(c, r)| (c.id, r)).collect())
    } else {
        None
    };
    let name_cmp = |a: &db::MenuCourseRow, b: &db::MenuCourseRow| match &icu_ranks {
        Some(r) => r.get(&a.id).cmp(&r.get(&b.id)),
        None => ascii_natural_cmp(a.name.as_deref().unwrap_or(""), b.name.as_deref().unwrap_or("")),
    };

    // Sort by [primary_enrollment_rank, now - primary_enrollment_date] -> newest first within rank.
    let now = ctx.clock.now_naive();
    courses.sort_by(|a, b| {
        a.primary_enrollment_rank.cmp(&b.primary_enrollment_rank).then_with(|| {
            let da = now - a.primary_enrollment_date.unwrap_or(now);
            let db_ = now - b.primary_enrollment_date.unwrap_or(now);
            da.cmp(&db_)
        })
    });
    courses.truncate(limit);
    courses.sort_by(|a, b| a.primary_enrollment_rank.cmp(&b.primary_enrollment_rank).then_with(|| name_cmp(a, b)));
    favorites.sort_by(|a, b| a.primary_enrollment_rank.cmp(&b.primary_enrollment_rank).then_with(|| name_cmp(a, b)));

    // Check K5 / horizon on any course (if K5 is on, let Rails handle the k5 favorite rules).
    let all_course_ids: Vec<i64> = courses
        .iter()
        .chain(favorites.iter())
        .map(|c| c.id)
        .collect();
    if all_course_ids.is_empty() {
        return Ok((vec![], fav_set));
    }
    let scope = GroupScope {
        users: vec![UserId(user_id)],
        courses: all_course_ids.iter().copied().map(CourseId).collect(),
        ..GroupScope::default()
    };
    let facts = canvas_policy::enrollment_facts::load_groups(pool, &scope).await?;
    let site_admin_id_for_flags = canvas_db::accounts::special(pool, "site_admin")
        .await?
        .map(|a| a.id);
    let flag_env = canvas_flags::Env {
        pool,
        registry: &ctx.app.flags,
        site_admin_id: site_admin_id_for_flags,
        domain_root_account_id: Some(ctx.domain_root_account.id),
        local: ctx.app.test_mode,
    };
    let mut pflags = crate::policy_flags::PolicyFlags::new(&ctx.app.flags);
    let (k5_map, root_map): (HashMap<i64, bool>, HashMap<i64, i64>) = pflags
        .settle(&flag_env, |features| {
            let p = canvas_policy::Policy::new(&facts, features, now);
            let mut km = HashMap::new();
            let mut rm = HashMap::new();
            for c in courses.iter().chain(favorites.iter()) {
                let is_k5 = p
                    .inherited_setting(AccountId(c.account_id), "enable_as_k5_account", false)
                    .0;
                km.insert(c.id, is_k5);
                let root_id = p
                    .facts
                    .accounts
                    .get(&AccountId(c.account_id))
                    .and_then(|a| a.root)
                    .map(|r| r.0)
                    .unwrap_or(c.account_id);
                rm.insert(c.id, root_id);
            }
            (km, rm)
        })
        .await?;
    let any_k5 = k5_map.values().any(|&v| v);

    let mut menu = if !any_k5 {
        if favorites.is_empty() { courses } else { favorites }
    } else {
        // User#menu_courses: can_favorite = !(elementary_subject || elementary_homeroom) || user_is_admin || roles(root).include?("teacher")
        let admin_cids: HashSet<i64> = db::user_admin_course_ids(pool, user_id, &all_course_ids)
            .await?
            .into_iter()
            .collect();
        let site_admin_id = site_admin_id_for_flags;
        let mut teacher_roots: HashSet<i64> = HashSet::new();
        let unique_roots: HashSet<i64> = root_map.values().copied().collect();
        for rid in unique_roots {
            let (types, _, _) = canvas_db::chrome_counts::user_roles_facts(
                pool,
                user_id,
                rid,
                site_admin_id,
            )
            .await?;
            if types.iter().any(|t| {
                matches!(
                    t.as_str(),
                    "TeacherEnrollment" | "TaEnrollment" | "DesignerEnrollment"
                )
            }) {
                teacher_roots.insert(rid);
            }
        }
        let can_fav = |c: &MenuCourseRow| -> bool {
            let is_k5 = k5_map.get(&c.id).copied().unwrap_or(false);
            if !is_k5 {
                return true;
            }
            if admin_cids.contains(&c.id) {
                return true;
            }
            let rid = root_map.get(&c.id).copied().unwrap_or(c.account_id);
            teacher_roots.contains(&rid)
        };
        favorites.retain(|c| can_fav(c));
        if favorites.is_empty() {
            courses
        } else {
            let mut m = favorites;
            for c in courses {
                if !can_fav(&c) {
                    m.push(c);
                }
            }
            m
        }
    };

    // Reject horizon courses unless user has :read_as_admin.
    if menu.iter().any(|c| c.horizon_course) {
        let allowed: HashSet<i64> = pflags
            .settle(&flag_env, |features| {
                let p = canvas_policy::Policy::new(&facts, features, now);
                menu.iter()
                    .filter(|c| {
                        !c.horizon_course
                            || p.grants(&p.facts.courses[&CourseId(c.id)], Some(UserId(user_id)), "read_as_admin")
                    })
                    .map(|c| c.id)
                    .collect()
            })
            .await?;
        menu.retain(|c| allowed.contains(&c.id));
    }

    Ok((menu, fav_set))
}
