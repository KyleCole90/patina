//! Dashboard cards, dashboard positions, course nicknames, and favorites.

use std::collections::{HashMap, HashSet};

use axum::extract::{Path, Request, State};
use axum::http::StatusCode;
use axum::response::Response;
use canvas_core::yaml::{self, Value as Yaml};
use canvas_db::dashboard_rows::{self as db, MenuCourseRow};
use canvas_db::nav_tabs;
use canvas_policy::enrollment_facts::GroupScope;
use canvas_policy::facts::{CourseState, Settings};
use canvas_policy::ids::{AccountId, CourseId, UserId};
use canvas_serializers::course::CourseArgs;
use canvas_serializers::{Need, Rows, Unported, View};
use serde_json::{Map, Value, json};

use super::{
    Outcome, Perm, ascii_natural_cmp, check_limited_access_for_students, course_friendly_name,
    decode_prefs_hash, fmt_time, parse_local_id, parse_user_param, pref_hash_get, pref_hash_set,
    read_all_nicknames, read_pref_map, require_user, role_label, ruby_array, unauthorized,
    value_to_bool,
};
use crate::AppState;
use crate::api::{self, ApiError, Call, Fallback, Page, Param};
use crate::page::nav::{
    self, CourseFacts, TAB_ANNOUNCEMENTS, TAB_ASSIGNMENTS, TAB_DISCUSSIONS, TAB_FILES, TabId,
};

const DASHBOARD_CARD_TABS: &[i64] = &[TAB_DISCUSSIONS, TAB_ASSIGNMENTS, TAB_ANNOUNCEMENTS, TAB_FILES];

// ============================================================================
// Shared menu_courses + CourseForMenuPresenter
// ============================================================================

/// Compute `User#menu_courses` (matching `app/models/user.rb:3384`).
pub(crate) async fn load_menu_courses(
    call: &Call,
    user_id: i64,
    observee_user_id: Option<i64>,
    limit_override: Option<usize>,
) -> Result<(Vec<MenuCourseRow>, HashSet<i64>), Fallback> {
    // the API callers pass no enrollment_uuid and never read the session's page state
    menu_courses(&call.ctx, user_id, observee_user_id, limit_override).await
}

/// [`load_menu_courses`] for an HTML page, which goes to Rails while the
/// session holds page state the port doesn't render.
pub(crate) async fn load_menu_courses_from_ctx(
    ctx: &crate::ctx::Ctx,
    user_id: i64,
    observee_user_id: Option<i64>,
    limit_override: Option<usize>,
) -> Result<(Vec<MenuCourseRow>, HashSet<i64>), Fallback> {
    if ctx.session.as_ref().is_some_and(|s| s.unported_page_state) {
        return Err(Fallback("session enrollment_uuid"));
    }
    menu_courses(ctx, user_id, observee_user_id, limit_override).await
}

/// `User#menu_courses(nil, observee_user:, limit:)`.
async fn menu_courses(
    ctx: &crate::ctx::Ctx,
    user_id: i64,
    observee_user_id: Option<i64>,
    limit_override: Option<usize>,
) -> Result<(Vec<MenuCourseRow>, HashSet<i64>), Fallback> {
    let pool = ctx.app.db.default_pool();
    if db::has_temporary_invitations(pool, user_id).await? {
        return Err(Fallback("temporary invitations"));
    }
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

/// Build `map_courses_for_menu(courses, opts)` JSON array.
pub(crate) async fn map_courses_for_menu(
    call: &Call,
    user_id: i64,
    courses: &[MenuCourseRow],
    fav_set: &HashSet<i64>,
    include_tabs: bool,
    pages_origin: &str,
) -> Result<Vec<Value>, Fallback> {
    map_courses_for_menu_parts(
        &call.ctx.app,
        call.ctx.domain_root_account.id,
        call.ctx.clock.now_naive(),
        pages_origin,
        user_id,
        courses,
        fav_set,
        include_tabs,
    )
    .await
}

#[allow(clippy::too_many_arguments)]
pub(crate) async fn map_courses_for_menu_parts(
    app: &AppState,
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
            if names.is_empty() {
                None
            } else {
                Some(names.join(", "))
            }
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

        let label_prefix = if c.primary_enrollment_state == "invited" {
            "invited as:"
        } else {
            "enrolled as:"
        };
        let subtitle = format!("{label_prefix} {}", role_label(c.primary_enrollment_role_name.as_deref()));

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
            let links = build_card_tab_links(pool, &facts, &mut flags, &env, now, user_id, c).await?;
            obj.insert("links".into(), Value::Array(links));
        }

        obj.insert("canChangeCoursePublishState".into(), json!(can_publish));
        obj.insert("defaultView".into(), json!(c.default_view));
        obj.insert("pagesUrl".into(), json!(format!("{origin}/courses/{}/pages", c.id)));
        // `course&.wiki` creates a missing wiki (`Wiki.wiki_for_context`)
        if c.wiki_id.is_none() {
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
        m.insert("label".into(), json!(tab.label));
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

// ============================================================================
// GET /api/v1/dashboard/dashboard_cards
// ============================================================================

pub async fn dashboard_cards(State(app): State<AppState>, req: Request) -> Response {
    let test_host = if app.test_mode {
        req.headers()
            .get("x-canvas-test-host")
            .and_then(|v| v.to_str().ok())
            .map(str::to_string)
    } else {
        None
    };
    api::serve(app, req, move |call| dashboard_cards_action(call, test_host)).await
}

async fn dashboard_cards_action(call: Call, test_host: Option<String>) -> Outcome {
    let me = match require_user(&call).await? {
        Ok(id) => id,
        Err(res) => return Ok(res),
    };
    let observee = match call.params.get("observed_user_id") {
        None => None,
        Some(raw) => {
            let obs_id: i64 = raw.trim().parse().unwrap_or(0);
            let exists = if obs_id > 0 {
                db::user_prefs(call.ctx.app.db.default_pool(), obs_id).await?.is_some()
            } else {
                false
            };
            Some(if exists { obs_id } else { me })
        }
    };
    let (courses, fav_set) = load_menu_courses(&call, me, observee, Some(50)).await?;
    let host = test_host.as_deref().unwrap_or("localhost");
    let pages_origin = format!("http://{host}");
    let json = map_courses_for_menu(&call, me, &courses, &fav_set, true, &pages_origin).await?;
    Ok(call.json(Value::Array(json)))
}

// ============================================================================
// Dashboard positions: GET / PUT /api/v1/users/:id/dashboard_positions
// ============================================================================

pub async fn get_dashboard_positions(
    State(app): State<AppState>,
    Path(id): Path<String>,
    req: Request,
) -> Response {
    api::serve(app, req, move |call| get_dashboard_positions_action(call, id)).await
}

async fn get_dashboard_positions_action(call: Call, raw_id: String) -> Outcome {
    let me = match require_user(&call).await? {
        Ok(id) => id,
        Err(res) => return Ok(res),
    };
    let target_id = parse_user_param(&raw_id, me)?;
    let pool = call.ctx.app.db.default_pool();
    let Some(user) = db::user_prefs(pool, target_id).await? else {
        return Ok(call.error(ApiError::NotFound));
    };
    let scope = GroupScope {
        users: vec![UserId(me), UserId(target_id)],
        ..GroupScope::default()
    };
    let mut perm = Perm::load(&call, &scope).await?;
    let ok = perm
        .ask(|p| p.grants(&p.facts.users[&UserId(target_id)], Some(UserId(me)), "read"))
        .await?;
    if !ok {
        return Ok(unauthorized(&call));
    }
    let prefs = decode_prefs_hash(user.preferences.as_deref())?;
    let positions = read_pref_map(pool, target_id, &prefs, "dashboard_positions").await?;
    Ok(call.json(json!({ "dashboard_positions": positions })))
}

pub async fn set_dashboard_positions(
    State(app): State<AppState>,
    Path(id): Path<String>,
    req: Request,
) -> Response {
    api::serve_json(app, req, move |call| set_dashboard_positions_action(call, id)).await
}

async fn set_dashboard_positions_action(call: Call, raw_id: String) -> Outcome {
    let me = match require_user(&call).await? {
        Ok(id) => id,
        Err(res) => return Ok(res),
    };
    let target_id = parse_user_param(&raw_id, me)?;
    let pool = call.ctx.app.db.default_pool();
    let Some(user) = db::user_prefs(pool, target_id).await? else {
        return Ok(call.error(ApiError::NotFound));
    };
    let scope = GroupScope {
        users: vec![UserId(me), UserId(target_id)],
        ..GroupScope::default()
    };
    let mut perm = Perm::load(&call, &scope).await?;
    let can_manage = perm
        .ask(|p| {
            let u = &p.facts.users[&UserId(target_id)];
            p.grants(u, Some(UserId(me)), "manage")
                || p.grants(u, Some(UserId(me)), "manage_user_details")
        })
        .await?;
    if !can_manage {
        return Ok(unauthorized(&call));
    }

    // Extract dashboard_positions hash from params (form/query or JSON).
    let incoming = extract_positions_param(&call)?;
    let mut course_ids = Vec::new();
    for key in incoming.keys() {
        if let Some(rest) = key.strip_prefix("course_") {
            let Some(cid) = crate::api::find::find_id(rest)? else {
                return Ok(call.error(ApiError::NotFound));
            };
            course_ids.push((key.clone(), cid));
        } else if key.starts_with("group_") || key.starts_with("account_") || key.starts_with("user_") {
            return Err(Fallback("non-course dashboard_positions asset"));
        } else {
            return Ok(call.error(ApiError::NotFound));
        }
    }

    // Validate all courses exist, user can read them, and positions are valid integers in [-1000, 1000].
    let cids: Vec<i64> = course_ids.iter().map(|(_, c)| *c).collect();
    let found_courses: HashSet<i64> = db::course_basic_info(pool, &cids)
        .await?
        .into_iter()
        .filter(|(_, _, _, _, _, ws)| ws != "deleted")
        .map(|(id, ..)| id)
        .collect();

    let course_scope = GroupScope {
        users: vec![UserId(me)],
        courses: found_courses.iter().copied().map(CourseId).collect(),
        ..GroupScope::default()
    };
    let mut cperm = Perm::load(&call, &course_scope).await?;

    for (key, cid) in &course_ids {
        if !found_courses.contains(cid) {
            return Ok(call.error(ApiError::NotFound));
        }
        let readable = cperm
            .ask(|p| p.grants(&p.facts.courses[&CourseId(*cid)], Some(UserId(me)), "read"))
            .await?;
        if !readable {
            return Ok(unauthorized(&call));
        }
        let val = &incoming[key];
        let pos: i64 = match val {
            Value::Number(n) => match n.as_i64() {
                Some(i) => i,
                None => {
                    return Ok(call.error(ApiError::Json(
                        StatusCode::BAD_REQUEST,
                        json!({ "message": "Invalid position provided" }),
                    )));
                }
            },
            Value::String(s) => match parse_ruby_integer(s) {
                Some(i) => i,
                None => {
                    return Ok(call.error(ApiError::Json(
                        StatusCode::BAD_REQUEST,
                        json!({ "message": "Invalid position provided" }),
                    )));
                }
            },
            // `Integer(val)` raises `TypeError` (not the rescued `ArgumentError`)
            other => {
                let class = match other {
                    Value::Array(_) => "Array",
                    Value::Object(_) => "ActionController::Parameters",
                    Value::Bool(true) => "true",
                    Value::Bool(false) => "false",
                    _ => "nil",
                };
                return Err(Fallback::raised("TypeError", format!("can't convert {class} into Integer")));
            }
        };
        if pos.abs() > 1_000 {
            return Ok(call.error(ApiError::Json(
                StatusCode::BAD_REQUEST,
                json!({
                    "message": format!("Position {pos} is too high. Your dashboard cards can probably be sorted with numbers 1-5, you could even use a 0.")
                }),
            )));
        }
    }

    let mut prefs = decode_prefs_hash(user.preferences.as_deref())?;
    let mut merged = read_pref_map(pool, target_id, &prefs, "dashboard_positions").await?;
    for (k, v) in incoming {
        merged.insert(k, v);
    }

    let yaml_entries: Vec<(Yaml, Yaml)> = merged
        .iter()
        .map(|(k, v)| {
            let yv = match v {
                Value::Number(n) => Yaml::Int(n.as_i64().unwrap_or(0)),
                Value::String(s) => Yaml::Str(s.clone()),
                _ => Yaml::Nil,
            };
            (Yaml::Str(k.clone()), yv)
        })
        .collect();
    let encoded = yaml::encode(&Yaml::Hash(yaml_entries));
    let now = call.ctx.clock.now_naive();
    if merged.is_empty() {
        pref_hash_set(&mut prefs, "dashboard_positions", Yaml::Hash(vec![]));
        db::update_user_preferences(pool, target_id, &yaml::encode(&Yaml::Hash(prefs)), now).await?;
    } else {
        db::upsert_pref_value(pool, target_id, "dashboard_positions", None, &encoded).await?;
        let needs_ext = !matches!(
            pref_hash_get(&prefs, "dashboard_positions"),
            Some(Yaml::Symbol(s)) if s == "external"
        );
        if needs_ext {
            pref_hash_set(&mut prefs, "dashboard_positions", Yaml::Symbol("external".into()));
            db::update_user_preferences(pool, target_id, &yaml::encode(&Yaml::Hash(prefs)), now).await?;
        }
    }

    Ok(call.json(json!({ "dashboard_positions": merged })))
}

fn extract_positions_param(call: &Call) -> Result<Map<String, Value>, Fallback> {
    let h = match call.params.value("dashboard_positions") {
        Some(Param::Hash(h)) => h,
        None | Some(Param::Null) => return Err(Fallback::nil_method("each")),
        Some(other) => return Err(Fallback::no_method_on("each", other)),
    };

    let mut out = Map::new();
    for (k, v) in h {
        let jv = match v {
            Param::Str(s) => Value::String(s.clone()),
            Param::Num(s) => match s.parse::<i64>() {
                Ok(n) => Value::Number(n.into()),
                Err(_) => Value::String(s.clone()),
            },
            // kept for `Integer(val)`'s `TypeError` at this key's turn
            Param::List(_) => Value::Array(vec![]),
            Param::Hash(_) => Value::Object(Map::new()),
            Param::Null => Value::Null,
            Param::Bool(b) => Value::Bool(*b),
        };
        out.insert(k.clone(), jv);
    }
    Ok(out)
}

fn parse_ruby_integer(s: &str) -> Option<i64> {
    let s = s.trim();
    if s.is_empty() {
        return None;
    }
    // Ruby's Integer("08") raises ArgumentError, handle normal base-10 ints.
    let (neg, digits) = if let Some(rest) = s.strip_prefix('-') {
        (true, rest)
    } else if let Some(rest) = s.strip_prefix('+') {
        (false, rest)
    } else {
        (false, s)
    };
    if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    if digits.len() > 1 && digits.starts_with('0') {
        return None;
    }
    let n: i64 = digits.parse().ok()?;
    Some(if neg { -n } else { n })
}

// ============================================================================
// Course Nicknames: index, show, update, delete, clear
// ============================================================================

pub async fn nicknames_index(State(app): State<AppState>, req: Request) -> Response {
    api::serve(app, req, nicknames_index_action).await
}

async fn nicknames_index_action(call: Call) -> Outcome {
    let me = match require_user(&call).await? {
        Ok(id) => id,
        Err(res) => return Ok(res),
    };
    let pool = call.ctx.app.db.default_pool();
    let rows = db::list_pref_values(pool, me, "course_nicknames").await?;
    let Some(page) = Page::from_params(&call.params, rows.len()) else {
        return Ok(call.error(ApiError::NotFound));
    };
    let slice = page.slice(&rows);
    let mut parsed = Vec::with_capacity(slice.len());
    let mut cids = Vec::with_capacity(slice.len());
    for row in slice {
        let Some(sk) = row.sub_key.as_deref() else { continue };
        let Ok(cid) = sk.trim_matches('"').parse::<i64>() else {
            continue;
        };
        let val = match row.value.as_deref().filter(|v| !v.trim().is_empty()) {
            Some(raw) => match crate::api::raised::yaml(raw)? {
                Yaml::Nil => None,
                other => Some(crate::api::raised::yaml_as_json(&other)?),
            },
            None => None,
        };
        if let Some(nick) = val {
            cids.push(cid);
            parsed.push((cid, nick));
        }
    }
    let names: HashMap<i64, Option<String>> = db::course_names(pool, &cids).await?.into_iter().collect();
    let items: Vec<Value> = parsed
        .into_iter()
        .filter_map(|(cid, nick)| {
            let name = names.get(&cid)?;
            Some(json!({ "course_id": cid, "name": name, "nickname": nick }))
        })
        .collect();
    let base = format!("{}/api/v1/users/self/course_nicknames", call.origin);
    let link = page.link_header(&base, &call.params);
    Ok(api::with_link(call.json(Value::Array(items)), &link))
}

pub async fn nicknames_show(
    State(app): State<AppState>,
    Path(course_id): Path<String>,
    req: Request,
) -> Response {
    api::serve(app, req, move |call| nicknames_show_action(call, course_id)).await
}

async fn nicknames_show_action(call: Call, raw_cid: String) -> Outcome {
    let me = match require_user(&call).await? {
        Ok(id) => id,
        Err(res) => return Ok(res),
    };
    let cid = parse_local_id(&raw_cid)?;
    let pool = call.ctx.app.db.default_pool();
    let Some((_, name, _, _, _, ws)) = db::course_basic_info(pool, &[cid]).await?.pop() else {
        return Ok(call.error(ApiError::NotFound));
    };
    if ws == "deleted" {
        return Ok(call.error(ApiError::NotFound));
    }
    let scope = GroupScope {
        users: vec![UserId(me)],
        courses: vec![CourseId(cid)],
        ..GroupScope::default()
    };
    let mut perm = Perm::load(&call, &scope).await?;
    let can_read = perm
        .ask(|p| p.grants(&p.facts.courses[&CourseId(cid)], Some(UserId(me)), "read"))
        .await?;
    if !can_read {
        return Ok(unauthorized(&call));
    }
    let user = db::user_prefs(pool, me).await?.ok_or(Fallback::NOT_FOUND)?;
    let prefs = decode_prefs_hash(user.preferences.as_deref())?;
    let nicks = read_all_nicknames(pool, me, &prefs).await?;
    let nick = nicks.get(&cid).cloned();
    Ok(call.json(json!({ "course_id": cid, "name": name, "nickname": nick })))
}

pub async fn nicknames_update(
    State(app): State<AppState>,
    Path(course_id): Path<String>,
    req: Request,
) -> Response {
    api::serve_json(app, req, move |call| nicknames_update_action(call, course_id)).await
}

async fn nicknames_update_action(call: Call, raw_cid: String) -> Outcome {
    let me = match require_user(&call).await? {
        Ok(id) => id,
        Err(res) => return Ok(res),
    };
    if let Some(res) = check_limited_access_for_students(&call, me).await? {
        return Ok(res);
    }
    let cid = parse_local_id(&raw_cid)?;
    let pool = call.ctx.app.db.default_pool();
    let Some((_, name, _, _, _, ws)) = db::course_basic_info(pool, &[cid]).await?.pop() else {
        return Ok(call.error(ApiError::NotFound));
    };
    if ws == "deleted" {
        return Ok(call.error(ApiError::NotFound));
    }
    let scope = GroupScope {
        users: vec![UserId(me)],
        courses: vec![CourseId(cid)],
        ..GroupScope::default()
    };
    let mut perm = Perm::load(&call, &scope).await?;
    let can_read = perm
        .ask(|p| p.grants(&p.facts.courses[&CourseId(cid)], Some(UserId(me)), "read"))
        .await?;
    if !can_read {
        return Ok(unauthorized(&call));
    }

    let nick = call.params.get("nickname").map(str::to_string);
    let Some(nick) = nick.filter(|s| !s.trim().is_empty()) else {
        return Ok(call.error(ApiError::Json(
            StatusCode::BAD_REQUEST,
            json!({ "message": "missing nickname" }),
        )));
    };
    if nick.chars().count() >= 60 {
        return Ok(call.error(ApiError::Json(
            StatusCode::BAD_REQUEST,
            json!({ "message": "nickname too long" }),
        )));
    }

    let sub_key = cid.to_string();
    let encoded_val = yaml::encode(&Yaml::Str(nick.clone()));
    db::upsert_pref_value(pool, me, "course_nicknames", Some(&sub_key), &encoded_val).await?;

    let user = db::user_prefs(pool, me).await?.ok_or(crate::api::Fallback::AFTER_WRITE)?;
    let mut prefs = decode_prefs_hash(user.preferences.as_deref())?;
    let is_ext = matches!(
        pref_hash_get(&prefs, "course_nicknames"),
        Some(Yaml::Symbol(s)) if s == "external"
    );
    if !is_ext {
        pref_hash_set(&mut prefs, "course_nicknames", Yaml::Symbol("external".into()));
        db::update_user_preferences(
            pool,
            me,
            &yaml::encode(&Yaml::Hash(prefs)),
            call.ctx.clock.now_naive(),
        )
        .await?;
    }

    Ok(call.json(json!({ "course_id": cid, "name": name, "nickname": nick })))
}

pub async fn nicknames_delete(
    State(app): State<AppState>,
    Path(course_id): Path<String>,
    req: Request,
) -> Response {
    api::serve(app, req, move |call| nicknames_delete_action(call, course_id)).await
}

async fn nicknames_delete_action(call: Call, raw_cid: String) -> Outcome {
    let me = match require_user(&call).await? {
        Ok(id) => id,
        Err(res) => return Ok(res),
    };
    if let Some(res) = check_limited_access_for_students(&call, me).await? {
        return Ok(res);
    }
    let cid = parse_local_id(&raw_cid)?;
    let pool = call.ctx.app.db.default_pool();
    let Some((_, name, _, _, _, ws)) = db::course_basic_info(pool, &[cid]).await?.pop() else {
        return Ok(call.error(ApiError::NotFound));
    };
    if ws == "deleted" {
        return Ok(call.error(ApiError::NotFound));
    }
    let user = db::user_prefs(pool, me).await?.ok_or(Fallback::NOT_FOUND)?;
    let mut prefs = decode_prefs_hash(user.preferences.as_deref())?;
    let nicks = read_all_nicknames(pool, me, &prefs).await?;
    if !nicks.contains_key(&cid) {
        return Ok(call.error(ApiError::Json(
            StatusCode::NOT_FOUND,
            json!({ "message": "no nickname exists for course" }),
        )));
    }
    let sub_key = cid.to_string();
    db::delete_pref_value(pool, me, "course_nicknames", Some(&sub_key)).await?;
    let is_ext = matches!(
        pref_hash_get(&prefs, "course_nicknames"),
        Some(Yaml::Symbol(s)) if s == "external"
    );
    if !is_ext {
        pref_hash_set(&mut prefs, "course_nicknames", Yaml::Symbol("external".into()));
        db::update_user_preferences(
            pool,
            me,
            &yaml::encode(&Yaml::Hash(prefs)),
            call.ctx.clock.now_naive(),
        )
        .await?;
    }
    Ok(call.json(json!({ "course_id": cid, "name": name, "nickname": Value::Null })))
}

pub async fn nicknames_clear(State(app): State<AppState>, req: Request) -> Response {
    api::serve(app, req, nicknames_clear_action).await
}

async fn nicknames_clear_action(call: Call) -> Outcome {
    let me = match require_user(&call).await? {
        Ok(id) => id,
        Err(res) => return Ok(res),
    };
    if let Some(res) = check_limited_access_for_students(&call, me).await? {
        return Ok(res);
    }
    let pool = call.ctx.app.db.default_pool();
    db::delete_all_pref_values(pool, me, "course_nicknames").await?;
    let user = db::user_prefs(pool, me).await?.ok_or(crate::api::Fallback::AFTER_WRITE)?;
    let mut prefs = decode_prefs_hash(user.preferences.as_deref())?;
    pref_hash_set(&mut prefs, "course_nicknames", Yaml::Hash(vec![]));
    db::update_user_preferences(
        pool,
        me,
        &yaml::encode(&Yaml::Hash(prefs)),
        call.ctx.clock.now_naive(),
    )
    .await?;
    Ok(call.json(json!({ "message": "OK" })))
}

// ============================================================================
// Favorites: courses & groups
// ============================================================================

pub async fn list_favorite_courses(State(app): State<AppState>, req: Request) -> Response {
    api::serve(app, req, list_favorite_courses_action).await
}

async fn list_favorite_courses_action(call: Call) -> Outcome {
    let me = match require_user(&call).await? {
        Ok(id) => id,
        Err(res) => return Ok(res),
    };
    let pool = call.ctx.app.db.default_pool();
    let observee = match call.params.get("observed_user_id") {
        None => None,
        Some(raw) => {
            let obs_id: i64 = raw.trim().parse().unwrap_or(0);
            let exists = if obs_id > 0 {
                db::user_prefs(pool, obs_id).await?.is_some()
            } else {
                false
            };
            Some(if exists { obs_id } else { me })
        }
    };

    let (mut courses, _) = load_menu_courses(&call, me, observee, None).await?;
    if !courses.is_empty() && value_to_bool(&call.params, "exclude_blueprint_courses") {
        let cids: Vec<i64> = courses.iter().map(|c| c.id).collect();
        let bps: HashSet<i64> = db::blueprint_course_ids(pool, &cids).await?.into_iter().collect();
        courses.retain(|c| !bps.contains(&c.id));
    }

    if courses.is_empty() {
        return Ok(call.json(json!([])));
    }

    let includes = ruby_array(&call.params, "include");
    let excludes = ruby_array(&call.params, "exclude");
    let exclude_enrollments = excludes.iter().any(|s| s == "enrollments");
    let include_observed = includes.iter().any(|s| s == "observed_users");

    if call.params.get("sort") == Some("nickname") {
        let user = db::user_prefs(pool, me).await?.ok_or(Fallback::NOT_FOUND)?;
        let prefs = decode_prefs_hash(user.preferences.as_deref())?;
        let nicks = read_all_nicknames(pool, me, &prefs).await?;
        courses.sort_by(|a, b| {
            let na = nicks
                .get(&a.id)
                .map(String::as_str)
                .unwrap_or(a.name.as_deref().unwrap_or(""));
            let nb = nicks
                .get(&b.id)
                .map(String::as_str)
                .unwrap_or(b.name.as_deref().unwrap_or(""));
            a.primary_enrollment_rank
                .cmp(&b.primary_enrollment_rank)
                .then_with(|| ascii_natural_cmp(na, nb))
        });
    }

    let cids: Vec<i64> = courses.iter().map(|c| c.id).collect();
    let mut enrollments_by_course: HashMap<i64, Vec<i64>> = HashMap::new();
    let mut all_enrollment_ids = Vec::new();
    if !exclude_enrollments {
        let mut has_assigned_observer: HashSet<i64> = HashSet::new();
        for (eid, cid, etype, assoc) in db::user_current_enrollments_in_courses(pool, me, &cids).await? {
            if etype == "ObserverEnrollment" && assoc.is_some() {
                has_assigned_observer.insert(cid);
            }
            enrollments_by_course.entry(cid).or_default().push(eid);
            all_enrollment_ids.push(eid);
        }
        if include_observed && !has_assigned_observer.is_empty() {
            let obs_cids: Vec<i64> = has_assigned_observer.into_iter().collect();
            for (eid, cid) in db::observed_enrollments_for_courses(pool, &obs_cids, me).await? {
                enrollments_by_course.entry(cid).or_default().push(eid);
                all_enrollment_ids.push(eid);
            }
        }
    }

    let need = Need {
        course_json: cids.clone(),
        enrollments: all_enrollment_ids,
        viewer: Some(me),
        ..Need::default()
    };
    let rows = Rows::load(pool, &need, call.ctx.domain_root_account.id).await?;
    let scope = rows.policy_scope(Some(me), call.ctx.domain_root_account.id);
    let mut perm = Perm::load(&call, &scope).await?;
    let serialized: Result<Vec<Value>, Unported> = perm
        .ask(|p| {
            let view = View {
                p,
                rows: &rows,
                viewer: Some(me),
                domain_root: call.ctx.domain_root_account.id,
                origin: &call.origin,
            };
            courses
                .iter()
                .map(|c| {
                    let enr = if exclude_enrollments {
                        None
                    } else {
                        Some(enrollments_by_course.get(&c.id).map(Vec::as_slice).unwrap_or(&[]))
                    };
                    let mut obj = view.course_json(&CourseArgs {
                        course: c.id,
                        includes: &includes,
                        enrollments: enr,
                        prefer_friendly_name: true,
                    })?;
                    let c_tz_none = rows
                        .course_details
                        .get(&c.id)
                        .is_none_or(|cd| cd.time_zone.is_none());
                    let root_tz_none = rows
                        .account_details
                        .get(&c.root_account_id)
                        .is_none_or(|ad| ad.default_time_zone.is_none());
                    if c_tz_none && root_tz_none {
                        obj.insert("time_zone".into(), json!("Etc/UTC"));
                    }
                    Ok(Value::Object(obj))
                })
                .collect()
        })
        .await?;
    Ok(call.json(Value::Array(serialized?)))
}

pub async fn add_favorite_course(
    State(app): State<AppState>,
    Path(id): Path<String>,
    req: Request,
) -> Response {
    api::serve(app, req, move |call| add_favorite_course_action(call, id)).await
}

async fn add_favorite_course_action(call: Call, raw_id: String) -> Outcome {
    let me = match require_user(&call).await? {
        Ok(id) => id,
        Err(res) => return Ok(res),
    };
    let cid = parse_local_id(&raw_id)?;
    let pool = call.ctx.app.db.default_pool();
    let Some((_, _, _, _, root_account_id, ws)) = db::course_basic_info(pool, &[cid]).await?.pop() else {
        return Ok(call.error(ApiError::NotFound));
    };
    if ws == "deleted" {
        return Ok(call.error(ApiError::NotFound));
    }
    let now = call.ctx.clock.now_naive();
    let fav = db::create_or_find_favorite(pool, me, "Course", cid, root_account_id, now).await?;
    db::touch_user(pool, me, now).await?;
    Ok(call.json(json!({ "context_id": fav.context_id, "context_type": fav.context_type })))
}

pub async fn remove_favorite_course(
    State(app): State<AppState>,
    Path(id): Path<String>,
    req: Request,
) -> Response {
    api::serve(app, req, move |call| remove_favorite_course_action(call, id)).await
}

async fn remove_favorite_course_action(call: Call, raw_id: String) -> Outcome {
    let me = match require_user(&call).await? {
        Ok(id) => id,
        Err(res) => return Ok(res),
    };
    let pool = call.ctx.app.db.default_pool();
    let now = call.ctx.clock.now_naive();
    // before_action :check_defaults
    if !db::has_any_favorites(pool, me).await? {
        let (menu, _) = load_menu_courses(&call, me, None, None).await?;
        for c in menu {
            let _ = db::create_or_find_favorite(pool, me, "Course", c.id, c.root_account_id, now).await?;
        }
    }
    let cid = parse_local_id(&raw_id)?;
    let Some((_, _, _, _, _, ws)) = db::course_basic_info(pool, &[cid]).await?.pop() else {
        return Ok(call.error(ApiError::NotFound));
    };
    if ws == "deleted" {
        return Ok(call.error(ApiError::NotFound));
    }
    let res = if let Some(fav) = db::find_favorite(pool, me, "Course", cid).await? {
        db::delete_favorite(pool, fav.id).await?;
        json!({ "context_id": fav.context_id, "context_type": fav.context_type })
    } else {
        json!({})
    };
    db::touch_user(pool, me, now).await?;
    Ok(call.json(res))
}

pub async fn reset_course_favorites(State(app): State<AppState>, req: Request) -> Response {
    api::serve(app, req, reset_course_favorites_action).await
}

async fn reset_course_favorites_action(call: Call) -> Outcome {
    let me = match require_user(&call).await? {
        Ok(id) => id,
        Err(res) => return Ok(res),
    };
    let pool = call.ctx.app.db.default_pool();
    db::delete_favorites_by_type(pool, me, "Course").await?;
    db::touch_user(pool, me, call.ctx.clock.now_naive()).await?;
    Ok(call.json(json!({ "status": "ok" })))
}

pub async fn list_favorite_groups(State(app): State<AppState>, req: Request) -> Response {
    api::serve(app, req, list_favorite_groups_action).await
}

async fn list_favorite_groups_action(call: Call) -> Outcome {
    let me = match require_user(&call).await? {
        Ok(id) => id,
        Err(res) => return Ok(res),
    };
    let pool = call.ctx.app.db.default_pool();
    let fav_ids = db::favorite_context_ids(pool, me, "Group").await?;
    let fav_groups = if fav_ids.is_empty() {
        vec![]
    } else {
        db::user_active_groups(pool, me, Some(&fav_ids)).await?
    };
    let groups = if !fav_groups.is_empty() {
        fav_groups
    } else {
        db::user_active_groups(pool, me, None).await?
    };
    if groups.is_empty() {
        return Ok(call.json(json!([])));
    }
    if groups
        .iter()
        .any(|g| g.avatar_attachment_id.is_some() || g.leader_id.is_some())
    {
        return Err(Fallback("group avatar or leader"));
    }

    let gids: Vec<i64> = groups.iter().map(|g| g.id).collect();
    let members: HashMap<i64, i64> = db::group_members_counts(pool, &gids).await?.into_iter().collect();
    let has_sub: HashSet<i64> = db::group_has_submissions(pool, &gids).await?.into_iter().collect();
    let cat_ids: Vec<i64> = groups.iter().filter_map(|g| g.group_category_id).collect();
    let cat_roles: HashMap<i64, Option<String>> =
        db::group_category_roles(pool, &cat_ids).await?.into_iter().collect();

    let course_ids: Vec<i64> = groups
        .iter()
        .filter(|g| g.context_type == "Course")
        .map(|g| g.context_id)
        .collect();
    let account_ids: Vec<i64> = groups
        .iter()
        .filter(|g| g.context_type == "Account")
        .map(|g| g.context_id)
        .chain(groups.iter().map(|g| g.root_account_id))
        .collect();
    let c_info: HashMap<i64, (Option<String>, String)> = db::course_basic_info(pool, &course_ids)
        .await?
        .into_iter()
        .map(|(id, name, _, _, _, ws)| (id, (name, ws)))
        .collect();
    let a_names: HashMap<i64, Option<String>> =
        db::account_names(pool, &account_ids).await?.into_iter().collect();

    let scope = GroupScope {
        users: vec![UserId(me)],
        courses: course_ids.iter().copied().map(CourseId).collect(),
        accounts: account_ids.iter().copied().map(AccountId).collect(),
        ..GroupScope::default()
    };
    let mut perm = Perm::load(&call, &scope).await?;
    let mut out = Vec::with_capacity(groups.len());
    for g in &groups {
        // Check section restrictions on course context (rare; fallback if user has limited section).
        let (read_sis, manage_sis, concluded) = perm
            .ask(|p| {
                let ra = p.account(AccountId(g.root_account_id));
                let u = Some(UserId(me));
                let r_sis = p.grants(ra, u, "read_sis") || p.grants(ra, u, "manage_sis");
                let m_sis = p.grants(ra, u, "manage_sis");
                let conc = if g.context_type == "Course" {
                    p.facts.courses.get(&CourseId(g.context_id)).is_none_or(|cr| {
                        cr.state == CourseState::Deleted
                            || cr.state == CourseState::Completed
                            || {
                                let end = if cr.restrict_to_dates && cr.conclude_at.is_some() {
                                    cr.conclude_at
                                } else {
                                    cr.term.and_then(|t| p.facts.terms.get(&t)).and_then(|t| t.end_at)
                                };
                                end.is_some_and(|e| e < p.now())
                            }
                    })
                } else {
                    false
                };
                (r_sis, m_sis, conc)
            })
            .await?;
        let mut m = Map::new();
        m.insert("id".into(), json!(g.id));
        m.insert("name".into(), json!(g.name));
        m.insert("description".into(), json!(g.description));
        m.insert("is_public".into(), json!(g.is_public.unwrap_or(false)));
        m.insert("join_level".into(), json!(g.join_level));
        m.insert("group_category_id".into(), json!(g.group_category_id));
        m.insert("max_membership".into(), json!(g.max_membership));
        m.insert("created_at".into(), json!(fmt_time(g.created_at)));
        m.insert("members_count".into(), json!(members.get(&g.id).copied().unwrap_or(0)));
        m.insert("storage_quota_mb".into(), json!(g.storage_quota.unwrap_or(52_428_800) / 1_048_576));
        m.insert("context_type".into(), json!(g.context_type));
        if g.context_type == "Course" {
            m.insert("course_id".into(), json!(g.context_id));
            let cname = c_info.get(&g.context_id).and_then(|(n, _)| n.clone());
            m.insert("context_name".into(), json!(cname));
        } else if g.context_type == "Account" {
            m.insert("account_id".into(), json!(g.context_id));
            let aname = a_names.get(&g.context_id).cloned().flatten();
            m.insert("context_name".into(), json!(aname));
        } else {
            if g.context_type == "User" {
                m.insert("user_id".into(), json!(g.context_id));
            }
            m.insert("context_name".into(), Value::Null);
        }
        m.insert("avatar_url".into(), Value::Null);
        let role = g
            .group_category_id
            .and_then(|cid| cat_roles.get(&cid).cloned().flatten());
        m.insert("role".into(), json!(role));
        m.insert("leader".into(), Value::Null);
        if read_sis {
            m.insert("sis_group_id".into(), json!(g.sis_source_id));
        }
        if manage_sis {
            m.insert("sis_import_id".into(), json!(g.sis_batch_id));
        }
        m.insert("has_submission".into(), json!(has_sub.contains(&g.id)));
        m.insert("concluded".into(), json!(concluded));
        m.insert("non_collaborative".into(), json!(g.non_collaborative));
        out.push(Value::Object(m));
    }
    Ok(call.json(Value::Array(out)))
}

pub async fn add_favorite_groups(
    State(app): State<AppState>,
    Path(id): Path<String>,
    req: Request,
) -> Response {
    api::serve(app, req, move |call| add_favorite_groups_action(call, id)).await
}

async fn add_favorite_groups_action(call: Call, raw_id: String) -> Outcome {
    let me = match require_user(&call).await? {
        Ok(id) => id,
        Err(res) => return Ok(res),
    };
    let gid = parse_local_id(&raw_id)?;
    let pool = call.ctx.app.db.default_pool();
    let Some(group) = db::find_group(pool, gid).await? else {
        return Ok(call.error(ApiError::NotFound));
    };
    let now = call.ctx.clock.now_naive();
    let fav = db::create_or_find_favorite(pool, me, "Group", gid, group.root_account_id, now).await?;
    db::touch_user(pool, me, now).await?;
    Ok(call.json(json!({ "context_id": fav.context_id, "context_type": fav.context_type })))
}

pub async fn remove_favorite_groups(
    State(app): State<AppState>,
    Path(id): Path<String>,
    req: Request,
) -> Response {
    api::serve(app, req, move |call| remove_favorite_groups_action(call, id)).await
}

async fn remove_favorite_groups_action(call: Call, raw_id: String) -> Outcome {
    let me = match require_user(&call).await? {
        Ok(id) => id,
        Err(res) => return Ok(res),
    };
    let gid = parse_local_id(&raw_id)?;
    let pool = call.ctx.app.db.default_pool();
    let Some(_) = db::find_group(pool, gid).await? else {
        return Ok(call.error(ApiError::NotFound));
    };
    let res = if let Some(fav) = db::find_favorite(pool, me, "Group", gid).await? {
        db::delete_favorite(pool, fav.id).await?;
        json!({ "context_id": fav.context_id, "context_type": fav.context_type })
    } else {
        json!({})
    };
    Ok(call.json(res))
}

pub async fn reset_groups_favorites(State(app): State<AppState>, req: Request) -> Response {
    api::serve(app, req, reset_groups_favorites_action).await
}

async fn reset_groups_favorites_action(call: Call) -> Outcome {
    let me = match require_user(&call).await? {
        Ok(id) => id,
        Err(res) => return Ok(res),
    };
    let pool = call.ctx.app.db.default_pool();
    db::delete_favorites_by_type(pool, me, "Group").await?;
    Ok(call.json(json!({ "status": "ok" })))
}
