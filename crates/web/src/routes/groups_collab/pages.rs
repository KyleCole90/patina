//! HTML page handlers for `groups-collab`.
//!
//! `GET /courses/{course_id}/groups` and `GET /accounts/{account_id}/groups`
//! render on `CourseShell` / `AccountShell` (`groups/context_manage_groups` and
//! `groups/context_groups`). Other HTML views and web-form actions fall back to
//! Rails with named reasons.

use std::collections::HashMap;

use axum::extract::{Path, Request, State};
use axum::response::{IntoResponse, Response};
use canvas_db::feature_flags::ContextRef;
use canvas_db::groups_collab_store::{self as gdb, GroupCategoryRow};
use canvas_flags::{Env as FlagEnv, Target};
use canvas_policy::enrollment_facts::load_groups;
use canvas_policy::ids::AccountId;
use canvas_policy::Policy;
use canvas_serializers::group::{
    GroupJsonOpts, GroupNeed, GroupRows, group_category_json, group_category_row_json, group_json,
};
use canvas_serializers::{Rows, Unported, View};
use serde_json::{Map, Value, json};

use crate::AppState;
use crate::api::Fallback;
use crate::page::nav::{self, TabId, esc};
use crate::page::{self, AccountShell, CourseShell, Crumb, GroupShell, Owner, Page, Req, Shell};
use crate::policy_flags::PolicyFlags;

pub async fn course_groups_html(
    State(app): State<AppState>,
    Path(course_id): Path<String>,
    req: Request,
) -> Response {
    let headers = req.headers().clone();
    page::serve(app, req, move |req| course_groups_page(req, course_id, headers)).await
}

async fn course_groups_page(mut req: Req, raw_course: String, headers: axum::http::HeaderMap) -> Result<Response, Fallback> {
    let course_id = match super::before::page_context(&req, super::before::Kind::Course, &raw_course, &headers).await? {
        Ok(id) => id,
        Err(res) => return Ok(res),
    };
    let collab_state = CollabState::from_params(&req.params);

    req.ctx.localized = true;
    let shell = Shell::load_k5(&req).await?;
    let extra = &[
        "read_roster",
        "read_as_admin",
        "manage_groups_add",
        "manage_groups_manage",
        "manage_groups_delete",
        "view_group_pages",
        "participate_as_student",
        "manage_tags_add",
        "manage_tags_manage",
        "manage_tags_delete",
    ];
    let ctx = CourseShell::load_k5(&req, &shell, course_id, extra).await?;
    if ctx.can("read_roster") {
        check_html_filter(&req)?;
    }
    let can_tags = super::GRANULAR_MANAGE_TAGS.iter().any(|r| ctx.can(r));
    if !ctx.can("read_roster") || (collab_state == CollabState::NonCollaborative && !can_tags) {
        // the `collaboration_state` refusal comes after `page_has_instui_topnav`'s `js_env`
        let js_env_from_view = !ctx.can("read_roster") || !shell.flag(Owner::Root, "instui_nav");
        return crate::routes::discussions::pages::render_course_unauthorized(
            &req,
            &shell,
            ctx,
            &headers,
            crate::routes::discussions::pages::CourseUnauthOpts { js_env_from_view, ..Default::default() },
        )
        .await;
    }
    let people_enabled = ctx
        .tabs()
        .iter()
        .any(|t| t.id == TabId::Builtin(nav::TAB_PEOPLE));
    // `tab_enabled?(TAB_PEOPLE)`: with `read_roster`, `tabs_available` drops
    // People only when the course hid it from a non-staff viewer. The nav
    // list also drops it for a template course (`AvailableSectionTabs`),
    // which `tabs_available` keeps.
    if !people_enabled {
        use crate::page::nav::rights::{GRANULAR_MANAGE_COURSE_CONTENT, GRANULAR_MANAGE_USER};
        let staff = ctx.can("read_as_admin")
            || GRANULAR_MANAGE_COURSE_CONTENT.iter().chain(GRANULAR_MANAGE_USER).any(|r| ctx.can(r));
        if ctx.tab_hidden(nav::TAB_PEOPLE) && !staff {
            return crate::routes::discussions::pages::redirect_course_tab_disabled(&req, &headers, &shell.base_url, course_id);
        }
    }

    let pool = req.ctx.app.db.default_pool();
    let me = shell.user.id;
    let course = gdb::find_course(pool, course_id)
        .await?
        .ok_or(Fallback::NOT_FOUND)?;
    let course_name = course.name.clone().unwrap_or_default();

    let can_manage_any = ctx.can("manage_groups_add")
        || ctx.can("manage_groups_manage")
        || ctx.can("manage_groups_delete");

    let mut env = Map::new();
    if ctx.can("read_as_admin") {
        let chain = canvas_db::page_env_store::account_chain_settings(pool, course.account_id).await?;
        let ids: Vec<_> = chain.iter().map(|a| a.id).collect();
        page::env_helpers::insert_student_context_cards_js_env(
            &mut env,
            pool,
            &shell.base_url,
            page::rce::ToolContext::Course(course_id),
            &ids,
            |r| ctx.try_can(r),
            ctx.analytics_2,
        )
        .await?;
    }

    let l = shell.locale.as_str();
    let crumbs = vec![
        Crumb::link(
            crate::i18n::t(l, "crumbs.people", "People", &[]),
            format!("/courses/{course_id}/users"),
        ),
        Crumb::link(
            crate::i18n::t(l, "crumbs.groups", "Groups", &[]),
            format!("/courses/{course_id}/groups"),
        ),
    ];

    let title_prefix = if can_manage_any {
        crate::i18n::t(l, "groups.context_manage_groups.page_title", "Course Groups", &[])
    } else {
        crate::i18n::t(l, "groups.context_groups.page_title", "Course Groups", &[])
    };
    let title = crate::i18n::join_title(l, &[&title_prefix, &course_name]);
    let k5_nick = if ctx.elementary_subject() {
        let friendly = canvas_policy::facts::Settings::parse(course.settings.as_deref())
            .str("alt_name")
            .filter(|s| !s.is_empty())
            .map(str::to_string);
        match friendly {
            Some(f) => Some(f),
            None => canvas_db::courses_rows::course_nickname_for_user(pool, me, course_id).await?,
        }
    } else {
        None
    };
    let display_name = k5_nick.clone().unwrap_or_else(|| course_name.clone());

    let mut page_spec = if can_manage_any {
        let categories =
            gdb::list_context_group_categories_for_html(pool, "Course", course_id, collab_state.non_collaborative(can_tags))
                .await?;
        let uncategorized = gdb::list_uncategorized_groups(pool, "Course", course_id).await?;
        let cats_json = serialize_manage_categories(
            &req,
            &shell,
            "Course",
            course_id,
            course.root_account_id,
            &categories,
            &uncategorized,
        )
        .await?;

        let mut js_perms = Map::new();
        js_perms.insert("can_add_groups".into(), json!(ctx.can("manage_groups_add")));
        js_perms.insert("can_manage_groups".into(), json!(ctx.can("manage_groups_manage")));
        js_perms.insert("can_delete_groups".into(), json!(ctx.can("manage_groups_delete")));

        env.insert("group_categories".into(), Value::Array(cats_json));
        env.insert("group_user_type".into(), json!("student"));
        env.insert("allow_self_signup".into(), json!(true));
        env.insert("context_class_name".into(), json!("Course"));
        env.insert("permissions".into(), Value::Object(js_perms));

        let student_section_count = gdb::count_student_sections_in_course(pool, course_id).await?;
        let deadline_flag =
            flag_enabled(&req, &shell, ContextRef::Account(course.account_id), "self_signup_deadline")
                .await?;
        env.insert("student_section_count".into(), json!(student_section_count));
        env.insert("self_signup_deadline_enabled".into(), json!(deadline_flag));

        ctx.page_with_k5_mode(
            &shell,
            Page {
                title: Some(title),
                js_bundles: vec!["manage_groups"],
                env,
                crumbs,
                active_tab: Some("people".into()),
                instui_topnav: true,
                ..Page::default()
            },
            display_name,
        )
    } else {
        // `context_groups.html.erb` for Course (always renders React/Backbone `js_bundle :groups`)
        let allow_student_groups = course.allow_student_organized_groups.unwrap_or(false)
            && (ctx.can("participate_as_student") || ctx.can("manage_groups_add"));
        env.insert("course_id".into(), json!(course_id));
        env.insert(
            "STUDENT_CAN_ORGANIZE_GROUPS_FOR_COURSE".into(),
            json!(allow_student_groups),
        );
        env.insert("CAN_VIEW_PAGES".into(), json!(ctx.can("view_group_pages")));
        let _ = me;

        ctx.page_with_k5_mode(
            &shell,
            Page {
                title: Some(title),
                js_bundles: vec!["groups"],
                env,
                crumbs,
                active_tab: Some("people".into()),
                instui_topnav: true,
                // the action itself never calls `js_env`; the view does
                js_env_from_view: true,
                ..Page::default()
            },
            display_name,
        )
    };
    if let (Some(nick), Some(first)) = (k5_nick, page_spec.crumbs.first_mut()) {
        first.name = nick;
    }

    page::render(&req, &shell, page_spec).await
}

/// `context_index`'s `collaboration_state` (`presence || "collaborative"`);
/// a value none of its `when`s name filters nothing.
#[derive(Clone, Copy, PartialEq, Eq)]
enum CollabState {
    Collaborative,
    NonCollaborative,
    All,
    Other,
}

impl CollabState {
    fn from_params(params: &crate::api::Params) -> CollabState {
        match params.value("collaboration_state") {
            None | Some(crate::api::Param::Null) => CollabState::Collaborative,
            Some(crate::api::Param::Str(t)) if t.trim().is_empty() => CollabState::Collaborative,
            Some(crate::api::Param::List(l)) if l.is_empty() => CollabState::Collaborative,
            Some(crate::api::Param::Hash(h)) if h.is_empty() => CollabState::Collaborative,
            Some(p) => match p.text() {
                Some("collaborative") => CollabState::Collaborative,
                Some("non_collaborative") => CollabState::NonCollaborative,
                Some("all") => CollabState::All,
                _ => CollabState::Other,
            },
        }
    }

    /// The categories' `non_collaborative` filter; `can_tags` is
    /// `grants_any_right?(GRANULAR_MANAGE_TAGS_PERMISSIONS)`.
    fn non_collaborative(self, can_tags: bool) -> Option<bool> {
        match self {
            CollabState::Collaborative => Some(false),
            CollabState::NonCollaborative => Some(true),
            CollabState::All if can_tags => None,
            CollabState::All => Some(false),
            CollabState::Other => None,
        }
    }
}

pub async fn account_groups_html(
    State(app): State<AppState>,
    Path(account_id): Path<String>,
    req: Request,
) -> Response {
    let headers = req.headers().clone();
    page::serve(app, req, move |req| account_groups_page(req, account_id, headers)).await
}

async fn account_groups_page(mut req: Req, raw_account: String, headers: axum::http::HeaderMap) -> Result<Response, Fallback> {
    let account_id = match super::before::page_context(&req, super::before::Kind::Account, &raw_account, &headers).await? {
        Ok(id) => id,
        Err(res) => return Ok(res),
    };
    req.ctx.localized = true;
    let shell = Shell::load(&req).await?;
    let extra = &[
        "read_roster",
        "manage_groups_add",
        "manage_groups_manage",
        "manage_groups_delete",
        "manage_tags_add",
        "manage_tags_manage",
        "manage_tags_delete",
    ];
    let ctx = AccountShell::load(&req, &shell, account_id, extra).await?;
    let can_manage_any = ctx.can("manage_groups_add")
        || ctx.can("manage_groups_manage")
        || ctx.can("manage_groups_delete");
    let collab_state = CollabState::from_params(&req.params);
    if ctx.can("read_roster") {
        check_html_filter(&req)?;
    }
    let can_tags = super::GRANULAR_MANAGE_TAGS.iter().any(|r| ctx.can(r));
    if !ctx.can("read_roster") || (collab_state == CollabState::NonCollaborative && !can_tags) || !can_manage_any {
        // `context_index`'s `authorized_action` comes before `page_has_instui_topnav`'s
        // `js_env`; the later refusals after it
        let js_env_from_view = !ctx.can("read_roster") || !shell.flag(Owner::Root, "instui_nav");
        return super::pages::render_unauthorized_page(
            &req,
            &shell,
            &headers,
            Box::new(move |p| ctx.page(Page { js_env_from_view, ..p })),
            None,
            None,
            false,
        )
        .await;
    }

    let pool = req.ctx.app.db.default_pool();
    let acc = gdb::find_account(pool, account_id)
        .await?
        .ok_or(Fallback::NOT_FOUND)?;
    let root_id = if acc.root_account_id == 0 {
        acc.id
    } else {
        acc.root_account_id
    };
    let categories =
        gdb::list_context_group_categories_for_html(pool, "Account", account_id, collab_state.non_collaborative(can_tags))
            .await?;
    let uncategorized = gdb::list_uncategorized_groups(pool, "Account", account_id).await?;
    let cats_json = serialize_manage_categories(
        &req,
        &shell,
        "Account",
        account_id,
        root_id,
        &categories,
        &uncategorized,
    )
    .await?;

    let mut js_perms = Map::new();
    js_perms.insert("can_add_groups".into(), json!(ctx.can("manage_groups_add")));
    js_perms.insert("can_manage_groups".into(), json!(ctx.can("manage_groups_manage")));
    js_perms.insert("can_delete_groups".into(), json!(ctx.can("manage_groups_delete")));

    let mut env = Map::new();
    env.insert("group_categories".into(), Value::Array(cats_json));
    env.insert("group_user_type".into(), json!("user"));
    env.insert("allow_self_signup".into(), json!(false));
    env.insert("context_class_name".into(), json!("Account"));
    env.insert("permissions".into(), Value::Object(js_perms));
    env.insert("IS_LARGE_ROSTER".into(), json!(true));

    let l = shell.locale.as_str();
    let acc_name = acc.name.unwrap_or_default();
    let title_prefix = crate::i18n::t(l, "groups.context_manage_groups.page_title_accounts", "Account Groups", &[]);
    let page_spec = ctx.page(Page {
        title: Some(crate::i18n::join_title(l, &[&title_prefix, &acc_name])),
        js_bundles: vec!["manage_groups"],
        env,
        crumbs: vec![
            Crumb::link(
                crate::i18n::t(l, "crumbs.users", "Users", &[]),
                format!("/accounts/{account_id}/users"),
            ),
            Crumb::link(
                crate::i18n::t(l, "crumbs.groups", "Groups", &[]),
                format!("/accounts/{account_id}/groups"),
            ),
        ],
        active_tab: Some("users".into()),
        instui_topnav: true,
        ..Page::default()
    });
    page::render(&req, &shell, page_spec).await
}

async fn serialize_manage_categories(
    req: &Req,
    shell: &Shell,
    context_type: &str,
    context_id: i64,
    root_account_id: i64,
    categories: &[GroupCategoryRow],
    uncategorized: &[gdb::GroupRow],
) -> Result<Vec<Value>, Fallback> {
    let pool = req.ctx.app.db.default_pool();
    let me = shell.user.id;
    let need = GroupNeed {
        groups: uncategorized.to_vec(),
        categories: categories.to_vec(),
        include_progress_url: true,
        include_groups_count: true,
        include_unassigned_users_count: true,
        viewer: Some(me),
        ..Default::default()
    };
    let gr = GroupRows::load(pool, &need).await?;
    let s_need = gr.serializer_need(None);
    let rows = Rows::load(pool, &s_need, shell.root.id).await?;
    let mut scope = gr.policy_scope(Some(me), shell.root.id);
    let r_scope = rows.policy_scope(Some(me), shell.root.id);
    scope.users.extend(r_scope.users);
    scope.accounts.extend(r_scope.accounts);
    scope.accounts.push(AccountId(shell.site_admin));
    scope.accounts.push(AccountId(root_account_id));
    scope.courses.extend(r_scope.courses);

    let facts = load_groups(pool, &scope).await?;
    let flag_env = FlagEnv {
        pool,
        registry: &req.ctx.app.flags,
        site_admin_id: Some(shell.site_admin),
        domain_root_account_id: Some(shell.root.id),
        local: req.ctx.app.test_mode,
    };
    let mut pflags = PolicyFlags::new(&req.ctx.app.flags);
    let now = req.ctx.clock.now_naive();
    let origin = req.base_url();
    let includes = vec![
        "progress_url".to_string(),
        "unassigned_users_count".to_string(),
        "groups_count".to_string(),
    ];

    let out = pflags
        .settle(&flag_env, |features| {
            let p = Policy::new(&facts, features, now);
            let v = View {
                p: &p,
                rows: &rows,
                viewer: Some(me),
                domain_root: shell.root.id,
                origin: &origin,
            };
            let mut list: Vec<Value> = categories
                .iter()
                .map(|c| group_category_json(&v, &gr, c.id, &includes, now).map(Value::Object))
                .collect::<Result<_, Unported>>()?;

            if !uncategorized.is_empty() {
                let virtual_cat = GroupCategoryRow {
                    id: 0,
                    context_id: Some(context_id),
                    context_type: Some(context_type.to_string()),
                    name: Some("Uncategorized".to_string()),
                    role: Some("uncategorized".to_string()),
                    deleted_at: None,
                    self_signup: None,
                    group_limit: None,
                    auto_leader: None,
                    created_at: None,
                    updated_at: None,
                    sis_source_id: None,
                    root_account_id,
                    sis_batch_id: None,
                    non_collaborative: false,
                    self_signup_end_at: None,
                };
                let mut ucat_json = group_category_row_json(&v, &gr, &virtual_cat, &[], now)?;
                let g_opts = GroupJsonOpts {
                    includes: &[],
                    include_inactive_users: false,
                    now,
                    context_course: None,
                };
                let ugroups: Vec<Value> = uncategorized
                    .iter()
                    .map(|g| group_json(&v, &gr, g.id, &g_opts).map(Value::Object))
                    .collect::<Result<_, Unported>>()?;
                ucat_json.insert("groups".into(), Value::Array(ugroups));
                list.push(Value::Object(ucat_json));
            }
            Ok::<_, Unported>(list)
        })
        .await??;

    Ok(out)
}

// `context_index` builds the SQL predicate before checking the tab or
// collaboration_state. The other filters only narrow an unused relation.
fn check_html_filter(req: &Req) -> Result<(), Fallback> {
    use crate::api::Param;
    match req.params.value("filter") {
        Some(p @ (Param::Hash(_) | Param::List(_))) => Err(Fallback::no_method_on("gsub", p)),
        _ => Ok(()),
    }
}

async fn flag_enabled(
    req: &Req,
    shell: &Shell,
    target_ref: ContextRef,
    flag: &str,
) -> Result<bool, Fallback> {
    let env = FlagEnv {
        pool: req.ctx.app.db.default_pool(),
        registry: &req.ctx.app.flags,
        site_admin_id: Some(shell.site_admin),
        domain_root_account_id: Some(shell.root.id),
        local: req.ctx.app.test_mode,
    };
    let Some(target) = Target::load(&env, target_ref)
        .await
        .map_err(crate::api::raised::db_err)?
    else {
        return Ok(false);
    };
    env.feature_enabled(&target, flag)
        .await
        .map_err(crate::api::raised::db_err)
}

pub async fn groups_index_html(State(app): State<AppState>, req: Request) -> Response {
    page::serve(app, req, groups_index_page).await
}

/// `GroupsController#index` without a context (`groups/index.html.erb`).
async fn groups_index_page(mut req: Req) -> Result<Response, Fallback> {
    use canvas_policy::ids::{CourseId, UserId};
    if req.ctx.login.is_none() {
        return Err(Fallback::LOGIN_REQUIRED);
    }
    // `groups_scope.where(context_type: params[:context_type]) if params[:context_type]`
    if matches!(req.params.value("context_type"), Some(crate::api::Param::Hash(_))) {
        return Err(Fallback::raised("TypeError", "can't quote ActionController::Parameters".into()));
    }
    let context_type_filter = req.params.value("context_type").map(|p| match p {
        crate::api::Param::List(_) => req.params.list("context_type"),
        _ => p.text().into_iter().collect(),
    });
    req.ctx.localized = true;
    let shell = Shell::load(&req).await?;
    let pool = req.ctx.app.db.default_pool();
    let me = shell.user.id;
    let now = req.ctx.clock.now_naive();
    let mut rows = gdb::user_current_groups(pool, me).await?;
    if let Some(t) = &context_type_filter {
        rows.retain(|r| t.contains(&r.context_type.as_str()));
    }

    // `group.context.grants_right?(user, :read)` and `:read_roster`, per course
    let course_ids: Vec<CourseId> = {
        let mut v: Vec<CourseId> =
            rows.iter().filter(|r| r.context_type == "Course").map(|r| CourseId(r.context_id)).collect();
        v.sort_by_key(|c| c.0);
        v.dedup();
        v
    };
    let scope = canvas_policy::enrollment_facts::GroupScope {
        users: vec![UserId(me)],
        courses: course_ids.clone(),
        accounts: vec![AccountId(shell.site_admin), AccountId(shell.root.id)],
        ..Default::default()
    };
    let facts = load_groups(pool, &scope).await?;
    let flag_env = FlagEnv {
        pool,
        registry: &req.ctx.app.flags,
        site_admin_id: Some(shell.site_admin),
        domain_root_account_id: Some(shell.root.id),
        local: req.ctx.app.test_mode,
    };
    let mut pflags = PolicyFlags::new(&req.ctx.app.flags);
    let rights: HashMap<i64, (bool, bool)> = pflags
        .settle(&flag_env, |features| {
            let p = Policy::new(&facts, features, now);
            course_ids
                .iter()
                .filter_map(|c| {
                    let row = p.facts.courses.get(c)?;
                    Some((
                        c.0,
                        (p.grants(row, Some(UserId(me)), "read"), p.grants(row, Some(UserId(me)), "read_roster")),
                    ))
                })
                .collect()
        })
        .await
        .map_err(crate::api::raised::db_err)?;

    let mut current = Vec::new();
    let mut previous = Vec::new();
    for r in &rows {
        let course = r.context_type == "Course";
        if course {
            if !rights.get(&r.context_id).is_some_and(|(read, _)| *read) {
                continue;
            }
        }
        // `course.concluded?("StudentEnrollment")`: `completed?` or `soft_concluded?`,
        // where the course's dates win when restricted to them, then the term's
        // student override (when there is one), then the term's end
        let concluded = if !course {
            false
        } else if r.course_state.as_deref() == Some("completed") {
            true
        } else if let (Some(end), Some(true)) = (r.conclude_at, r.restrict_to_dates) {
            end < now
        } else {
            let end = if r.student_override { r.student_override_end_at.or(r.term_end_at) } else { r.term_end_at };
            end.is_some_and(|e| e < now)
        };
        if concluded { previous.push(r) } else { current.push(r) }
    }
    // `Canvas::ICU.collation_key(group&.name)` under the page's locale
    let by_name = |a: &&gdb::CurrentGroupRow, b: &&gdb::CurrentGroupRow| {
        canvas_core::icu_collation::compare_in(&shell.locale, a.name.as_deref().unwrap_or(""), b.name.as_deref().unwrap_or(""))
    };
    current.sort_by(by_name);
    previous.sort_by(by_name);
    let term = |r: &gdb::CurrentGroupRow| {
        r.term_name.as_deref().filter(|n| r.context_type == "Course" && *n != "Default Term").unwrap_or("").to_string()
    };

    let l = shell.locale.as_str();
    let instui_nav = shell.flag(Owner::Root, "instui_nav");
    let sr_h1 = esc(&crate::i18n::t(l, "groups.index.no_groupsheading", "Groups", &[]));
    let cur_h = esc(&crate::i18n::t(l, "groups.index.heading_current_groups", "Current Groups", &[]));
    let prev_h = esc(&crate::i18n::t(l, "groups.index.heading_previous_groups", "Previous Groups", &[]));
    let no_groups = esc(&crate::i18n::t(l, "groups.index.no_groups", "No Groups", &[]));
    let col_group = esc(&crate::i18n::t_inferred(l, "Group", &[]));
    let col_course = esc(&crate::i18n::t_inferred(l, "Course", &[]));
    let col_term = esc(&crate::i18n::t_inferred(l, "Term", &[]));
    let mut html = format!("<span class=\"screenreader-only\">\n  <h1>{sr_h1}</h1>\n</span>\n");
    if instui_nav {
        html.push_str(&format!(
            "    <div id=\"react-instui-topnav\"></div>\n    <div class=\"page_header_container\">\n      <h1 class=\"page_header\">{cur_h}</h1>\n    </div>\n"
        ));
    } else {
        html.push_str(&format!("    <h2>{cur_h}</h2>\n"));
    }
    let head = format!(
        "      <thead>\n        <tr>\n          <th scope=\"col\" class=\"course-list-group-column\">{col_group}</th>\n          <th scope=\"col\" class=\"course-list-course-title-column course-list-no-left-border\">{col_course}</th>\n          <th scope=\"col\" class=\"course-list-term-column course-list-no-left-border\">{col_term}</th>\n        </tr>\n      </thead>\n"
    );
    if current.is_empty() {
        html.push_str(&format!("    {no_groups}\n"));
    } else {
        html.push_str("    <table id=\"current_groups_table\" class=\"ic-Table ic-Table--bordered\">\n");
        html.push_str(&head);
        html.push_str("      <tbody>\n");
        for r in &current {
            let t = term(r);
            let term_cell = if t.is_empty() { String::new() } else { format!("\n               {}\n", esc(&t)) };
            html.push_str(&format!(
                "          <tr>\n            <td>\n              <a href=\"/groups/{}\">{}</a>\n            </td>\n            <td class=\"course-list-no-left-border\">\n              <span class=\"group-course-name\">{}</span>\n            </td>\n            <td class=\"course-list-no-left-border\">{}            </td>\n          </tr>\n",
                r.id,
                esc(r.name.as_deref().unwrap_or("")),
                esc(r.context_name.as_deref().unwrap_or("")),
                if term_cell.is_empty() { "\n".to_string() } else { term_cell },
            ));
        }
        html.push_str("      </tbody>\n    </table>\n");
    }
    html.push_str(&format!("\n  <h2>{prev_h}</h2>\n"));
    if previous.is_empty() {
        html.push_str(&format!("    {no_groups}\n"));
    } else {
        html.push_str("    <table id=\"previous_groups_table\" class=\"ic-Table ic-Table--bordered\">\n");
        html.push_str(&head);
        for r in &previous {
            let name = esc(r.name.as_deref().unwrap_or(""));
            let link = if rights.get(&r.context_id).is_some_and(|(_, roster)| *roster) {
                format!("<a href=\"/groups/{}\">{name}</a>", r.id)
            } else {
                name
            };
            let t = r.term_name.as_deref().unwrap_or("");
            let term_cell = if t != "Default Term" {
                format!("<span class=\"screenreader-only\">{}</span>", esc(t))
            } else {
                esc(t)
            };
            html.push_str(&format!(
                "        <tr>\n          <td>\n              {link}\n          </td>\n          <td>\n            {}\n          </td>\n          <td>\n              {term_cell}\n          </td>\n        </tr>\n",
                esc(r.context_name.as_deref().unwrap_or("")),
            ));
        }
        html.push_str("    </table>\n");
    }
    let groups_crumb = crate::i18n::t(l, "crumbs.groups", "Groups", &[]);
    let page = Page {
        title: Some(groups_crumb.clone()),
        crumbs: vec![Crumb::text(groups_crumb)],
        js_bundles: vec!["current_groups"],
        css_bundles: vec!["course_list"],
        instui_topnav: true,
        js_env_from_view: true,
        content: html,
        ..Page::default()
    };
    page::render(&req, &shell, page).await
}

pub async fn group_show_html(
    State(app): State<AppState>,
    Path(id): Path<String>,
    req: Request,
) -> Response {
    let headers = req.headers().clone();
    page::serve(app, req, move |req| group_show_page(req, id, headers, None, None)).await
}

/// `GET /courses/:course_id/groups/:id` and `/accounts/:account_id/groups/:id`:
/// `find_group` looks the id up among the context's groups, then the page is
/// the same as `/groups/:id`.
pub async fn context_group_show_html(
    State(app): State<AppState>,
    Path((context_id, id)): Path<(String, String)>,
    req: Request,
) -> Response {
    let headers = req.headers().clone();
    let context_type = if req.uri().path().starts_with("/courses/") { "Course" } else { "Account" };
    let activity = req.extensions().get::<crate::activity::ActivitySlot>().cloned();
    let routed = crate::api::format::segment(&context_id)
        .and_then(|_| crate::api::format::html_id(&id, "groups#show non-html format suffix"))
        .map(str::to_string);
    page::serve(app, req, move |req| async move {
        let id = routed?;
        // `require_user`, then `get_context`: `api_find(Course.active |
        // Account.active, ...)`, then `find_group`: `api_find(groups, params[:id])`
        let me = req.ctx.login.as_ref().ok_or(Fallback::LOGIN_REQUIRED)?.user.id;
        let cid = match context_type {
            "Course" => crate::api::find::course_id_in(&req.ctx, &context_id).await?,
            _ => crate::api::find::account_id(&req.ctx, &context_id).await?,
        };
        let cid = cid.ok_or(Fallback::NOT_FOUND)?;
        let pool = req.ctx.app.db.default_pool();
        let gid = crate::api::find::group_id(&req.ctx, &id).await?;
        let in_context = match gid {
            Some(gid) => canvas_db::groups_web_rows::group_context(pool, gid).await?,
            None => None,
        };
        // `api_find(@context.combined_groups_and_differentiation_tags, params[:id])`
        match (gid, in_context) {
            (Some(_), Some((t, c))) if t == context_type && c == cid => {}
            _ => return Err(Fallback::not_found_at(crate::page::error_pages::ErrorAt::new(context_type, cid, None))),
        }
        // `get_context`: the context must be active, and `@context_membership`
        // replaces the group's own feed code in the head's atom link
        let feed = if context_type == "Course" {
            canvas_db::courses_rows::context_enrollment_for_user(pool, cid, me)
                .await?
                .map(|e| format!("enrollment_{}", e.uuid.unwrap_or_else(|| e.id.to_string())))
        } else {
            let (active, membership) = canvas_db::groups_web_rows::account_membership(pool, cid, me).await?;
            if !active {
                return Err(Fallback::NOT_FOUND);
            }
            membership.map(|id| format!("account_user_{id}"))
        };
        // `format.html` sets `@context = @group`, so the after_action records
        // no course enrollment activity
        if let Some(a) = &activity {
            a.clear();
        }
        group_show_page(req, id, headers, feed, Some(context_type)).await
    })
    .await
}

/// `membership_feed` is `@context_membership.feed_code` when `get_context` found one.
async fn group_show_page(
    mut req: Req,
    raw_id: String,
    headers: axum::http::HeaderMap,
    membership_feed: Option<String>,
    path_context: Option<&'static str>,
) -> Result<Response, Fallback> {
    let course_path = path_context == Some("Course");
    let raw_id = crate::api::format::html_id(&raw_id, "groups#show non-html format suffix")?.to_string();
    // `find_group` takes a deleted group too: `head :unauthorized` for a
    // non-collaborative one, else a notice and its context's page
    if req.ctx.login.is_some()
        && let Some(id) = crate::api::find::group_id(&req.ctx, &raw_id).await?
        && let Some((state, non_collaborative, context)) =
            canvas_db::groups_web_rows::group_show_state(req.ctx.app.db.default_pool(), id).await?
        && state == "deleted"
    {
        if non_collaborative {
            return Ok(axum::http::StatusCode::UNAUTHORIZED.into_response());
        }
        if let Some((kind, id)) = context {
            req.ctx.localized = true;
            let shell = Shell::load_k5_nicknames(&req).await?;
            let path = if kind == "Course" { "courses" } else { "accounts" };
            let msg = crate::i18n::t(&shell.locale, "groups.notices.already_deleted", "That group has been deleted", &[]);
            return redirect_with_flash(&req, &headers, &format!("{}/{path}/{id}", shell.base_url), "notice", &msg);
        }
    }
    let gid = match super::before::page_context(&req, super::before::Kind::Group, &raw_id, &headers).await? {
        Ok(id) => id,
        Err(res) => return Ok(res),
    };
    // `if params[:join]` / `if params[:leave]`: nil and false are falsy
    let truthy = |k: &str| {
        req.params.value(k).is_some_and(|v| !matches!(v, crate::api::Param::Null | crate::api::Param::Bool(false)))
    };
    let (join, leave) = (truthy("join"), truthy("leave"));

    req.ctx.localized = true;
    let shell = Shell::load_k5_nicknames(&req).await?;
    let extra = &[
        "update",
        "create_forum",
        "read_announcements",
        "moderate_forum",
        "create_conferences",
        "manage_course_content_delete",
    ];
    let ctx = GroupShell::load(&req, &shell, gid, extra).await?;
    let zone = shell.zone()?;

    if ctx.group.non_collaborative {
        return Ok(axum::http::StatusCode::UNAUTHORIZED.into_response());
    }

    let mut course_crumb = None;
    let now = req.ctx.clock.now_naive();
    if let Some(pc) = &ctx.parent_course {
        if let Some(fc) = ctx.facts.courses.get(&canvas_policy::ids::CourseId(pc.id)) {
            let concluded = fc.state == canvas_policy::facts::CourseState::Completed
                || match fc.conclude_at {
                    Some(at) if fc.restrict_to_dates => Some(at),
                    _ => fc
                        .term
                        .and_then(|t| ctx.facts.terms.get(&t))
                        .and_then(|t| t.end_at),
                }
                .is_some_and(|end| end < now);
            if concluded || course_path {
                // `@group.context.concluded? && !@group.context.grants_right?(user, :read_roster)`
                let pool = req.ctx.app.db.default_pool();
                let flag_env = FlagEnv {
                    pool,
                    registry: &req.ctx.app.flags,
                    site_admin_id: Some(shell.site_admin),
                    domain_root_account_id: Some(shell.root.id),
                    local: req.ctx.app.test_mode,
                };
                let me = shell.user.id;
                let course = canvas_policy::ids::CourseId(pc.id);
                let mut pflags = PolicyFlags::new(&req.ctx.app.flags);
                let (read_roster, read) = pflags
                    .settle(&flag_env, |features| {
                        let p = Policy::new(&ctx.facts, features, now);
                        let user = Some(canvas_policy::ids::UserId(me));
                        (
                            concluded && p.grants(&p.facts.courses[&course], user, "read_roster"),
                            course_path && p.grants(&p.facts.courses[&course], user, "read"),
                        )
                    })
                    .await
                    .map_err(crate::api::raised::db_err)?;
                if course_path {
                    // get_context uses the nickname and only links readable courses.
                    let name = match fc.settings.str("alt_name").filter(|n| !n.is_empty()) {
                        Some(name) => name.to_string(),
                        None => canvas_db::courses_rows::course_nickname_for_user(pool, me, pc.id)
                            .await?
                            .or_else(|| pc.course_code.clone())
                            .unwrap_or_default(),
                    };
                    course_crumb = Some(if read {
                        Crumb::link(name, format!("/courses/{}", pc.id))
                    } else {
                        Crumb::text(name)
                    });
                }
                if concluded && !read_roster {
                    return redirect_with_flash(&req, &headers, &format!("{}/", shell.base_url), "error", "Cannot access group in concluded course");
                }
            }
        }
    }

    if join || leave {
        // write-safety: join_or_leave answers every request it wrote for
        match join_or_leave(&req, &shell, &headers, gid, join, leave, ctx.can("read")).await? {
            JoinOutcome::Done(res) => return Ok(res),
            JoinOutcome::Pending => {
                let l = shell.locale.as_str();
                let title = crate::i18n::t(l, "groups.membership_pending.group_join_request", "Group Join Request", &[]);
                let info = crate::i18n::t(
                    l,
                    "groups.membership_pending.group_join_request_info",
                    "This group has received your request to join.  You'll be notified once they accept or reject your request.",
                    &[],
                );
                let content = format!(
                    "<div style=\"width: 400px; margin: 10px auto;\">\n  <h2>{}</h2>\n  {}\n</div>",
                    esc(&title),
                    esc(&info)
                );
                let p = ctx.page(Page {
                    title: Some(title),
                    active_tab: None,
                    instui_topnav: true,
                    js_env_from_view: true,
                    content,
                    ..Page::default()
                });
                return page::render(&req, &shell, p)
                    .await
                    .map_err(|_| Fallback::AFTER_WRITE);
            }
            JoinOutcome::Continue => {}
        }
    }

    if !ctx.can("read") {
        let public = ctx.group.is_public.unwrap_or(false).then(|| ctx.group.name.clone().unwrap_or_default());
        // `page_has_instui_topnav` sets js_env and snapshots the crumbs
        // before authorized_action renders the unauthorized page.
        let topnav = shell.flag(Owner::Root, "instui_nav");
        let wrap = Box::new(move |p| {
            let mut page = ctx.page_with_parent_crumb(p);
            if let Some(first) = course_crumb {
                page.crumbs.insert(0, first);
            }
            if topnav {
                if let Some(crumb) = page.crumbs.last_mut() {
                    crumb.url = Some(format!("/groups/{gid}"));
                }
                page.snapshot_breadcrumbs();
                page.crumbs.clear();
                page.crumb_ids.clear();
            }
            Page { js_env_from_view: !topnav, ..page }
        });
        return render_unauthorized_page(&req, &shell, &headers, wrap, public.as_deref(), None, true).await;
    }

    let pool = req.ctx.app.db.default_pool();
    let me = shell.user.id;

    let conference_html = if gdb::group_has_active_or_scheduled_conferences(pool, gid, me).await? {
        let at = NoticeContext {
            context_type: "Group",
            id: gid,
            can_read: true,
            create: ctx.can("create_conferences"),
            delete: ctx.can("manage_course_content_delete"),
        };
        conference_notices_html(&req, &shell, &at).await?
    } else {
        String::new()
    };
    let has_stream_items = gdb::group_has_stream_items(pool, gid, me).await?;
    // `@current_user.upcoming_events(contexts: @context)`: a group has no assignments
    // `1.week.from_now` advances the local clock across a DST change.
    let end_at = zone.local_to_utc(zone.utc_to_local(now) + chrono::Duration::days(7));
    let upcoming = gdb::group_upcoming_calendar_events(pool, gid, me, now, end_at).await?;

    // Side effect matching `@home_page = @group.wiki.front_page`
    let gname = ctx.group.name.clone().unwrap_or_default();
    if ctx.group.wiki_id.is_none() {
        let _ = canvas_db::pages_store::ensure_wiki_for_context(
            pool,
            "Group",
            gid,
            &gname,
            ctx.group.root_account_id,
            now,
        )
        .await?;
    }

    let grow = gdb::find_group_for_show(pool, gid)
        .await?
        .ok_or(Fallback::NOT_FOUND)?;

    let (has_active, has_future) = gdb::user_has_active_and_future_enrollments(pool, me).await?;
    let show_welcome = !has_active;

    let pseud_id = req
        .ctx
        .login
        .as_ref()
        .and_then(|l| l.pseudonym.as_ref().map(|p| p.id));
    let login_count = match pseud_id {
        Some(pid) => canvas_db::courses_rows::pseudonym_login_count(pool, pid).await?,
        None => 10,
    };
    let used_cc = shell
        .user
        .features_used
        .as_deref()
        .unwrap_or("")
        .split(',')
        .any(|f| f == "cc_prefs");
    let show_cc_prefs = pseud_id.is_some() && login_count < 10 && !shell.fake_student() && !used_cc;

    let can_update = ctx.can("update");
    let can_create_ann =
        ctx.can("create_forum") || (ctx.can("read_announcements") && ctx.can("moderate_forum"));
    let instui_nav = shell.flag(Owner::Root, "instui_nav");
    let stream_html = if has_stream_items {
        let call = crate::api::Call {
            ctx: req.ctx.clone(),
            params: crate::api::Params::from_query(""),
            enc: crate::api::Encoding::default(),
            origin: req.base_url(),
        };
        let (html, count) =
            crate::routes::dashboard::page_views::recent_activity_list_in(&shell.locale, &call, me, me, None, Some(("Group", gid)), None).await?;
        (count > 0).then_some(html)
    } else {
        None
    };

    let l = shell.locale.as_str();
    let info_lbl = esc(&crate::i18n::t(l, "global_message_icons.information", "information", &[]));
    let recent_in = esc(&crate::i18n::t(
        l,
        "shared.recent_activity.recent_activity_in_course",
        "Recent Activity in %{course_or_group}",
        &[("course_or_group", &gname)],
    ));
    let edit_grp = esc(&crate::i18n::t(l, "groups.show.edit_group", "Edit Group", &[]));
    let new_ann = esc(&crate::i18n::t(l, "groups.show.new_announcement", "Announcement", &[]));
    let mut content = String::with_capacity(2048);
    content.push_str("<div id=\"group_messages\">\n<div id='announcementWrapper'>\n</div>\n");
    content.push_str(&conference_html);
    if show_welcome {
        // `users/_welcome` renders the message through ERB: escaped
        let title = esc(&crate::i18n::t(l, "users.welcome.welcome_to_happiness", "Welcome to Canvas!", &[]));
        let msg = esc(&if has_future {
            crate::i18n::t(l, "users.welcome.unpublished_courses_message", "You've enrolled in one or more courses that have not started yet. Once\nthose courses are available, you will see information about them here\nand in the navigation on the left side. In the meantime, feel free to sign up for\nmore courses or set up your profile.", &[])
        } else {
            crate::i18n::t(l, "users.welcome.no_courses_message", "You don't have any courses, so this page won't be very exciting for now.\nOnce you've created or signed up for courses, you'll start to see\nconversations from all of your classes.", &[])
        });
        content.push_str(&format!(
            "<div class=\"ic-notification\">\n  <div class=\"ic-notification__icon\" role=\"presentation\">\n    <i class=\"icon-info\"></i>\n    <span class=\"screenreader-only\">\n      {info_lbl}\n    </span>\n  </div>\n  <div class=\"ic-notification__content\">\n    <div class=\"ic-notification__message\">\n      <h4 class=\"ic-notification__title\">\n        {title}\n      </h4>\n      <span class=\"notification_message\">\n        {msg}\n      <span>\n    </div>\n  </div>\n</div>\n"
        ));
    }
    if show_cc_prefs {
        let title = esc(&crate::i18n::t_inferred(l, "Notifications", &[]));
        let message = esc(&crate::i18n::t_inferred(l, "Tell us how and when you would like to be notified of events in Canvas.", &[]));
        let link = esc(&crate::i18n::t_inferred(l, "Notification Preferences", &[]));
        content.push_str(&format!(
            "<div class=\"ic-notification\">\n  <div class=\"ic-notification__icon\" role=\"presentation\">\n    <i class=\"icon-info\"></i>\n    <span class=\"screenreader-only\">\n      {info_lbl}\n    </span>\n  </div>\n  <div class=\"ic-notification__content\">\n    <div class=\"ic-notification__message\">\n      <h4 class=\"ic-notification__title\">\n        {title}.\n      </h4>\n      <span class=\"notification_message\">\n        {message}\n      </span>\n    </div>\n    <div class=\"ic-notification__actions\">\n      <a class=\"Button Button--small Button--primary element_toggler_inst_focus_ring\" role=\"button\" href=\"/profile/communication\">{link}</a>\n    </div>\n  </div>\n</div>\n",
        ));
    }
    if instui_nav {
        content.push_str(&format!(
            "<div class=\"page_header_container\">\n  <h1 class=\"page_header\">\n    {recent_in}\n  </h1>\n  <div class=\"actions_buttons-container\">\n"
        ));
        if can_create_ann {
            content.push_str(&format!(
                "    <a href=\"/groups/{gid}/announcements#new\" title=\"Add Announcement\" id=\"add-announcement\" class=\"Button button-sidebar-wide hide-on-mobile\">\n      <i class=\"icon-plus\" role=\"presentation\"></i>\n      {new_ann}\n    </a>\n"
            ));
        }
        if can_update {
            content.push_str(&format!(
                "    <a href=\"#\" id=\"edit_group\" title=\"Edit Group\" class=\"Button Button--primary button-sidebar-wide\">\n      <i class=\"icon-edit\" role=\"presentation\"></i>\n      {edit_grp}\n    </a>\n    <div id=\"student-group-dialog-mount-point\"></div>\n"
            ));
        }
        if can_create_ann {
            content.push_str(&format!(
                "    <a href=\"/groups/{gid}/announcements#new\" title=\"Add Announcement\" id=\"add-announcement\" class=\"Button button-sidebar-wide show-only-on-mobile\">\n      <i class=\"icon-plus\" role=\"presentation\"></i>\n      {new_ann}\n    </a>\n"
            ));
        }
        content.push_str("  </div>\n</div>\n");
    } else {
        content.push_str(&format!(
            "<div class=\"page_header_container\">\n    <h2 class=\"recent-activity-header\">\n        {recent_in}\n    </h2>\n</div>\n"
        ));
    }
    if let Some(html) = &stream_html {
        content.push_str(html);
    } else {
        content.push_str("<ul class=\"recent_activity unstyled_list\">\n</ul>\n");
    }
    if stream_html.is_none() && !show_welcome {
        let no_msgs = esc(&crate::i18n::t(l, "shared.no_recent_activity.no_recent_messages", "No Recent Messages", &[]));
        let empty_msg = esc(&crate::i18n::t(
            l,
            "shared.no_recent_activity.empty_stream_message",
            "You don't have any messages to show in your stream yet.  Once you\nbegin participating in your courses you'll see this stream fill up\nwith messages from discussions, grading updates, private messages between\nyou and other users, etc.\n",
            &[],
        ));
        let empty_msg = empty_msg.trim_end_matches('\n');
        content.push_str(&format!(
            "<div class=\"ic-notification\">\n  <div class=\"ic-notification__icon\" role=\"presentation\">\n    <i class=\"icon-info\"></i>\n    <span class=\"screenreader-only\">\n      {info_lbl}\n    </span>\n  </div>\n  <div class=\"ic-notification__content\">\n    <div class=\"ic-notification__message\">\n      <div class=\"ic-notification__title no_recent_messages\">\n        {no_msgs}\n      </div>\n      <span class=\"notification_message\">\n      {empty_msg}\n      </span>\n    </div>\n  </div>\n</div>\n"
        ));
    }
    content.push_str("</div>\n");

    let mut right_side = String::with_capacity(1024);
    if !instui_nav {
        if can_update {
            right_side.push_str(&format!(
                "<div>\n  <a href=\"#\" id=\"edit_group\" title=\"Edit Group\" class=\"Button button-sidebar-wide\">\n    <i class=\"icon-edit\" role=\"presentation\"></i>\n    {edit_grp}\n  </a>\n</div>\n<div id=\"student-group-dialog-mount-point\"></div>\n"
            ));
        }
        if can_create_ann {
            right_side.push_str(&format!(
                "<div>\n  <a href=\"/groups/{gid}/announcements#new\" title=\"Add Announcement\" id=\"add-announcement\" class=\"Button button-sidebar-wide\">\n    <i class=\"icon-plus\" role=\"presentation\"></i>\n    {new_ann}\n  </a>\n</div>\n"
            ));
        }
    }
    let coming_up = esc(&crate::i18n::t(l, "groups.show.coming_up", "Coming Up", &[]));
    let view_cal = esc(&crate::i18n::t(l, "shared.event_list.links.view_calendar", "View Calendar", &[]));
    right_side.push_str(&format!(
        "<div class=\"events_list\n  coming_up\"\n>\n  <div class=\"h2 shared-space\">\n    <h2>{coming_up}</h2>\n      <a\n        class='event-list-view-calendar icon-calendar-day standalone-icon element_toggler_inst_focus_ring'\n        href='{}/calendar?include_contexts=group_{gid}'\n      >\n        {view_cal}\n      </a>\n  </div>\n  <ul class=\"right-side-list events\">\n",
        shell.base_url
    ));
    right_side.push_str(&upcoming_events_html(l, &upcoming, &shell.base_url, now, &zone));
    right_side.push_str("  </ul>\n</div>\n");

    let full_name = if let Some(pc) = &ctx.parent_course {
        let suffix = pc
            .course_code
            .as_deref()
            .or(pc.name.as_deref())
            .unwrap_or("");
        format!("{gname}: {suffix}")
    } else if let Some(pa) = &ctx.parent_account {
        format!("{gname}: {}", pa.name.as_deref().unwrap_or(""))
    } else {
        format!("{gname}: ")
    };
    let title = crate::i18n::join_title(l, &[&gname, &full_name]);

    let feed = match membership_feed {
        Some(code) => Some(code),
        None if grow.workflow_state == "available" => Some(format!("group_{}", grow.uuid)),
        None => None,
    };
    let feed_title = esc(&crate::i18n::t(l, "groups.group_atom_feed", "Group Atom Feed", &[]));
    let mut head_extra = feed.map_or(String::new(), |code| {
        format!(
            "<link rel=\"alternate\" type=\"application/atom+xml\" title=\"{feed_title}\" href=\"{}/feeds/groups/{code}.atom\" />",
            shell.base_url
        )
    });

    // The view calls js_env after adding the Atom link to content_for_head.
    if !instui_nav && l != "en" {
        let locale = &crate::i18n::js_locales(l)[0];
        let file = crate::page::assets::get().map_err(Fallback)?.path_to_asset(&format!("javascripts/translations/{locale}.json"));
        head_extra.push_str(&format!(r#" <link rel="preload" href="{file}" as="fetch" type="application/json" crossorigin="anonymous">"#));
    }
    let mut env = Map::new();
    env.insert("student_mode".into(), json!(true));
    env.insert("group".into(), group_as_json_for_show(&grow, ctx.group.wiki_id.is_none()));
    env.insert("group_category".into(), Value::Null);

    let page = ctx.page_with_parent_crumb(Page {
        title: Some(title),
        js_bundles: vec!["dashboard", "past_global_alert", "student_group_dialog"],
        css_bundles: vec!["dashboard"],
        active_tab: Some("home".into()),
        instui_topnav: true,
        head_extra,
        content,
        right_side: Some(right_side),
        // The controller sets breadcrumbs only with InstUI navigation.
        js_env_from_view: !instui_nav,
        ..Page::default()
    });
    let mut page = page;
    // `get_context` on `/accounts/:id/groups/:id` adds the account crumb
    // the group's own parent crumb repeats.
    if path_context == Some("Account") {
        course_crumb = page.crumbs.first().cloned();
    }
    if let Some(first) = course_crumb {
        page.crumbs.insert(0, first);
        if !page.crumb_ids.is_empty() {
            page.crumb_ids.insert(0, None);
        }
    }
    if instui_nav {
        page.snapshot_breadcrumbs();
    }
    page.env.extend(env);
    page::render(&req, &shell, page).await
}

fn group_as_json_for_show(g: &gdb::GroupShowRow, created_wiki: bool) -> Value {
    let iso = |dt: chrono::NaiveDateTime| dt.format("%Y-%m-%dT%H:%M:%SZ").to_string();
    let stuck: Vec<Value> = g
        .stuck_sis_fields
        .as_deref()
        .map(|s| {
            s.split(',')
                .map(str::trim)
                .filter(|p| !p.is_empty())
                .map(|p| json!(p))
                .collect()
        })
        .unwrap_or_default();
    let mut m = Map::new();
    m.insert("id".into(), json!(g.id));
    m.insert("name".into(), json!(g.name));
    m.insert("workflow_state".into(), json!(g.workflow_state));
    m.insert("created_at".into(), json!(iso(g.created_at)));
    m.insert("updated_at".into(), json!(iso(g.updated_at)));
    m.insert("context_id".into(), json!(g.context_id));
    m.insert("context_type".into(), json!(g.context_type));
    m.insert("max_membership".into(), json!(g.max_membership));
    m.insert("is_public".into(), json!(g.is_public.unwrap_or(false)));
    m.insert("account_id".into(), json!(g.account_id));
    m.insert("wiki_id".into(), json!(g.wiki_id));
    m.insert("deleted_at".into(), g.deleted_at.map(iso).map_or(Value::Null, Value::String));
    m.insert("join_level".into(), json!(g.join_level));
    m.insert("default_view".into(), json!(g.default_view));
    m.insert("migration_id".into(), json!(g.migration_id));
    m.insert("storage_quota".into(), json!(g.storage_quota));
    m.insert("root_account_id".into(), json!(g.root_account_id));
    m.insert("sis_source_id".into(), json!(g.sis_source_id));
    m.insert("sis_batch_id".into(), json!(g.sis_batch_id));
    m.insert("stuck_sis_fields".into(), Value::Array(stuck));
    m.insert("group_category_id".into(), json!(g.group_category_id));
    m.insert("description".into(), json!(g.description));
    m.insert("avatar_attachment_id".into(), json!(g.avatar_attachment_id));
    m.insert("leader_id".into(), json!(g.leader_id));
    m.insert("lti_context_id".into(), json!(g.lti_context_id));
    m.insert("non_collaborative".into(), json!(g.non_collaborative));
    if let Some(cat_name) = &g.group_category_name {
        m.insert("group_category".into(), json!(cat_name));
    }
    if created_wiki {
        // On the first visit the wiki association is saved. ActiveRecord
        // enumerates assigned attributes before the remaining column values.
        let mut saved = Map::new();
        let assigned: &[&str] = if g.context_type == "Account" {
            &["wiki_id", "workflow_state", "is_public", "non_collaborative", "root_account_id", "account_id"]
        } else if g.sis_source_id.is_some() {
            // The sis_source_id uniqueness check reads its root account scope.
            &["wiki_id", "workflow_state", "is_public", "non_collaborative", "account_id", "root_account_id", "sis_source_id"]
        } else {
            &["wiki_id", "workflow_state", "is_public", "non_collaborative", "account_id"]
        };
        for &key in assigned {
            if let Some(value) = m.shift_remove(key) {
                saved.insert(key.to_owned(), value);
            }
        }
        saved.extend(m);
        return Value::Object(saved);
    }
    Value::Object(m)
}

/// `GET /groups/:group_id/users` (`ContextController#roster` for `Group`).
/// With the request headers, a refused viewer gets the 401 page.
pub(crate) async fn group_roster_page_with_headers(
    mut req: Req,
    raw_group: String,
    headers: axum::http::HeaderMap,
) -> Result<Response, Fallback> {
    crate::api::format::segment(&raw_group)?;
    if req.ctx.login.is_none() {
        let cookie = headers.get(axum::http::header::COOKIE).and_then(|v| v.to_str().ok());
        return crate::routes::auth::login_redirect::redirect_to_login(&req, cookie);
    }
    req.ctx.localized = true;
    let shell = Shell::load(&req).await?;
    // `require_context`: `api_find(Group.active, params[:group_id])`
    let gid = crate::api::find::group_id(&req.ctx, &raw_group).await?.ok_or(Fallback::NOT_FOUND)?;
    let extra = &["read_roster", "manage_students"];
    let ctx = GroupShell::load(&req, &shell, gid, extra).await?;
    if !ctx.can("read_roster") {
        let public = ctx.group.is_public.unwrap_or(false).then(|| ctx.group.name.clone().unwrap_or_default());
        return render_unauthorized_page(&req, &shell, &headers, Box::new(move |p| ctx.page(Page { js_env_from_view: true, ..p })), public.as_deref(), None, false)
            .await;
    }

    let pool = req.ctx.app.db.default_pool();
    let me = shell.user.id;
    let now = req.ctx.clock.now_naive();

    let course_filter = if ctx.can("read_as_admin") {
        None
    } else {
        ctx.parent_course.as_ref().map(|c| c.id)
    };
    let members = gdb::group_roster_members(pool, gid, course_filter).await?;
    let instructors = if let Some(pc) = &ctx.parent_course {
        // `UserSearch.scope_for(course, @current_user)` intersects the
        // instructor list with users visible through any current enrollment.
        let vis = canvas_db::courses_rows::course_section_visibilities(pool, pc.id, me).await?;
        let sections: Vec<_> = vis.iter().map(|v| v.0).collect();
        let limited = !vis.is_empty() && vis.iter().all(|v| v.1);
        let env = FlagEnv {
            pool,
            registry: &req.ctx.app.flags,
            site_admin_id: Some(shell.site_admin),
            domain_root_account_id: Some(shell.root.id),
            local: req.ctx.app.test_mode,
        };
        let (roster, admin) = PolicyFlags::new(&req.ctx.app.flags)
            .settle(&env, |features| {
                let p = Policy::new(&ctx.facts, features, now);
                let course = &ctx.facts.courses[&canvas_policy::ids::CourseId(pc.id)];
                let can = |r| p.grants(course, Some(canvas_policy::ids::UserId(me)), r);
                let admin = ["read_as_admin", "view_all_grades", "manage_grades", "manage_students", "allow_course_admin_actions"]
                    .into_iter().any(can);
                (can("read_roster"), admin)
            })
            .await?;
        let mut instructors = gdb::course_participating_instructors(
            pool, pc.id, (limited && (roster || admin)).then_some(sections.as_slice()), admin,
        ).await?;
        if !roster && !admin {
            instructors.retain(|u| u.id == me || vis.iter().any(|v| v.2 == Some(u.id)));
        }
        instructors
    } else {
        vec![]
    };

    let avatars = if shell.avatars_enabled {
        let call = crate::api::Call {
            ctx: req.ctx.clone(),
            params: crate::api::Params::from_query(""),
            enc: crate::api::Encoding::default(),
            origin: req.base_url(),
        };
        let users: Vec<_> = members.iter().chain(&instructors).map(|u| u.id).collect();
        let need = canvas_serializers::Need { users, ..Default::default() };
        let rows = Rows::load(pool, &need, shell.root.id).await?;
        let mut perm = super::Perm::load(&call, &rows.policy_scope(Some(me), shell.root.id)).await?;
        perm.ask(|p| {
            let v = super::view(&call, p, &rows);
            need.users.iter().map(|&id| Ok((id, v.avatar_url(v.user(id))?.unwrap_or_default())))
                .collect::<Result<HashMap<_, _>, Unported>>()
        }).await??
    } else {
        HashMap::new()
    };
    let avatar = |id: i64, short: &str, context: &str| {
        avatars.get(&id).map(|url| format!(
            r#"<a class="fs-exclude avatar " style="background-image: url({});width: 30px;height: 30px" href="{context}/users/{id}"><span class="screenreader-only">{}</span></a>"#,
            esc(url), esc(short)
        )).unwrap_or_default()
    };

    let mem_type = ctx.has_membership_row.then_some("GroupMembership");
    let _ = gdb::log_asset_access(
        pool,
        me,
        "Group",
        gid,
        ctx.group.root_account_id,
        &format!("roster:group_{gid}"),
        "roster",
        "other",
        None,
        mem_type,
        now,
    )
    .await;

    let l = shell.locale.as_str();
    let is_teacher = ctx.can("manage_students");
    let gname = ctx.group.name.clone().unwrap_or_default();
    let people_lbl = crate::i18n::t_inferred(l, "People", &[]);
    let people_esc = esc(&people_lbl);
    let view_services = esc(&crate::i18n::t(
        l,
        "context.roster_right_side.links.view_services",
        "View Registered Services",
        &[],
    ));
    let grp_members = esc(&crate::i18n::t(
        l,
        "context.roster.group_members",
        "Group Members",
        &[],
    ));
    let teachers_tas = esc(&crate::i18n::t(
        l,
        "context.roster.teachers_and_tas",
        "Teachers & TAs",
        &[],
    ));

    let mut content = String::with_capacity(2048);
    content.push_str(&format!(
        "<div class=\"ic-Action-header\">\n\
           <div class=\"ic-Action-header__Primary\">\n\
             <h1 class=\"screenreader-only\">{people_esc}</h1>\n\
           </div>\n\
           <div class=\"ic-Action-header__Secondary\">\n\
             <div id=\"people-options\" class=\"al-dropdown__container\" style=\"position: relative;\">\n\
               <button type=\"button\" class=\"al-trigger Button\">\n\
                 <i class=\"icon-more\" aria-hidden=\"true\"></i>\n\
                 <span class=\"screenreader-only\">More Options</span>\n\
               </button>\n\
               <ul class=\"al-options\" role=\"menu\" tabindex=\"0\" aria-hidden=\"true\">\n\
                 <li role=\"presentation\">\n\
                   <a href=\"/groups/{gid}/user_services\"><i class=\"icon-link\"></i>{view_services}</a>\n\
                 </li>\n\
               </ul>\n\
             </div>\n\
           </div>\n\
         </div>\n\
         <div class=\"roster-container\">\n\
           <div class=\"roster roster-column student_roster\">\n\
             <h2>{grp_members}</h2>\n\
             <ul class=\"user-list\">\n"
    ));

    for u in &members {
        let name = u.name.as_deref().unwrap_or("");
        let short = u.short_name.as_deref().unwrap_or(name);
        let display = if is_teacher { name } else { short };
        content.push_str(&format!(
            "      <li class=\"user-list__item\" id=\"user_{}\">\n\
               {}\n<div class=\"user-list__item-details\">\n\
                 <a href=\"/groups/{gid}/users/{}\" class=\"user_name\" >\n\
                   {}",
            u.id,
            avatar(u.id, short, &format!("/groups/{gid}")),
            u.id,
            esc(display),
        ));
        if let Some(p) = u.pronouns.as_deref().filter(|s| !s.is_empty()) {
            content.push_str(&format!("\n          <i>({})</i>", esc(p)));
        }
        content.push_str("\n        </a>\n");
        if is_teacher {
            content.push_str(&format!(
                "        <div class=\"short_name\">{}</div>\n\
                 <div class=\"email\">{}</div>\n",
                esc(short),
                esc(u.email.as_deref().unwrap_or("")),
            ));
        }
        content.push_str("      </div>\n    </li>\n");
    }
    content.push_str("    </ul>\n  </div>\n");

    if let Some(pc) = &ctx.parent_course {
        content.push_str(&format!(
            "  <div class=\"roster roster-column teacher_roster\">\n\
               <h2>{teachers_tas}</h2>\n\
               <ul class=\"user-list\">\n"
        ));
        for t in &instructors {
            let name = t.name.as_deref().unwrap_or("");
            let short = t.short_name.as_deref().unwrap_or(name);
            content.push_str(&format!(
                "      <li class=\"user-list__item\" id=\"user_{}\">\n\
                   {}\n<div class=\"user-list__item-details\">\n\
                     <a href=\"/courses/{}/users/{}\" class=\"user_name\" >\n\
                       {}",
                t.id,
                avatar(t.id, short, &format!("/courses/{}", pc.id)),
                pc.id,
                t.id,
                esc(name),
            ));
            if let Some(p) = t.pronouns.as_deref().filter(|s| !s.is_empty()) {
                content.push_str(&format!("\n          <i>({})</i>", esc(p)));
            }
            content.push_str("\n        </a>\n");
            if is_teacher {
                content.push_str(&format!(
                    "        <div class=\"short_name\">{}</div>\n\
                     <div class=\"email\">{}</div>\n",
                    esc(short),
                    esc(t.email.as_deref().unwrap_or("")),
                ));
            }
            content.push_str("      </div>\n    </li>\n");
        }
        content.push_str("    </ul>\n  </div>\n");
    }
    content.push_str("</div>\n");

    let grp_roster = crate::i18n::t_inferred(l, "Group Roster", &[]);
    let page = ctx.page(Page {
        title: Some(crate::i18n::join_title(l, &[&grp_roster, &gname])),
        js_bundles: vec!["context_roster_groups"],
        css_bundles: vec!["roster", "addpeople"],
        crumbs: vec![Crumb::link(people_lbl, format!("/groups/{gid}/users"))],
        active_tab: Some("people".into()),
        instui_topnav: true,
        js_env_from_view: true,
        content,
        ..Page::default()
    });
    page::render(&req, &shell, page).await
}


/// `ApplicationController#render_unauthorized_action` (`shared/unauthorized.html.erb`) for a
/// logged-in HTML request on a group: the context page with no left side and no crumbs.
/// `wrap` is the shell's `page` (e.g. `GroupShell::page`); `public_name` is set when
/// `@context.is_public`.
pub(crate) async fn render_unauthorized_page(
    req: &Req,
    shell: &Shell,
    headers: &axum::http::HeaderMap,
    wrap: Box<dyn FnOnce(Page) -> Page + Send + '_>,
    public_name: Option<&str>,
    active_tab: Option<&'static str>,
    instui_topnav: bool,
) -> Result<Response, Fallback> {
    unauthorized_page_inner(req, shell, headers, wrap, public_name, active_tab, instui_topnav, true).await
}

/// [`render_unauthorized_page`] with `@unauthorized_message` set, under the
/// "Not Yet Available" heading when `@unauthorized_reason` is `:unpublished`.
pub(crate) async fn render_unauthorized_page_message(
    req: &Req,
    shell: &Shell,
    headers: &axum::http::HeaderMap,
    wrap: Box<dyn FnOnce(Page) -> Page + Send + '_>,
    message: &str,
    unpublished: bool,
) -> Result<Response, Fallback> {
    unauthorized_page_body(req, shell, headers, wrap, None, None, false, true, Some(message), unpublished).await
}

/// [`render_unauthorized_page`] with no `@context` (the dashboard): no
/// message paragraph, and nothing set `@js_env`.
pub(crate) async fn render_unauthorized_no_context(
    req: &Req,
    shell: &Shell,
    headers: &axum::http::HeaderMap,
) -> Result<Response, Fallback> {
    unauthorized_page_inner(req, shell, headers, Box::new(|p| p), None, None, false, false).await
}

/// [`render_unauthorized_no_context`] for a controller that set `active_tab`
/// (`files#show` for a quiz submission's file).
pub(crate) async fn render_unauthorized_no_context_in_tab(
    req: &Req,
    shell: &Shell,
    headers: &axum::http::HeaderMap,
    active_tab: Option<&'static str>,
) -> Result<Response, Fallback> {
    unauthorized_page_inner(req, shell, headers, Box::new(|p| p), None, active_tab, false, false).await
}

/// [`render_unauthorized_no_context`] with a custom `wrap` closure (e.g.
/// eportfolio pages that set RCE `env` and `legacy_math` without a `@context`).
pub(crate) async fn render_unauthorized_no_context_wrap(
    req: &Req,
    shell: &Shell,
    headers: &axum::http::HeaderMap,
    wrap: Box<dyn FnOnce(Page) -> Page + Send + '_>,
) -> Result<Response, Fallback> {
    unauthorized_page_inner(req, shell, headers, wrap, None, None, false, false).await
}

/// [`render_unauthorized_no_context`] with `@unauthorized_message` set
/// (`reject_student_view_student`'s message, say).
pub(crate) async fn render_unauthorized_message(
    req: &Req,
    shell: &Shell,
    headers: &axum::http::HeaderMap,
    message: &str,
) -> Result<Response, Fallback> {
    unauthorized_page_body(req, shell, headers, Box::new(|p| p), None, None, false, false, Some(message), false).await
}

/// `reject_student_view_student` after `require_context`: the 401 page in
/// the context `wrap` draws, with the Student View message.
pub(crate) async fn reject_student_view_in(
    req: &Req,
    shell: &Shell,
    headers: &axum::http::HeaderMap,
    wrap: Box<dyn FnOnce(Page) -> Page + Send + '_>,
    active_tab: Option<&'static str>,
) -> Result<Response, Fallback> {
    let msg = crate::i18n::t(
        shell.locale.as_str(),
        "application.errors.student_view_unauthorized",
        "You cannot access this functionality in student view.",
        &[],
    );
    // nothing called `js_env` before the before_action: no head consent script
    let wrap = Box::new(move |p: Page| Page { js_env_from_view: true, ..wrap(p) });
    let mut res = unauthorized_page_body(req, shell, headers, wrap, None, active_tab, false, true, Some(&msg), false).await?;
    // a before_action renders before `cache_buster`: `no-cache`, no Pragma
    let h = res.headers_mut();
    h.insert(axum::http::header::CACHE_CONTROL, axum::http::HeaderValue::from_static("no-cache"));
    h.remove(axum::http::header::PRAGMA);
    Ok(res)
}

/// The unauthorized page when `@context` is the current user (the implicit
/// context of bare `/files/:id` routes, on the files tab).
pub(crate) async fn render_unauthorized_user_context(
    req: &Req,
    shell: &Shell,
    headers: &axum::http::HeaderMap,
    me: i64,
) -> Result<Response, Fallback> {
    render_unauthorized_in_user(req, shell, headers, me, shell.user.short_name(), Some("files")).await
}

/// The unauthorized page when `@context` is user `uid` (named
/// `short_name`); `ENV.current_context` only names the viewer.
pub(crate) async fn render_unauthorized_in_user(
    req: &Req,
    shell: &Shell,
    headers: &axum::http::HeaderMap,
    uid: i64,
    short_name: &str,
    active_tab: Option<&'static str>,
) -> Result<Response, Fallback> {
    render_unauthorized_in_user_with_math(req, shell, headers, uid, (uid == shell.user.id).then_some(short_name), active_tab, false).await
}

pub(crate) async fn render_unauthorized_in_user_with_math(
    req: &Req,
    shell: &Shell,
    headers: &axum::http::HeaderMap,
    uid: i64,
    context_name: Option<&str>,
    active_tab: Option<&'static str>,
    legacy_math: bool,
) -> Result<Response, Fallback> {
    let current_context = context_name.map(|name| {
        serde_json::json!({
            "id": uid.to_string(),
            "name": name,
            "type": "User",
            // `ApplicationController#user_url`: the profile URL only for
            // the current user
            "url": if uid == shell.user.id {
                format!("{}://{}/about/{uid}", req.scheme, req.host)
            } else {
                format!("{}://{}/users/{uid}", req.scheme, req.host)
            },
        })
    });
    // `CONTEXT_TIMEZONE`: `@context.time_zone`, when the user set one
    let pool = req.ctx.app.db.default_pool();
    let zone = canvas_db::users::profile(pool, uid)
        .await?
        .and_then(|u| u.time_zone)
        .as_deref()
        .and_then(crate::time_parse::known_zone);
    if let Some(z) = &zone {
        crate::page::layout::preflight_zone(&z.iana)?;
    }
    let wrap = Box::new(move |mut p: Page| {
        if let Some(z) = zone {
            p.env.insert("CONTEXT_TIMEZONE".into(), serde_json::json!(z.iana));
        }
        p.legacy_math |= legacy_math;
        p.user_current_context = current_context;
        p.context_features = Some([false, false]);
        p.context_asset = Some(format!("user_{uid}"));
        // the message shows, yet the js_env still comes from the view
        p.js_env_from_view = true;
        p
    });
    unauthorized_page_inner(req, shell, headers, wrap, None, active_tab, false, true).await
}

/// The unauthorized page when `@context` is an account.
pub(crate) async fn render_unauthorized_in_account(
    req: &Req,
    shell: &Shell,
    headers: &axum::http::HeaderMap,
    account_id: i64,
    active_tab: Option<&'static str>,
) -> Result<Response, Fallback> {
    let account = AccountShell::load_or_site_admin(req, shell, account_id, &[]).await?;
    let wrap = Box::new(move |p: Page| Page { js_env_from_view: true, ..account.page(p) });
    unauthorized_page_inner(req, shell, headers, wrap, None, active_tab, false, true).await
}

/// [`render_unauthorized_in_account`] after the action (or a `before_action`)
/// called `js_env`: the 401 page carries `env`.
pub(crate) async fn render_unauthorized_in_account_env(
    req: &Req,
    shell: &Shell,
    headers: &axum::http::HeaderMap,
    account: AccountShell,
    env: serde_json::Map<String, serde_json::Value>,
    active_tab: Option<&'static str>,
) -> Result<Response, Fallback> {
    let wrap = Box::new(move |p: Page| {
        let mut p = account.page(p);
        p.env.extend(env);
        p
    });
    unauthorized_page_inner(req, shell, headers, wrap, None, active_tab, false, true).await
}

#[allow(clippy::too_many_arguments)]
async fn unauthorized_page_inner(
    req: &Req,
    shell: &Shell,
    headers: &axum::http::HeaderMap,
    wrap: Box<dyn FnOnce(Page) -> Page + Send + '_>,
    public_name: Option<&str>,
    active_tab: Option<&'static str>,
    instui_topnav: bool,
    with_context: bool,
) -> Result<Response, Fallback> {
    unauthorized_page_body(req, shell, headers, wrap, public_name, active_tab, instui_topnav, with_context, None, false).await
}

/// `ms_office?`: `user_agent.include?("ms-office") || user_agent.match?(%r{Word/\d+\.\d+})`
fn is_ms_office(ua: &str) -> bool {
    ua.contains("ms-office")
        || ua.match_indices("Word/").any(|(i, m)| {
            let rest = &ua[i + m.len()..];
            let major = rest.bytes().take_while(u8::is_ascii_digit).count();
            major > 0 && rest[major..].strip_prefix('.').is_some_and(|r| r.starts_with(|c: char| c.is_ascii_digit()))
        })
}

#[allow(clippy::too_many_arguments)]
async fn unauthorized_page_body(
    req: &Req,
    shell: &Shell,
    headers: &axum::http::HeaderMap,
    wrap: Box<dyn FnOnce(Page) -> Page + Send + '_>,
    public_name: Option<&str>,
    active_tab: Option<&'static str>,
    instui_topnav: bool,
    with_context: bool,
    unauthorized_message: Option<&str>,
    unpublished: bool,
) -> Result<Response, Fallback> {
    use crate::routes::auth::session_cookie::SessionHash;
    use axum::http::{StatusCode, header};
    // `fix_ms_office_redirects`: `render plain: ""`, returning before `set_no_cache_headers`
    if req.user_agent.as_deref().is_some_and(is_ms_office) {
        // `formats: :html` keeps the HTML content type; `cache_buster` still runs
        let res = (StatusCode::OK, [(header::CONTENT_TYPE, "text/html; charset=utf-8")], "").into_response();
        return Ok(crate::routes::auth::login_redirect::cache_buster(crate::page::error_pages::is_xhr(headers), res));
    }
    let link = if with_context && unauthorized_message.is_none() {
        crate::page::broken_links::prepare(req, shell, headers, true).await
    } else { None };
    let banner = crate::page::broken_links::banner(&link, &shell.locale);
    let key = &req.ctx.app.cookie_key;
    let l = shell.locale.as_str();
    let access_denied = esc(&crate::i18n::t_inferred(l, "Access Denied", &[]));
    let (img, heading) = if unpublished {
        let heading = esc(&crate::i18n::t(l, "shared.unauthorized.headings.unpublished", "Not Yet Available", &[]));
        ("401_unpublished", format!("      <h1>{heading}</h1>"))
    } else if req.params.has("embedded") {
        ("401_permissions", format!("        <h3>{access_denied}</h3>"))
    } else {
        ("401_permissions", format!("        <h1>{access_denied}</h1>"))
    };
    let pub_line = public_name.map_or(String::new(), |n| {
        let name = esc(n);
        let line = crate::i18n::t_wrapped(
            l,
            "shared.unauthorized.public_course",
            "This page is part of the content for the course, **%{course}**.",
            &[("course", &name)],
            &["<em>\\1</em>", "<strong>\\1</strong>"],
        );
        format!("          {line}\n")
    });
    let message = if let Some(m) = unauthorized_message {
        format!("\n      <p>{}</p>", esc(m))
    } else if with_context {
        let no_access = esc(&crate::i18n::t_inferred(
            l,
            "You don't have access to view this resource.",
            &[],
        ));
        format!("\n      <p>\n{pub_line}        {no_access}\n      </p>")
    } else {
        String::new()
    };
    let content = format!(
        "<div id=\"unauthorized_message\" class=\"ic-Error-page\">\n      <img class=\"ic-Error-img\" role=\"presentation\" alt=\"\" aria-hidden=\"true\" src=\"/images/{img}.svg\">\n{heading}{message}\n{banner}</div>"
    );

    // `store_location`; rendering sweeps the incoming flash
    let now = req.ctx.clock.now().timestamp();
    let mut sess = SessionHash::from_headers(key, headers, now);
    use crate::routes::auth::session_cookie::{clean_return_to, SessionVal};
    match clean_return_to(&req.fullpath, &req.base_url()) {
        Some(url) => sess.set_str("return_to", &url),
        None => sess.set("return_to", SessionVal::Nil),
    }

    let mut body_classes = Vec::with_capacity(2);
    if req.params.has("embedded") {
        body_classes.push("embedded");
    }
    body_classes.push("full-width");
    let unauth_title = crate::i18n::t(l, "shared.unauthorized.titles.unauthorized_action", "Unauthorized", &[]);
    let mut page = wrap(Page {
        title: Some(format!("  {unauth_title}\n")),
        body_classes,
        active_tab: active_tab.map(Into::into),
        context_in_env: true,
        instui_topnav,
        content,
        js_env_from_view: !with_context,
        ..Page::default()
    });
    page.tabs = None;
    if !page.instui_topnav || !shell.flag(Owner::Root, "instui_nav") {
        page.crumbs.clear();
        page.crumb_ids.clear();
    }
    // the incoming flash is swept; a key the action set to nil
    // (`flash[:notice] = nil`) is this request's, so it stays, as nil
    if page.flash_cleared.is_empty() {
        sess.delete("flash");
    } else {
        use crate::routes::auth::session_cookie::{SessionVal, marshal_hash};
        let flashes = page.flash_cleared.iter().map(|k| (SessionVal::str_utf8(k), SessionVal::Nil)).collect();
        sess.set(
            "flash",
            marshal_hash(vec![("discard", SessionVal::Array(Vec::new())), ("flashes", SessionVal::Hash(flashes, None))]),
        );
    }
    let set_cookie = sess.to_set_cookie(key, now);
    let mut res = page::render(req, shell, page).await?;
    crate::page::broken_links::defer(req, &mut res, link);
    *res.status_mut() = StatusCode::UNAUTHORIZED;
    res.headers_mut().append(header::SET_COOKIE, set_cookie);
    res.extensions_mut().insert(page::FlashSwept);
    Ok(res)
}

/// `flash[kind] = message; redirect_to location` in test mode.
fn redirect_with_flash(
    req: &Req,
    headers: &axum::http::HeaderMap,
    location: &str,
    kind: &str,
    message: &str,
) -> Result<Response, Fallback> {
    use crate::routes::auth::session_cookie::{SessionHash, SessionVal, marshal_hash};
    let key = &req.ctx.app.cookie_key;
    let now = req.ctx.clock.now().timestamp();
    let mut sess = SessionHash::from_headers(key, headers, now);
    let msg = SessionVal::Str(message.as_bytes().to_vec(), canvas_core::marshal::Encoding::Utf8);
    sess.set(
        "flash",
        marshal_hash(vec![
            ("discard", SessionVal::Array(Vec::new())),
            ("flashes", marshal_hash(vec![(kind, msg)])),
        ]),
    );
    let cookie = sess.to_set_cookie(key, now);
    let mut res = crate::routes::modules::redirect_302(location, true)?;
    res.headers_mut().append(axum::http::header::SET_COOKIE, cookie);
    Ok(res)
}

/// `shared/_event_list` (`upcoming: true`, `period: :one_week`) items: the first three shown
/// (four when there are exactly four), the rest hidden behind "N more in the next week".
fn upcoming_events_html(
    l: &str,
    events: &[(i64, Option<String>, Option<chrono::NaiveDateTime>)],
    base_url: &str,
    now: chrono::NaiveDateTime,
    zone: &crate::routes::calendar::tz::CalTz,
) -> String {
    use chrono::Datelike;
    // `datetime_string` in `Time.zone`
    let now = zone.utc_to_local(now);
    if events.is_empty() {
        let nothing = esc(&crate::i18n::t(
            l,
            "shared.event_list.nothing_one_week",
            "Nothing for the next week",
            &[],
        ));
        return format!("    <li>\n      <small>\n          {nothing}\n      </small>\n    </li>\n");
    }
    let mut sorted: Vec<_> = events.iter().collect();
    sorted.sort_by_key(|(_, title, start)| (start.is_none(), *start, title.as_deref().unwrap_or("").to_lowercase()));
    let shown = if sorted.len() == 4 { 4 } else { 3 };
    let ev_aria = esc(&crate::i18n::t_inferred(l, "Event", &[]));
    let mut out = String::new();
    for (i, (_, title, start)) in sorted.iter().enumerate() {
        let style = if i >= shown { "display: none;" } else { "" };
        let (month, year, when) = match start {
            Some(t) => {
                let t = zone.utc_to_local(*t);
                (t.month(), t.year(), crate::i18n::datetime_string_event(l, t, now))
            }
            None => (now.month(), now.year(), String::new()),
        };
        out.push_str(&format!(
            "      \n<li style=\"{style}\" class=\"event\">\n\n\n  <a\n    data-track-category=\"dashboard\"\n    data-track-label=\"recent event\"\n    href=\"{base_url}/calendar?month={month}&amp;year={year}\"\n  >\n    <i class=\"icon-calendar-day\" aria-label=\"{ev_aria}\"></i>\n    <div class=\"event-details\">\n      <b class=\"event-details__title\">{}</b>\n      <p>\n          {when}\n      </p>\n    </div>\n  </a>\n\n\n</li>\n\n",
            esc(title.as_deref().unwrap_or(""))
        ));
    }
    if sorted.len() > shown {
        let n_str = (sorted.len() - shown).to_string();
        let more = esc(&crate::i18n::t(
            l,
            "shared.event_list.more_events_one_week_future",
            "%{count_of_events} more in the next week",
            &[("count_of_events", &n_str)],
        ));
        out.push_str(&format!(
            "    <li>\n      <a href=\"#\" class=\"more_link\">\n            {more}\n        &hellip;</a>\n    </li>\n"
        ));
    }
    out
}

/// `groups#show` with `params[:join]` or `params[:leave]`, before
/// `authorized_action(:read)`. `None` when neither applies (no right, or no
/// membership to leave) and the page renders as usual.
enum JoinOutcome {
    Continue,
    Done(Response),
    Pending,
}

async fn join_or_leave(
    req: &Req,
    shell: &Shell,
    headers: &axum::http::HeaderMap,
    gid: i64,
    join: bool,
    leave: bool,
    can_read: bool,
) -> Result<JoinOutcome, Fallback> {
    use canvas_policy::enrollment_facts::GroupScope;
    use canvas_policy::ids::UserId;
    let pool = req.ctx.app.db.default_pool();
    let me = shell.user.id;
    let group = gdb::find_group(pool, gid).await?.ok_or(Fallback::NOT_FOUND)?;
    let call = crate::api::Call {
        ctx: req.ctx.clone(),
        params: req.params.clone(),
        enc: crate::api::json::Encoding { string_ids: false },
        origin: req.base_url(),
    };
    let scope = GroupScope { users: vec![UserId(me)], groups: vec![gid], ..Default::default() };
    let mut perm = crate::routes::courses::Perm::load(&call, &scope).await?;
    let grants = |right: &'static str| {
        move |p: &Policy| p.facts.group_facts.groups.get(&gid).is_some_and(|g| p.grants(g, Some(UserId(me)), right))
    };
    let l = shell.locale.as_str();
    let name = group.name.clone().unwrap_or_default();
    let groups_url = |ctx_type: &str| {
        let seg = if ctx_type == "Account" { "accounts" } else { "courses" };
        format!("{}/{seg}/{}/groups", shell.base_url, group.context_id)
    };
    if join && perm.ask(grants("join")).await? {
        let cat = match group.group_category_id {
            Some(cid) => gdb::find_active_group_category(pool, cid).await?,
            None => None,
        };
        let role = cat.as_ref().and_then(|c| c.role.as_deref());
        // `full?`
        if role != Some("student_organized") {
            let limit = group.max_membership.or_else(|| cat.as_ref().and_then(|c| c.group_limit));
            if let Some(lim) = limit {
                let count = gdb::group_members_counts(pool, &[gid]).await?.first().map_or(0, |(_, c)| *c);
                if count >= i64::from(lim) {
                    // `course_groups_url(@group.context)`
                    let to = format!("{}/courses/{}/groups", shell.base_url, group.context_id);
                    let msg = crate::i18n::t(l, "groups.errors.group_full", "The group is full.", &[]);
                    return redirect_with_flash(req, headers, &to, "error", &msg).map(JoinOutcome::Done);
                }
            }
        }
        // `request_user` adds a "requested" membership; `auto_join` accepts
        // it outside communities, and a member can read. A pending request
        // renders `membership_pending`.
        let existing = gdb::find_group_membership_by_user(pool, gid, me).await?;
        let accepted = role != Some("communities") || existing.as_ref().is_some_and(|m| m.workflow_state == "accepted");
        match super::memberships::add_user(&call, &group, me, Some("requested"), false, false).await? {
            Ok(_) => {}
            Err(res) => return Ok(JoinOutcome::Done(res)),
        }
        if !accepted && !can_read {
            return Ok(JoinOutcome::Pending);
        }
        let msg = crate::i18n::t(l, "groups.notices.welcome", "Welcome to the group %{group_name}!", &[("group_name", &name)]);
        return redirect_with_flash(req, headers, &groups_url(&group.context_type), "notice", &msg)
            .map(JoinOutcome::Done)
            .map_err(|_| Fallback::AFTER_WRITE);
    }
    if leave
        && perm.ask(grants("leave")).await?
        && let Some(mem) = gdb::find_group_membership_by_user(pool, gid, me).await?
    {
        super::memberships::remove_membership(pool, &group, &mem, req.ctx.clock.now_naive()).await?;
        let msg = crate::i18n::t(
            l,
            "groups.notices.goodbye",
            "You have removed yourself from the group %{group_name}.",
            &[("group_name", &name)],
        );
        return redirect_with_flash(req, headers, &groups_url(&group.context_type), "notice", &msg)
            .map(JoinOutcome::Done)
            .map_err(|_| Fallback::AFTER_WRITE);
    }
    Ok(JoinOutcome::Continue)
}

/// The context `shared/_dashboard_messages` lists conference notices for,
/// with the context rights `WebConference`'s policy reads.
pub(crate) struct NoticeContext {
    pub context_type: &'static str,
    pub id: i64,
    pub can_read: bool,
    pub create: bool,
    pub delete: bool,
}

/// `shared/_dashboard_messages`' `users/_current_conference` notices: the
/// context's conferences that list the viewer and are `active?`. A course
/// (`courses#show`) asks `active?(allow_check: false)`; a group
/// (`groups#show`) asks `active?` of every one of its conferences, which
/// calls the plugin's API for any whose dates don't settle it (left to
/// Rails). The plugins register a `scheduled_date` user setting, but
/// none overrides `WebConference#scheduled_date`, which returns nil.
pub(crate) async fn conference_notices_html(req: &Req, shell: &Shell, at: &NoticeContext) -> Result<String, Fallback> {
    let pool = req.ctx.app.db.default_pool();
    let me = shell.user.id;
    let now = req.ctx.clock.now_naive();
    // `WebConference.active`: every registered web conferencing plugin
    let types: Vec<String> = ["Wimba", "BigBlueButton", "AdobeConnect", "Dimdim"].map(String::from).to_vec();
    let group = at.context_type == "Group";
    let mut active = std::collections::HashSet::new();
    if group {
        for c in gdb::list_context_conferences(pool, "Group", at.id, &types, None).await? {
            if super::conf_extra::active_for_policy(&req.ctx, &c).await? {
                active.insert(c.id);
            }
        }
    }
    // a course lists its conferences newest first; a group's have no order
    let mut mine = gdb::list_context_conferences(pool, at.context_type, at.id, &types, Some(me)).await?;
    if group {
        mine.sort_by_key(|c| c.id);
    }
    let current: Vec<_> = mine.iter().filter(|c| {
        if group {
            active.contains(&c.id)
        } else {
            super::conf_extra::active_by_dates(now, c.start_at, c.end_at, c.ended_at) == Some(true)
        }
    }).collect();
    // `can :join`: a listed user who can read the context
    if current.is_empty() || !at.can_read {
        return Ok(String::new());
    }
    let l = shell.locale.as_str();
    let zone = shell.zone()?;
    let ids: Vec<i64> = current.iter().map(|c| c.id).collect();
    let parts = gdb::list_conference_participants(pool, &ids).await?;
    let prefix = if group { format!("/groups/{}", at.id) } else { format!("/courses/{}", at.id) };
    let inv_lbl = esc(&crate::i18n::t(l, "global_message_icons.invitation", "invitation", &[]));
    let close_lbl = esc(&crate::i18n::t(l, "conferences.show.buttons.close", "End it now", &[]));
    let join_lbl = esc(&crate::i18n::t(l, "conferences.show.buttons.join", "Join it now", &[]));
    let mut out = String::new();
    for c in current {
        let raw_title = c.title.as_deref().unwrap_or("");
        let started_str = match c.started_at {
            Some(started) => {
                crate::i18n::time_string(l, zone.utc_to_local(started))
            }
            None => String::new(),
        };
        let attendees = parts
            .iter()
            .filter(|p| p.web_conference_id == c.id && p.participation_type.as_deref() == Some("attendee"))
            .count();
        let count_str = crate::i18n::t_count(
            l,
            "users.current_conference.participant_count",
            "1 participant",
            "%{count} participants",
            attendees as i64,
            &[],
        );
        let url = format!("{prefix}/conferences/{}", c.id);
        // TextHelper#mt escapes interpolations before translating, then
        // HTML-escapes the whole Markdown string. A trailing backslash
        // can change how Redcarpet parses the link's closing bracket.
        let literal = |value: &str| {
            let mut out = String::new();
            for c in value.split_ascii_whitespace().collect::<Vec<_>>().join(" ").chars() {
                if r"\`*_{}[]()#+-.!".contains(c) {
                    out.push('\\');
                }
                if c == '*' {
                    out.push('\\');
                }
                out.push(c);
            }
            out
        };
        let text = crate::i18n::t(
            l,
            "users.current_conference.current_conference_text",
            "You have been invited to join **[%{conference}](%{link_to_conference})**. It started at %{started_at} and has %{participant_count}.",
            &[
                ("conference", &literal(raw_title)),
                ("link_to_conference", &literal(&url)),
                ("started_at", &literal(&started_str)),
                ("participant_count", &literal(&count_str)),
            ],
        );
        let rendered = redcarpet::render_html(&esc(&text), "");
        let msg = rendered.trim();
        let msg = msg.strip_prefix("<p>").and_then(|s| s.strip_suffix("</p>")).unwrap_or(msg);
        // `can :close`: the initiator, or anyone who may delete, with `create_conferences`
        let close = if at.create && (c.user_id == me || at.delete) {
            format!(
                "        <a href=\"{url}/close\" class=\"btn btn-small close_conference_link\">\n          {close_lbl}\n        </a>\n"
            )
        } else {
            String::new()
        };
        out.push_str(&format!(
            "<div class=\"ic-notification conference\">\n  <div class=\"ic-notification__icon\" role=\"presentation\">\n    <i class=\"icon-invitation\"></i>\n    <span class=\"screenreader-only\">\n      {inv_lbl}\n    </span>\n  </div>\n  <div class=\"ic-notification__content\">\n    <div class=\"ic-notification__message notification_message\">\n      {msg}\n    </div>\n    <div class=\"ic-notification__actions\">\n{close}      <a target=\"_blank\" href=\"{url}/join\" class=\"Button Button--small Button--primary join_conference_link\">\n        {join_lbl}\n      </a>\n    </div>\n  </div>\n</div>\n"
        ));
    }
    Ok(out)
}
