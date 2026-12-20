//! The part of `routes::dashboard::cards` other areas use; the rest is in
//! rust/crates/web-users/src/routes/dashboard/cards.rs.

use std::collections::{HashMap, HashSet};
use canvas_core::yaml::Value as Yaml;
use canvas_db::dashboard_rows::{self as db, MenuCourseRow};
use canvas_db::nav_tabs;
use canvas_policy::facts::Settings;
use serde_json::{Map, Value, json};
use canvas_policy::enrollment_facts::GroupScope;
use canvas_policy::ids::{AccountId, CourseId, UserId};

use super::{ascii_natural_cmp, course_friendly_name, decode_prefs_hash, read_all_nicknames, read_pref_map};
use crate::AppState;
use crate::page::nav::{self, CourseFacts, TAB_ANNOUNCEMENTS, TAB_ASSIGNMENTS, TAB_DISCUSSIONS, TAB_FILES, TabId};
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

pub const DASHBOARD_CARD_TABS: &[i64] = &[TAB_DISCUSSIONS, TAB_ASSIGNMENTS, TAB_ANNOUNCEMENTS, TAB_FILES];

#[allow(clippy::too_many_arguments)]
pub async fn map_courses_for_menu_parts(
    app: &AppState,
    l: &str,
    domain_root_id: i64,
    now: chrono::NaiveDateTime,
    origin: &str,
    user_id: i64,
    courses: &[MenuCourseRow],
    fav_set: &HashSet<i64>,
    include_tabs: bool,
) -> Result<Vec<Value>, Fallback> {
    if courses.is_empty() {
        return Ok(vec![]);
    }
    let pool = app.db.default_pool();
    let user_row = db::user_prefs(pool, user_id)
        .await?
        .ok_or(Fallback::NOT_FOUND)?;
    let prefs = decode_prefs_hash(user_row.preferences.as_deref())?;
    let positions = read_pref_map(pool, user_id, &prefs, "dashboard_positions").await?;
    let nicknames = read_all_nicknames(pool, user_id, &prefs).await?;

    let site_admin = crate::site_admin::id_at(app, now).await?;
    let scope = GroupScope {
        users: vec![UserId(user_id)],
        accounts: vec![AccountId(site_admin), AccountId(domain_root_id)],
        courses: courses.iter().map(|c| CourseId(c.id)).collect(),
        ..GroupScope::default()
    };
    let facts = canvas_policy::enrollment_facts::load_groups(pool, &scope).await?;
    let mut flags = crate::policy_flags::PolicyFlags::new(&app.flags);
    let env = canvas_flags::Env {
        pool,
        registry: &app.flags,
        site_admin_id: Some(site_admin),
        domain_root_account_id: Some(domain_root_id),
        local: app.test_mode,
    };

    let mut mapped: Vec<(Option<i64>, usize, Value)> = Vec::with_capacity(courses.len());
    for (idx, c) in courses.iter().enumerate() {
        let settings = Settings::parse(c.settings.as_deref());
        let image = super::resolve_course_image(pool, c.id, &settings, origin).await?;

        let asset_string = format!("course_{}", c.id);
        let position = positions.get(&asset_string).and_then(|v| match v {
            Value::Number(n) => n.as_i64(),
            Value::String(s) if !s.trim().is_empty() => s.trim().parse().ok(),
            _ => None,
        });

        let observee = if c.primary_enrollment_type == "ObserverEnrollment" {
            let names = db::observed_student_names(pool, c.id, user_id).await?;
            Some(names.into_iter().map(Option::unwrap_or_default).collect::<Vec<_>>().join(", "))
        } else {
            None
        };

        let (can_manage, can_read_ann, can_publish, elementary, use_classic_font, friendly) = flags
            .settle(&env, |f| {
                let p = canvas_policy::Policy::new(&facts, f, now);
                let cr = &p.facts.courses[&CourseId(c.id)];
                let u = Some(UserId(user_id));
                let elem = p
                    .inherited_setting(AccountId(c.account_id), "enable_as_k5_account", false)
                    .0;
                let classic = p
                    .inherited_setting(AccountId(c.account_id), "use_classic_font_in_k5", false)
                    .0;
                let fname = course_friendly_name(&p, c.account_id, &settings);
                (
                    p.grants(cr, u, "manage_course_content_edit"),
                    p.grants(cr, u, "read_announcements"),
                    p.grants(cr, u, "manage_courses_publish"),
                    elem,
                    classic,
                    fname,
                )
            })
            .await?;

        let orig_name = c.name.clone().unwrap_or_default();
        let short_name_attr = c.course_code.clone().unwrap_or_default();
        let display_short = friendly
            .or_else(|| nicknames.get(&c.id).cloned())
            .unwrap_or_else(|| orig_name.clone());

        let term = match c.term_name.as_deref() {
            None | Some("Default Term") => Value::Null,
            Some(name) => Value::String(name.to_string()),
        };

        // `before_label("#shared.menu_enrollment.labels.invited_as", "invited as")`
        let label_prefix = if c.primary_enrollment_state == "invited" {
            crate::i18n::t(l, "shared.menu_enrollment.labels.invited_as", "invited as", &[])
        } else {
            crate::i18n::t(l, "shared.menu_enrollment.labels.enrolled_as", "enrolled as", &[])
        };
        let subtitle = format!(
            "{} {}",
            crate::i18n::before_label(l, &label_prefix),
            super::role_label_in(l, c.primary_enrollment_role_name.as_deref())
        );

        let color = if elementary {
            settings
                .get("course_color")
                .and_then(|v| v.as_str())
                .filter(|s| !s.is_empty())
                .map(str::to_string)
        } else {
            None
        };

        let mut obj = Map::new();
        obj.insert("longName".into(), json!(format!("{orig_name} - {short_name_attr}")));
        obj.insert("shortName".into(), json!(display_short));
        obj.insert("originalName".into(), json!(orig_name));
        obj.insert("courseCode".into(), json!(c.course_code));
        obj.insert("assetString".into(), json!(asset_string));
        obj.insert("href".into(), json!(format!("/courses/{}", c.id)));
        obj.insert("term".into(), term);
        obj.insert("subtitle".into(), json!(subtitle));
        obj.insert("enrollmentState".into(), json!(c.primary_enrollment_state));
        obj.insert("enrollmentType".into(), json!(c.primary_enrollment_type));
        obj.insert("observee".into(), json!(observee));
        obj.insert("id".into(), json!(c.id));
        obj.insert("isFavorited".into(), json!(fav_set.contains(&c.id)));
        obj.insert("isK5Subject".into(), json!(elementary && !c.homeroom_course));
        obj.insert("isHomeroom".into(), json!(c.homeroom_course));
        obj.insert("useClassicFont".into(), json!(use_classic_font));
        obj.insert("canManage".into(), json!(can_manage));
        obj.insert("canReadAnnouncements".into(), json!(can_read_ann));
        obj.insert("image".into(), json!(image));
        obj.insert("color".into(), json!(color));
        obj.insert("position".into(), json!(position));
        obj.insert("published".into(), json!(c.workflow_state == "available"));

        if include_tabs {
            let links = build_card_tab_links(l, pool, &facts, &mut flags, &env, now, user_id, c).await?;
            obj.insert("links".into(), Value::Array(links));
        }

        obj.insert("canChangeCoursePublishState".into(), json!(can_publish));
        obj.insert("defaultView".into(), json!(c.default_view));
        obj.insert("pagesUrl".into(), json!(format!("{origin}/courses/{}/pages", c.id)));
        // `course&.wiki` creates a missing wiki (`Wiki.wiki_for_context`);
        // GraphQL's `frontPageTitle` loads the association, which does not
        if c.wiki_id.is_none() && c.primary_enrollment_id != 0 {
            // write-safety: a lazy find-or-create; Rails' rerun finds the row
            canvas_db::pages_store::ensure_wiki_for_context(pool, "Course", c.id, c.name.as_deref().unwrap_or(""), c.root_account_id, now)
                .await?;
        }
        obj.insert("frontPageTitle".into(), json!(c.front_page_title));

        mapped.push((position, idx, Value::Object(obj)));
    }

    // `mapped.sort_by { |h| h[:position] || ::CanvasSort::Last }` (stable preserve order on ties)
    mapped.sort_by(|a, b| match (a.0, b.0) {
        (Some(pa), Some(pb)) => pa.cmp(&pb).then_with(|| a.1.cmp(&b.1)),
        (Some(_), None) => std::cmp::Ordering::Less,
        (None, Some(_)) => std::cmp::Ordering::Greater,
        (None, None) => a.1.cmp(&b.1),
    });

    Ok(mapped.into_iter().map(|(_, _, v)| v).collect())
}

async fn build_card_tab_links(
    locale: &str,
    pool: &canvas_db::PgPool,
    facts: &canvas_policy::facts::Facts,
    flags: &mut crate::policy_flags::PolicyFlags<'_>,
    env: &canvas_flags::Env<'_>,
    now: chrono::NaiveDateTime,
    user_id: i64,
    c: &MenuCourseRow,
) -> Result<Vec<Value>, Fallback> {
    let content = nav_tabs::course_content(pool, c.id).await?;
    let rights_list = nav::rights::course();
    let mut rights_map = HashMap::new();
    let evaluated: Vec<(&'static str, bool)> = flags
        .settle(env, |f| {
            let p = canvas_policy::Policy::new(facts, f, now);
            let cr = &p.facts.courses[&CourseId(c.id)];
            let u = Some(UserId(user_id));
            rights_list
                .iter()
                .map(|&r| {
                    let ok = if r == "read" { true } else { p.grants(cr, u, r) };
                    (r, ok)
                })
                .collect()
        })
        .await?;
    for (r, ok) in evaluated {
        rights_map.insert(r, ok);
    }

    let config = parse_tab_configuration(c.tab_configuration.as_deref())?;
    let c_settings = Settings::parse(c.settings.as_deref());
    let cf = CourseFacts {
        id: c.id,
        config,
        course_paces: false,
        a11y_checker: false,
        ai_experiences: false,
        notebook: false,
        new_collaborations: false,
        template: c.template,
        allow_student_discussion_topics: c_settings.not_false("allow_student_discussion_topics"),
        content,
        tools: vec![],
    };
    let tabs = nav::course_tabs(&cf, &|r| rights_map.get(r).copied().unwrap_or(false));

    let mut links = Vec::new();
    for tab in tabs {
        let TabId::Builtin(tid) = tab.id else { continue };
        if !DASHBOARD_CARD_TABS.contains(&tid) {
            continue;
        }
        // `include_hidden_unused: false` hides hidden/unused tabs on dashboard cards.
        if tab.hidden || tab.unused {
            continue;
        }
        let icon = match tid {
            TAB_ANNOUNCEMENTS => "icon-announcement",
            TAB_ASSIGNMENTS => "icon-assignment",
            TAB_DISCUSSIONS => "icon-discussion",
            TAB_FILES => "icon-folder",
            _ => continue,
        };
        let mut m = Map::new();
        m.insert("css_class".into(), json!(tab.css_class));
        m.insert("icon".into(), json!(icon));
        m.insert("hidden".into(), Value::Null);
        m.insert("path".into(), json!(tab.href));
        m.insert("label".into(), json!(tab.localized_label(locale)));
        links.push(Value::Object(m));
    }
    Ok(links)
}

fn parse_tab_configuration(raw: Option<&str>) -> Result<Vec<(TabId, bool)>, Fallback> {
    let Some(s) = raw.filter(|s| !s.trim().is_empty()) else {
        return Ok(vec![]);
    };
    let parsed = crate::api::raised::yaml(s)?;
    let Some(items) = parsed.as_array() else {
        return Ok(vec![]);
    };
    let mut out = Vec::with_capacity(items.len());
    for item in items {
        let id = match item.get("id") {
            Some(Yaml::Int(n)) => TabId::Builtin(*n),
            Some(Yaml::Str(s)) => {
                if let Ok(n) = s.parse::<i64>() {
                    TabId::Builtin(n)
                } else if let Some(rest) = s.strip_prefix("context_external_tool_") {
                    match rest.parse::<i64>() {
                        Ok(n) => TabId::Tool(n),
                        Err(_) => continue,
                    }
                } else {
                    continue;
                }
            }
            _ => continue,
        };
        let hidden = item.get("hidden").and_then(Yaml::as_bool).unwrap_or(false);
        out.push((id, hidden));
    }
    Ok(out)
}
