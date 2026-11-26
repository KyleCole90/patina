//! HTML page handlers for `groups-collab`.
//!
//! `GET /courses/{course_id}/groups` and `GET /accounts/{account_id}/groups`
//! render on `CourseShell` / `AccountShell` (`groups/context_manage_groups` and
//! `groups/context_groups`). Other HTML views and web-form actions fall back to
//! Rails with named reasons.

use axum::extract::{Path, Request, State};
use axum::response::Response;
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

use super::proxy_with_reason;
use crate::AppState;
use crate::api::Fallback;
use crate::page::nav::{self, TabId};
use crate::page::{self, AccountShell, CourseShell, Crumb, Page, Req, Shell};
use crate::policy_flags::PolicyFlags;

pub async fn course_groups_html(
    State(app): State<AppState>,
    Path(course_id): Path<String>,
    req: Request,
) -> Response {
    page::serve(app, req, move |req| course_groups_page(req, course_id)).await
}

async fn course_groups_page(req: Req, raw_course: String) -> Result<Response, Fallback> {
    let course_id: i64 = raw_course.parse().map_err(|_| Fallback("non-numeric id"))?;
    if req.params.has("collaboration_state")
        || req.params.has("filter")
        || req.params.has("user_id")
        || req.params.has("section_restricted")
    {
        return Err(Fallback("groups HTML with query filters"));
    }

    let shell = Shell::load_k5(&req).await?;
    let extra = &[
        "read_roster",
        "read_as_admin",
        "manage_groups_add",
        "manage_groups_manage",
        "manage_groups_delete",
        "view_group_pages",
        "participate_as_student",
    ];
    let ctx = CourseShell::load_k5(&req, &shell, course_id, extra).await?;
    if !ctx.can("read_roster") {
        return Err(Fallback("groups HTML unauthorized"));
    }
    let people_enabled = ctx
        .tabs()
        .iter()
        .any(|t| t.id == TabId::Builtin(nav::TAB_PEOPLE));
    if !people_enabled {
        return Err(Fallback("groups HTML people tab disabled"));
    }

    let pool = req.ctx.app.db.default_pool();
    let me = shell.user.id;
    let course = gdb::find_course(pool, course_id)
        .await?
        .ok_or(Fallback("course row"))?;
    let course_name = course.name.clone().unwrap_or_default();

    let can_manage_any = ctx.can("manage_groups_add")
        || ctx.can("manage_groups_manage")
        || ctx.can("manage_groups_delete");

    let mut env = Map::new();
    if ctx.can("read_as_admin") {
        // `set_student_context_cards_js_env`: check if any student_context_card LTI tool exists
        if has_student_context_card_tool(pool, course_id, course.account_id).await? {
            return Err(Fallback("student_context_card LTI tool"));
        }
        env.insert("STUDENT_CONTEXT_CARDS_ENABLED".into(), json!(true));
        env.insert("student_context_card_tools".into(), json!([]));
    }

    let crumbs = vec![
        Crumb::link("People", format!("/courses/{course_id}/users")),
        Crumb::link("Groups", format!("/courses/{course_id}/groups")),
    ];

    let title = format!("Course Groups: {course_name}");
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
            gdb::list_context_group_categories_for_html(pool, "Course", course_id, Some(false))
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
                active_tab: Some("people"),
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
                active_tab: Some("people"),
                instui_topnav: true,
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

pub async fn account_groups_html(
    State(app): State<AppState>,
    Path(account_id): Path<String>,
    req: Request,
) -> Response {
    page::serve(app, req, move |req| account_groups_page(req, account_id)).await
}

async fn account_groups_page(req: Req, raw_account: String) -> Result<Response, Fallback> {
    let account_id: i64 = raw_account.parse().map_err(|_| Fallback("non-numeric id"))?;
    let shell = Shell::load(&req).await?;
    let extra = &[
        "read_roster",
        "manage_groups_add",
        "manage_groups_manage",
        "manage_groups_delete",
    ];
    let ctx = AccountShell::load(&req, &shell, account_id, extra).await?;
    let can_manage_any = ctx.can("manage_groups_add")
        || ctx.can("manage_groups_manage")
        || ctx.can("manage_groups_delete");
    if !ctx.can("read_roster") || !can_manage_any {
        return Err(Fallback("account groups HTML unauthorized"));
    }

    let pool = req.ctx.app.db.default_pool();
    let acc = gdb::find_account(pool, account_id)
        .await?
        .ok_or(Fallback("account row"))?;
    let root_id = if acc.root_account_id == 0 {
        acc.id
    } else {
        acc.root_account_id
    };
    let categories =
        gdb::list_context_group_categories_for_html(pool, "Account", account_id, Some(false))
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

    let acc_name = acc.name.unwrap_or_default();
    let page_spec = ctx.page(Page {
        title: Some(format!("Account Groups: {acc_name}")),
        js_bundles: vec!["manage_groups"],
        env,
        crumbs: vec![
            Crumb::link("Users", format!("/accounts/{account_id}/users")),
            Crumb::link("Groups", format!("/accounts/{account_id}/groups")),
        ],
        active_tab: Some("users"),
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

async fn has_student_context_card_tool(
    pool: &canvas_db::PgPool,
    course_id: i64,
    account_id: i64,
) -> Result<bool, Fallback> {
    let chain: Vec<i64> = canvas_db::serializer_rows::accounts_with_chain(pool, &[account_id])
        .await?
        .into_iter()
        .map(|a| a.id)
        .collect();
    Ok(gdb::has_student_context_card_tool(pool, course_id, &chain).await?)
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
        .map_err(|_| Fallback("feature flag query error"))?
    else {
        return Ok(false);
    };
    env.feature_enabled(&target, flag)
        .await
        .map_err(|_| Fallback("feature flag query error"))
}

pub async fn groups_index_html(State(app): State<AppState>, req: Request) -> Response {
    proxy_with_reason(app, req, "groups/index HTML view").await
}

pub async fn group_show_html(State(app): State<AppState>, req: Request) -> Response {
    proxy_with_reason(app, req, "groups/show HTML page (Group nav shell)").await
}

pub async fn collaborations_html(State(app): State<AppState>, req: Request) -> Response {
    proxy_with_reason(app, req, "collaborations HTML page / LTI redirect").await
}

pub async fn collaborations_write_fallback(State(app): State<AppState>, req: Request) -> Response {
    proxy_with_reason(app, req, "collaborations web write").await
}

pub async fn conferences_html(State(app): State<AppState>, req: Request) -> Response {
    proxy_with_reason(app, req, "conferences HTML page / BBB plugin").await
}

pub async fn conferences_write_fallback(State(app): State<AppState>, req: Request) -> Response {
    proxy_with_reason(app, req, "conferences web write / BBB plugin").await
}
