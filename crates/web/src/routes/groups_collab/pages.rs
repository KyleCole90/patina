//! HTML page handlers for `groups-collab`.
//!
//! `GET /courses/{course_id}/groups` and `GET /accounts/{account_id}/groups`
//! render on `CourseShell` / `AccountShell` (`groups/context_manage_groups` and
//! `groups/context_groups`). Other HTML views and web-form actions fall back to
//! Rails with named reasons.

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

use super::proxy_with_reason;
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

pub async fn group_show_html(
    State(app): State<AppState>,
    Path(id): Path<String>,
    req: Request,
) -> Response {
    page::serve(app, req, move |req| group_show_page(req, id)).await
}

async fn group_show_page(req: Req, raw_id: String) -> Result<Response, Fallback> {
    if raw_id.contains('.') {
        return Err(Fallback("groups#show format suffix"));
    }
    let gid: i64 = raw_id.parse().map_err(|_| Fallback("non-numeric id"))?;
    if req.params.has("join") || req.params.has("leave") {
        return Err(Fallback("groups#show join/leave"));
    }

    let shell = Shell::load(&req).await?;
    let extra = &["update", "create_forum", "read_announcements", "moderate_forum"];
    let ctx = GroupShell::load(&req, &shell, gid, extra).await?;

    if ctx.group.non_collaborative {
        return Ok(axum::http::StatusCode::UNAUTHORIZED.into_response());
    }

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
            if concluded {
                return Err(Fallback("groups#show concluded course"));
            }
        }
    }

    if !ctx.can("read") {
        return Err(Fallback("groups#show unauthorized"));
    }

    let pool = req.ctx.app.db.default_pool();
    let me = shell.user.id;

    if gdb::group_has_active_or_scheduled_conferences(pool, gid, me).await? {
        return Err(Fallback("groups#show active/scheduled conferences"));
    }
    if gdb::group_has_stream_items(pool, gid, me).await? {
        return Err(Fallback("groups#show stream items"));
    }
    if gdb::group_has_upcoming_events(pool, gid, now).await? {
        return Err(Fallback("groups#show upcoming events"));
    }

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
        .ok_or(Fallback("group show row"))?;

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
    let esc_name = esc(&gname);

    let mut content = String::with_capacity(2048);
    content.push_str("<div id=\"group_messages\">\n<div id='announcementWrapper'>\n</div>\n");
    if show_welcome {
        let msg = if has_future {
            "You've enrolled in one or more courses that have not started yet. Once\nthose courses are available, you will see information about them here\nand in the navigation on the left side. In the meantime, feel free to sign up for\nmore courses or set up your profile."
        } else {
            "You don't have any courses, so this page won't be very exciting for now.\nOnce you've created or signed up for courses, you'll start to see\nconversations from all of your classes."
        };
        content.push_str(&format!(
            "<div class=\"ic-notification\">\n  <div class=\"ic-notification__icon\" role=\"presentation\">\n    <i class=\"icon-info\"></i>\n    <span class=\"screenreader-only\">\n      information\n    </span>\n  </div>\n  <div class=\"ic-notification__content\">\n    <div class=\"ic-notification__message\">\n      <h4 class=\"ic-notification__title\">\n        Welcome to Canvas!\n      </h4>\n      <span class=\"notification_message\">\n        {msg}\n      <span>\n    </div>\n  </div>\n</div>\n"
        ));
    }
    if show_cc_prefs {
        content.push_str(
            "<div class=\"ic-notification\">\n  <div class=\"ic-notification__icon\" role=\"presentation\">\n    <i class=\"icon-info\"></i>\n    <span class=\"screenreader-only\">\n      information\n    </span>\n  </div>\n  <div class=\"ic-notification__content\">\n    <div class=\"ic-notification__message\">\n      <h4 class=\"ic-notification__title\">\n        Notifications.\n      </h4>\n      <span class=\"notification_message\">\n        Tell us how and when you would like to be notified of events in Canvas.\n      </span>\n    </div>\n    <div class=\"ic-notification__actions\">\n      <a class=\"Button Button--small Button--primary element_toggler_inst_focus_ring\" role=\"button\" href=\"/profile/communication\">Notification Preferences</a>\n    </div>\n  </div>\n</div>\n",
        );
    }
    if instui_nav {
        content.push_str(&format!(
            "<div class=\"page_header_container\">\n  <h1 class=\"page_header\">\n    Recent Activity in {esc_name}\n  </h1>\n  <div class=\"actions_buttons-container\">\n"
        ));
        if can_create_ann {
            content.push_str(&format!(
                "    <a href=\"/groups/{gid}/announcements#new\" title=\"Add Announcement\" id=\"add-announcement\" class=\"Button button-sidebar-wide hide-on-mobile\">\n      <i class=\"icon-plus\" role=\"presentation\"></i>\n      Announcement\n    </a>\n"
            ));
        }
        if can_update {
            content.push_str(
                "    <a href=\"#\" id=\"edit_group\" title=\"Edit Group\" class=\"Button Button--primary button-sidebar-wide\">\n      <i class=\"icon-edit\" role=\"presentation\"></i>\n      Edit Group\n    </a>\n    <div id=\"student-group-dialog-mount-point\"></div>\n",
            );
        }
        if can_create_ann {
            content.push_str(&format!(
                "    <a href=\"/groups/{gid}/announcements#new\" title=\"Add Announcement\" id=\"add-announcement\" class=\"Button button-sidebar-wide show-only-on-mobile\">\n      <i class=\"icon-plus\" role=\"presentation\"></i>\n      Announcement\n    </a>\n"
            ));
        }
        content.push_str("  </div>\n</div>\n");
    } else {
        content.push_str(&format!(
            "<div class=\"page_header_container\">\n    <h2 class=\"recent-activity-header\">\n        Recent Activity in {esc_name}\n    </h2>\n</div>\n"
        ));
    }
    content.push_str("<ul class=\"recent_activity unstyled_list\">\n</ul>\n");
    if !show_welcome {
        content.push_str(
            "<div class=\"ic-notification\">\n  <div class=\"ic-notification__icon\" role=\"presentation\">\n    <i class=\"icon-info\"></i>\n    <span class=\"screenreader-only\">\n      information\n    </span>\n  </div>\n  <div class=\"ic-notification__content\">\n    <div class=\"ic-notification__message\">\n      <div class=\"ic-notification__title no_recent_messages\">\n        No Recent Messages\n      </div>\n      <span class=\"notification_message\">\n      You don&#39;t have any messages to show in your stream yet.  Once you\nbegin participating in your courses you&#39;ll see this stream fill up\nwith messages from discussions, grading updates, private messages between\nyou and other users, etc.\n      </span>\n    </div>\n  </div>\n</div>\n",
        );
    }
    content.push_str("</div>\n");

    let mut right_side = String::with_capacity(1024);
    if !instui_nav {
        if can_update {
            right_side.push_str(
                "<div>\n  <a href=\"#\" id=\"edit_group\" title=\"Edit Group\" class=\"Button button-sidebar-wide\">\n    <i class=\"icon-edit\" role=\"presentation\"></i>\n    Edit Group\n  </a>\n</div>\n<div id=\"student-group-dialog-mount-point\"></div>\n",
            );
        }
        if can_create_ann {
            right_side.push_str(&format!(
                "<div>\n  <a href=\"/groups/{gid}/announcements#new\" title=\"Add Announcement\" id=\"add-announcement\" class=\"Button button-sidebar-wide\">\n    <i class=\"icon-plus\" role=\"presentation\"></i>\n    Announcement\n  </a>\n</div>\n"
            ));
        }
    }
    right_side.push_str(&format!(
        "<div class=\"events_list\n  coming_up\"\n>\n  <div class=\"h2 shared-space\">\n    <h2>Coming Up</h2>\n      <a\n        class='event-list-view-calendar icon-calendar-day standalone-icon element_toggler_inst_focus_ring'\n        href='{}/calendar?include_contexts=group_{gid}'\n      >\n        View Calendar\n      </a>\n  </div>\n  <ul class=\"right-side-list events\">\n    <li>\n      <small>\n          Nothing for the next week\n      </small>\n    </li>\n  </ul>\n</div>\n",
        shell.base_url
    ));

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
    let title = format!("{gname}: {full_name}");

    let head_extra = if grow.workflow_state == "available" {
        format!(
            "<link rel=\"alternate\" type=\"application/atom+xml\" title=\"Group Atom Feed\" href=\"{}/feeds/groups/group_{}.atom\" />",
            shell.base_url, grow.uuid
        )
    } else {
        String::new()
    };

    let mut env = Map::new();
    env.insert("student_mode".into(), json!(true));
    env.insert("group".into(), group_as_json_for_show(&grow));
    env.insert("group_category".into(), Value::Null);

    let page = ctx.page_with_parent_crumb(Page {
        title: Some(title),
        js_bundles: vec!["dashboard", "past_global_alert", "student_group_dialog"],
        css_bundles: vec!["dashboard"],
        env,
        active_tab: Some("home"),
        instui_topnav: true,
        head_extra,
        content,
        right_side: Some(right_side),
        ..Page::default()
    });
    page::render(&req, &shell, page).await
}

fn group_as_json_for_show(g: &gdb::GroupShowRow) -> Value {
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
    Value::Object(m)
}

/// `GET /groups/:group_id/users` (`ContextController#roster` for `Group`).
pub(crate) async fn group_roster_page_inner(
    req: Req,
    raw_group: String,
) -> Result<Response, Fallback> {
    if raw_group.contains('.') {
        return Err(Fallback("group roster format suffix"));
    }
    let gid: i64 = raw_group
        .parse()
        .map_err(|_| Fallback("non-numeric group_id"))?;
    let shell = Shell::load(&req).await?;
    if shell.avatars_enabled {
        return Err(Fallback("group roster with avatars enabled"));
    }
    let extra = &["read_roster", "manage_students"];
    let ctx = GroupShell::load(&req, &shell, gid, extra).await?;
    if !ctx.can("read_roster") {
        return Err(Fallback("context#roster group unauthorized"));
    }

    let pool = req.ctx.app.db.default_pool();
    let me = shell.user.id;
    let now = req.ctx.clock.now_naive();

    if let Some(pc) = &ctx.parent_course {
        if gdb::user_has_section_restricted_enrollment(pool, pc.id, me).await? {
            return Err(Fallback("context#roster group section restrictions"));
        }
    }

    let course_filter = if ctx.can("read_as_admin") {
        None
    } else {
        ctx.parent_course.as_ref().map(|c| c.id)
    };
    let members = gdb::group_roster_members(pool, gid, course_filter).await?;
    let instructors = if let Some(pc) = &ctx.parent_course {
        gdb::course_participating_instructors(pool, pc.id).await?
    } else {
        vec![]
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

    let is_teacher = ctx.can("manage_students");
    let gname = ctx.group.name.clone().unwrap_or_default();

    let mut content = String::with_capacity(2048);
    content.push_str(&format!(
        "<div class=\"ic-Action-header\">\n\
           <div class=\"ic-Action-header__Primary\">\n\
             <h1 class=\"screenreader-only\">People</h1>\n\
           </div>\n\
           <div class=\"ic-Action-header__Secondary\">\n\
             <div id=\"people-options\" class=\"al-dropdown__container\" style=\"position: relative;\">\n\
               <button type=\"button\" class=\"al-trigger Button\">\n\
                 <i class=\"icon-more\" aria-hidden=\"true\"></i>\n\
                 <span class=\"screenreader-only\">More Options</span>\n\
               </button>\n\
               <ul class=\"al-options\" role=\"menu\" tabindex=\"0\" aria-hidden=\"true\">\n\
                 <li role=\"presentation\">\n\
                   <a href=\"/groups/{gid}/user_services\"><i class=\"icon-link\"></i>View Registered Services</a>\n\
                 </li>\n\
               </ul>\n\
             </div>\n\
           </div>\n\
         </div>\n\
         <div class=\"roster-container\">\n\
           <div class=\"roster roster-column student_roster\">\n\
             <h2>Group Members</h2>\n\
             <ul class=\"user-list\">\n"
    ));

    for u in &members {
        let name = u.name.as_deref().unwrap_or("");
        let short = u.short_name.as_deref().unwrap_or(name);
        let display = if is_teacher { name } else { short };
        content.push_str(&format!(
            "      <li class=\"user-list__item\" id=\"user_{}\">\n\
               <div class=\"user-list__item-details\">\n\
                 <a href=\"/groups/{gid}/users/{}\" class=\"user_name\">\n\
                   {}",
            u.id,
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
        content.push_str(
            "  <div class=\"roster roster-column teacher_roster\">\n\
               <h2>Teachers &amp; TAs</h2>\n\
               <ul class=\"user-list\">\n",
        );
        for t in &instructors {
            let name = t.name.as_deref().unwrap_or("");
            let short = t.short_name.as_deref().unwrap_or(name);
            content.push_str(&format!(
                "      <li class=\"user-list__item\" id=\"user_{}\">\n\
                   <div class=\"user-list__item-details\">\n\
                     <a href=\"/courses/{}/users/{}\" class=\"user_name\">\n\
                       {}",
                t.id,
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

    let page = ctx.page(Page {
        title: Some(format!("Group Roster: {gname}")),
        js_bundles: vec!["context_roster_groups"],
        css_bundles: vec!["roster", "addpeople"],
        crumbs: vec![Crumb::link("People", format!("/groups/{gid}/users"))],
        active_tab: Some("people"),
        instui_topnav: true,
        content,
        ..Page::default()
    });
    page::render(&req, &shell, page).await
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
