//! `GET /users/:id` (`users#show`, HTML), rendering `users/show.html.erb`
//! with `_name`, `_logins`, `_observers` and `_enrollment`.
//!
//! Served with no context params, for a target the viewer may see in full
//! whose logins all live in the domain root account. Rails keeps: deleted
//! users, avatars, pronouns, login history, SSO or other-root logins, MFA,
//! observers, groups, admin accounts, split merges, outcomes, temporary
//! enrollments, course nicknames, and enrollments whose date state is stale.

use std::sync::OnceLock;

use axum::extract::{Path, Request, State};
use axum::response::Response;
use canvas_db::courses_rows as cdb;
use canvas_db::users_rows as sdb;
use canvas_policy::Policy;
use canvas_policy::ids::{AccountId, CourseId, UserId};
use canvas_policy::load::{Scope, load};
use serde_json::{Map, Value, json};

use super::parse_local_id;
use crate::AppState;
use crate::api::Fallback;
use crate::page::error_pages::ErrorAt;
use crate::page::{self, AccountShell, Crumb, Page, Req, Shell};
use crate::policy_flags::PolicyFlags;
use crate::routes::accounts::pages::course_roles_json;

pub async fn show(State(app): State<AppState>, Path(id): Path<String>, req: Request) -> Response {
    let headers = req.headers().clone();
    page::serve(app, req, move |r| show_page(r, id, None, headers)).await
}

/// `GET /accounts/:account_id/users/:id`: the same page inside the account's shell.
pub async fn show_in_account(
    State(app): State<AppState>,
    Path((account_id, id)): Path<(String, String)>,
    req: Request,
) -> Response {
    let headers = req.headers().clone();
    page::serve(app, req, move |r| show_page(r, id, Some(account_id), headers)).await
}

/// `I18nTimeZone.all` as `{ name, name_with_hour_offset }` (en).
fn timezones() -> &'static Value {
    static TZ: OnceLock<Value> = OnceLock::new();
    TZ.get_or_init(|| serde_json::from_str(include_str!("../courses/timezones.json")).expect("timezones.json"))
}

fn esc(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            _ => out.push(c),
        }
    }
    out
}

const ACCOUNT_RIGHTS: &[&str] = &[
    "manage_user_logins",
    "manage_sis",
    "read_sis",
    "become_user",
    "manage_dsr_requests",
    "manage_site_settings",
    "temporary_enrollments_add",
    "temporary_enrollments_edit",
    "temporary_enrollments_delete",
    "allow_course_admin_actions",
    "add_ta_to_course",
    "add_student_to_course",
    "add_teacher_to_course",
    "add_designer_to_course",
    "add_observer_to_course",
    "allow_course_admin_actions",
    "add_student_to_course",
    "add_teacher_to_course",
    "add_ta_to_course",
    "add_designer_to_course",
    "add_observer_to_course",
    "remove_student_from_course",
    "remove_teacher_from_course",
    "remove_ta_from_course",
    "remove_designer_from_course",
    "remove_observer_from_course",
];

const USER_RIGHTS: &[&str] = &[
    "read_full_profile",
    "read",
    "manage",
    "manage_user_details",
    "rename",
    "merge",
    "view_statistics",
    "view_user_generated_access_tokens",
    "generate_observer_pairing_code",
    "read_email_addresses",
    "read_reports",
];

struct EnrollmentView {
    row: sdb::ShowEnrollmentRow,
    user_id: i64,
    can_delete: bool,
}

/// `Enrollment::STATE_RANK` and `TYPE_RANKS[:default]`.
fn state_rank(s: &str) -> Option<u8> {
    Some(match s {
        "active" => 0,
        "invited" | "creation_pending" => 1,
        "completed" => 2,
        "inactive" => 3,
        "rejected" => 4,
        "deleted" => 5,
        _ => return None,
    })
}

fn type_rank(t: &str) -> Option<u8> {
    Some(match t {
        "TeacherEnrollment" => 0,
        "TaEnrollment" => 1,
        "DesignerEnrollment" => 2,
        "StudentEnrollment" => 3,
        "StudentViewEnrollment" => 4,
        "ObserverEnrollment" => 5,
        _ => return None,
    })
}

/// `render_unauthorized_action` before `@context ||= @user`: the account
/// from the route, or no context.
async fn unauthorized(
    req: &Req,
    shell: &Shell,
    headers: &axum::http::HeaderMap,
    account_id: Option<i64>,
) -> Result<Response, Fallback> {
    use crate::routes::groups_collab::pages as gp;
    match account_id {
        Some(id) => gp::render_unauthorized_in_account(req, shell, headers, id, None).await,
        None => gp::render_unauthorized_no_context(req, shell, headers).await,
    }
}

fn readable_type(t: &str) -> &'static str {
    match t {
        "TeacherEnrollment" => "Teacher",
        "TaEnrollment" => "TA",
        "DesignerEnrollment" => "Designer",
        "ObserverEnrollment" => "Observer",
        _ => "Student",
    }
}

async fn show_page(
    req: Req,
    raw_id: String,
    account_raw: Option<String>,
    headers: axum::http::HeaderMap,
) -> Result<Response, Fallback> {
    if ["account_id", "course_id", "group_id", "include_deleted_users"].iter().any(|k| req.params.has(k)) {
        return Err(Fallback("users#show with context params"));
    }
    let shell = Shell::load(&req).await?;
    let target_id = parse_local_id(&raw_id)?;
    let pool = req.ctx.app.db.default_pool();
    let me = shell.user.id;
    let root_id = shell.root.id;
    let now = req.ctx.clock.now_naive();
    // `get_context`: the user must be one of the account's `all_users`
    let account_id = match account_raw.as_deref() {
        None => None,
        Some(raw) => {
            // `get_context`: `api_find(Account.active, ...)`
            let id = crate::api::find::account_id(&req.ctx, raw)
                .await?
                .ok_or_else(|| Fallback::not_found_at(ErrorAt::default()))?;
            if id != root_id {
                return Err(Fallback("users#show non-root account context"));
            }
            if !canvas_db::accounts_ext_rows::user_associated_with_account(pool, id, target_id).await? {
                // `@context.all_users` finds nobody: `render_unauthorized_action` in the account
                return unauthorized(&req, &shell, &headers, Some(id)).await;
            }
            Some(id)
        }
    };
    let Some(user) = sdb::show_user(pool, target_id).await? else {
        return unauthorized(&req, &shell, &headers, account_id).await;
    };
    if user.workflow_state == "deleted" {
        return Err(Fallback("users#show deleted user"));
    }
    let enrollments = sdb::show_enrollments(pool, target_id).await?;
    let course_ids: Vec<CourseId> = {
        let mut v: Vec<i64> = enrollments.iter().map(|e| e.course_id).collect();
        v.sort_unstable();
        v.dedup();
        v.into_iter().map(CourseId).collect()
    };
    let facts = load(
        pool,
        &Scope {
            users: vec![UserId(me), UserId(target_id)],
            accounts: vec![AccountId(root_id), AccountId(shell.site_admin)],
            courses: course_ids.clone(),
        },
    )
    .await?;
    if !facts.users.contains_key(&UserId(target_id)) {
        return Err(Fallback("users#show target user facts"));
    }
    let fenv = canvas_flags::Env {
        pool,
        registry: &req.ctx.app.flags,
        site_admin_id: Some(shell.site_admin),
        domain_root_account_id: Some(root_id),
        local: req.ctx.app.test_mode,
    };
    let root_target = canvas_flags::Target::account(&fenv, root_id).await?;
    let temporary_enrollments = fenv.feature_enabled(&root_target, "temporary_enrollments").await?;
    for flag in ["user_session_termination", "course_admin_role_masquerade_permission_check"] {
        if fenv.feature_enabled(&root_target, flag).await? {
            return Err(Fallback("users#show root feature flag"));
        }
    }

    // user rights, the site admin's `manage_user_logins`, and per enrollment
    // course `read` (the account-admin rule) and the granular removal right
    struct Rights {
        user: Vec<bool>,
        site_admin_logins: bool,
        root_subset: bool,
        courses: Vec<(CourseId, [bool; 6])>,
    }
    let me_id = Some(UserId(me));
    let rights = PolicyFlags::new(&req.ctx.app.flags)
        .settle(&fenv, |flags| {
            let p = Policy::new(&facts, flags, now);
            let t = &p.facts.users[&UserId(target_id)];
            Rights {
                user: USER_RIGHTS.iter().map(|r| p.grants(t, me_id, r)).collect(),
                site_admin_logins: p.grants(p.account(AccountId(shell.site_admin)), me_id, "manage_user_logins"),
                root_subset: p.has_subset_of_account_permissions(UserId(target_id), me_id, AccountId(root_id)),
                courses: course_ids
                    .iter()
                    .map(|cid| {
                        let c = &p.facts.courses[cid];
                        let g = |r: &str| p.grants(c, me_id, r);
                        (
                            *cid,
                            [
                                g("manage_students") || g("allow_course_admin_actions") || g("read_roster"),
                                g("remove_teacher_from_course"),
                                g("remove_ta_from_course"),
                                g("remove_designer_from_course"),
                                g("remove_observer_from_course"),
                                g("remove_student_from_course"),
                            ],
                        )
                    })
                    .collect(),
            }
        })
        .await?;
    let ur = |r: &str| rights.user[USER_RIGHTS.iter().position(|x| *x == r).expect("user right")];
    if !ur("read_full_profile") {
        return unauthorized(&req, &shell, &headers, account_id).await;
    }
    // `users/_logins` for a site admin login manager: every root account's
    // password policy and an account picker
    let site_admin_login_env = if rights.site_admin_logins {
        let roots = sdb::active_root_accounts(pool).await?;
        if roots.iter().any(|(_, _, st)| st.as_deref().is_some_and(|s| s.contains("password_policy"))) {
            return Err(Fallback("users#show site admin login options password policy"));
        }
        let policies: Map<String, Value> = roots
            .iter()
            .map(|(id, _, _)| (id.to_string(), json!({ "minimum_character_length": "8", "maximum_login_attempts": "10" })))
            .collect();
        let mut options: Vec<(String, i64)> = roots
            .iter()
            .map(|(id, name, _)| (name.clone().unwrap_or_else(|| format!("Unnamed Account ({id})")), *id))
            .collect();
        options.sort_by(|a, b| a.0.as_bytes().cmp(b.0.as_bytes()));
        if options.windows(2).any(|w| w[0].0 == w[1].0) {
            return Err(Fallback("users#show site admin login options name ties"));
        }
        let options: Vec<Value> = options.into_iter().map(|(label, value)| json!({ "label": label, "value": value })).collect();
        Some((Value::Object(policies), Value::Array(options)))
    } else {
        None
    };
    let acct = AccountShell::load(&req, &shell, root_id, ACCOUNT_RIGHTS).await?;

    // what the port leaves to Rails
    if shell.avatars_enabled {
        return Err(Fallback("users#show avatars"));
    }
    if user.pronouns.as_deref().is_some_and(|p| !p.is_empty()) {
        return Err(Fallback("users#show pronouns"));
    }
    if user.time_zone.as_deref().is_some_and(|t| !t.is_empty()) {
        return Err(Fallback("users#show target time zone"));
    }
    if user.has_otp {
        return Err(Fallback("users#show reset_mfa"));
    }
    if user.sortable_name.is_none() {
        return Err(Fallback("users#show computed sortable_name"));
    }
    let extras = sdb::show_extras(pool, target_id, root_id).await?;
    // account_users render nothing on the page; their rights are in the facts
    if extras.group_memberships || extras.observers || extras.splittable || extras.root_outcomes {
        return Err(Fallback("users#show admin, group, observer, merge or outcome rows"));
    }
    if canvas_db::serializer_course_rows::has_course_nicknames(pool, me).await? {
        return Err(Fallback("users#show course nicknames"));
    }
    if shell.root_settings.get("password_policy").is_some() || shell.root_settings.truthy("admins_can_change_passwords") {
        return Err(Fallback("users#show password policy"));
    }
    if shell.root_settings.get("self_registration").is_some() {
        return Err(Fallback("users#show self registration"));
    }
    if sdb::has_non_canvas_auth(pool, root_id).await? {
        return Err(Fallback("users#show delegated auth"));
    }
    let pv_mode = canvas_db::page_views::mode(pool).await?;
    let show_page_views = match pv_mode {
        canvas_db::page_views::PageViewMode::Disabled => false,
        canvas_db::page_views::PageViewMode::Db => ur("view_statistics"),
        canvas_db::page_views::PageViewMode::Unsupported => return Err(Fallback("users#show page views mode")),
    };

    let logins = cdb::login_pseudonyms(pool, target_id).await?;
    for p in &logins {
        if p.authentication_provider_id.is_some() || p.account_id != root_id {
            return Err(Fallback("users#show sso or other-root login"));
        }
        if p.unique_ids.as_deref().is_some_and(|u| u != "{}") {
            return Err(Fallback("users#show login unique_ids"));
        }
        if p.last_request_at.is_some() || p.last_login_at.is_some() || p.current_login_at.is_some() {
            return Err(Fallback("users#show login history"));
        }
    }
    if logins.len() > 1 {
        return Err(Fallback("users#show several logins"));
    }

    // pseudonym rights (`Pseudonym#set_policy`); every login is in the root
    let root_logins = acct.can("manage_user_logins");
    let ps_update = root_logins && rights.root_subset && ur("read");
    let ps_manage_sis = acct.can("manage_sis") && ps_update;
    let can_add_login = ps_update;

    // enrollments: visibility, date state, removal right, order
    let mut views = Vec::new();
    for e in enrollments {
        let Some(&(_, cr)) = rights.courses.iter().find(|(c, _)| c.0 == e.course_id) else {
            return Err(Fallback("users#show course facts"));
        };
        if me != target_id && !cr[0] {
            return Err(Fallback("users#show enrollment visibility"));
        }
        if e.temporary_source.is_some() || e.associated_user_id.is_some() || e.kind == "StudentViewEnrollment" {
            return Err(Fallback("users#show temporary, linked or fake student enrollment"));
        }
        // `creation_pending` (a student in an unpublished course) renders its
        // workflow state and `get_display_state`'s "Pending"
        let cached = e.state_current
            && !e.restricted_access
            && matches!(e.workflow_state.as_str(), "active" | "invited" | "completed" | "creation_pending")
            && e.date_state.as_deref() == Some(e.workflow_state.as_str());
        if !cached || !e.role_built_in || e.course_name.is_none() {
            return Err(Fallback("users#show enrollment state or role"));
        }
        if e.section_name.as_deref().is_some_and(|s| Some(s) != e.course_name.as_deref()) {
            return Err(Fallback("users#show enrollment section name"));
        }
        let can_delete = match e.kind.as_str() {
            "TeacherEnrollment" => cr[1],
            "TaEnrollment" => cr[2],
            "DesignerEnrollment" => cr[3],
            "ObserverEnrollment" => cr[4],
            _ => cr[5],
        } && (target_id != me || acct.can("allow_course_admin_actions"));
        views.push(EnrollmentView { row: e, user_id: target_id, can_delete });
    }
    let key = |v: &EnrollmentView| {
        (
            state_rank(&v.row.workflow_state).unwrap_or(9),
            type_rank(&v.row.kind).unwrap_or(9),
            v.row.course_name.clone().unwrap_or_default(),
        )
    };
    // Rails sorts its unordered rows with a stable sort: ties keep SQL order
    let sql_order = sdb::show_enrollment_order(pool, target_id).await?;
    let pos = |id: i64| sql_order.iter().position(|&x| x == id).unwrap_or(usize::MAX);
    views.sort_by_key(|v| pos(v.row.id));
    views.sort_by_key(key);

    // `masquerade`: someone else with `become_user` on the root, a target
    // with a login and no admin role
    let can_masquerade = target_id != me && acct.can("become_user") && !logins.is_empty();

    let base = req.base_url();
    let name = user.name.clone().unwrap_or_default();
    let short = user.short_name.clone().filter(|s| !s.is_empty()).unwrap_or_else(|| name.clone());
    if !name.chars().all(|c| c.is_ascii_alphanumeric() || c == ' ') {
        return Err(Fallback("users#show message link escaping"));
    }

    let mut o = String::new();
    o.push_str("<div>\n<h1 class=\"screenreader-only\">User Profile</h1>\n");
    o.push_str(&format!("<h2>{} </h2>\n", esc(&short)));
    o.push_str("<style type=\"text/css\" media=\"screen\">\n  #user-info-fieldsets{\n    margin-bottom: 2em;\n  }\n  #user-info-fieldsets table th{\n    text-align: left;\n    padding-right: 2em;\n  }\n  ul.context_list .subtitle {\n    line-height: 1.0em;\n  }\n</style>\n");
    o.push_str("<div id=\"user-info-fieldsets\">\n");

    // users/_name
    o.push_str("<fieldset id=\"name_and_email\">\n<legend>Name and Email</legend>\n<table class=\"ic-table\">\n<tr>\n<td>\n<table class=\"profile_table details user_details\">\n");
    o.push_str(&format!(
        "<tr>\n<th>Full Name:</th>\n<td class=\"name\">{}</td>\n</tr>\n<tr>\n<th>Display Name:</th>\n<td class=\"short_name\">{}</td>\n</tr>\n<tr>\n<th>Sortable Name:</th>\n<td class=\"sortable_name\">{}</td>\n</tr>\n",
        esc(&name),
        esc(&short),
        esc(user.sortable_name.as_deref().unwrap_or("")),
    ));
    if ur("read_email_addresses") {
        let email = cdb::user_primary_email(pool, target_id).await?;
        o.push_str(&format!(
            "<tr>\n<th>Default Email:</th>\n<td class=\"email\" style=\"word-break: break-all\">{}</td>\n</tr>\n",
            esc(email.as_deref().unwrap_or(""))
        ));
    }
    o.push_str("<tr>\n<th>Time Zone:</th>\n<td class=\"time_zone\">None</td>\n</tr>\n");
    o.push_str("<td class=\"links\" colspan=\"2\" style=\"text-align: right; font-size: 0.8em; padding-top: 10px;\">\n");
    let mut links: Vec<String> = Vec::new();
    if ur("rename") {
        links.push("<a href=\"#\" class=\"edit_user_link\">Edit</a>".into());
    }
    if can_masquerade {
        links.push(format!("<a href=\"{base}/?become_user_id={target_id}\"> Act as User</a>"));
    }
    if ur("merge") {
        links.push(format!("<a class=\"merge_user_link\" href=\"{base}/users/{target_id}/admin_merge\">Merge with Another User</a>"));
    }
    if ur("manage_user_details") {
        links.push("<div style=\"display: inline;\" id=\"suspend-reactivate-link\"></div>".into());
    }
    // `allows_user_to_remove_from_account?(root)`: the first login's `delete`
    // (non-SIS: `update`; SIS: `manage_sis`), then `manage_sis` or no SIS
    // login of the viewer in the root
    // with no login, a new one (no SIS id) when the user has associated accounts
    let first_sis = match logins.first() {
        Some(first) => Some(first.sis_user_id.is_some()),
        None if sdb::has_account_associations(pool, target_id).await? => Some(false),
        None => None,
    };
    if let Some(sis) = first_sis {
        let can_delete = if sis { ps_manage_sis } else { ps_update };
        if can_delete && (ps_manage_sis || !sdb::has_active_sis_login_in(pool, me, root_id).await?) {
            links.push(format!(
                // write-safety: a link, not a write
                "<a href=\"{base}/accounts/{root_id}/users/{target_id}/delete\">Delete from {}</a>",
                esc(shell.root.name.as_deref().unwrap_or(""))
            ));
        }
    }
    if acct.can("manage_site_settings") {
        // write-safety: a link, not a write
        links.push(format!("<a class=\"destroy_user_link\" href=\"{base}/api/v1/users/{target_id}\">Delete from ALL accounts</a>"));
        // "Clear User Cache" needs `Canvas::CacheRegister.enabled?`, false
        // under the test config's null cache store
    }
    o.push_str(&links.join("\n|\n"));
    o.push_str("\n</td>\n</table>\n</td>\n<td>\n");
    o.push_str(LAST_LOGIN_NEVER);
    o.push_str("</td>\n</tr>\n</table>\n</fieldset>\n<div id=\"edit_user_details_mount_point\"></div>\n");

    // users/_logins
    let mut env = Map::new();
    let can_manage = ur("manage") || ur("manage_user_details");
    let mut js_bundles = vec!["user_name"];
    let mut css_bundles = vec!["roster_user", "context_list", "pairing_code"];
    if can_manage {
        css_bundles.push("user_logins");
        js_bundles.push("user_logins");
        // `:change_password` on the user's own Canvas login (`passwordable?`;
        // non-Canvas auth and `admins_can_change_passwords` fell back above)
        let passwordable = target_id == me;
        o.push_str(&logins_fieldset(&base, target_id, &logins, ps_update, ps_manage_sis, can_add_login, shell.root.name.as_deref().unwrap_or(""), passwordable));
    }
    js_bundles.push("user");

    // enrollments
    o.push_str("<fieldset id=\"courses\" class=\"\">\n<legend>Enrollments</legend>\n<div style=\"overflow: hidden; font-size: 0.8em;\" id=\"content\">\n");
    o.push_str(&format!(
        "<div id=\"courses_list\" style=\"{}\">\n<h3>Courses {}</h3>\n<div class=\"courses\" style=\"font-size: 1.2em\">\n<ul class=\"unstyled_list context_list\" style=\"margin-left: 5px; font-size: 0.9em; margin-bottom: 10px; max-height: 200px; overflow: auto; position: relative;\">\n",
        if views.is_empty() { "display: none;" } else { "" },
        if views.is_empty() { String::new() } else { format!("({})", views.len()) },
    ));
    for v in &views {
        o.push_str(&enrollment_li(&base, v, ur("read_reports")));
    }
    o.push_str("</ul>\n</div>\n</div>\n");
    let adminable = if extras.account_users { sdb::adminable_accounts(pool, target_id).await? } else { Vec::new() };
    if !adminable.is_empty() {
        o.push_str(&format!(
            "<h3>Accounts ({})</h3>\n<div class=\"accounts\" style=\"font-size: 1.2em\">\n<ul class=\"unstyled_list context_list\" style=\"margin-left: 5px; font-size: 0.9em; margin-bottom: 10px; max-height: 200px; overflow: auto; position: relative;\">\n",
            adminable.len()
        ));
        for (id, name) in &adminable {
            o.push_str(&format!(
                "<li>\n<a href=\"/accounts/{id}\">\n<span\nclass=\"name\"\nstyle=\"word-break: break-word\">\n{}\n</span>\n<span\nclass=\"subtitle\"\nstyle=\"word-break: break-word\">\n</span>\n</a>\n</li>\n",
                esc(name.as_deref().unwrap_or(""))
            ));
        }
        o.push_str("</ul>\n</div>\n");
    }
    if views.is_empty() && adminable.is_empty() {
        o.push_str("<div style=\"font-size: 1.2em;\">None yet.</div>\n");
    }
    o.push_str("</div>\n</fieldset>\n");
    if ur("view_user_generated_access_tokens") {
        o.push_str("<fieldset id=\"access_tokens\">\n<legend>Access Tokens</legend>\n<div id=\"user_access_tokens_react_mount_point\"></div>\n</fieldset>\n");
    }
    o.push_str("</div>\n");
    if show_page_views {
        o.push_str("<h3>\nPage Views\n</h3>\n<div id=\"page_views_table\"></div>\n");
    }
    o.push_str("</div>\n");

    // sidebar
    let mut right = format!(
        "<div>\n<a href=\"{}\" class=\"btn button-sidebar-wide\">\n<i class=\"icon-email\"></i>\nMessage {}\n</a>\n<div id=\"dsr-modal-mount-point\"></div>\n<div id=\"manage-temp-enrollments-mount-point\"></div>\n",
        esc(&format!("/conversations?context_id=&user_id={target_id}&user_name={name}")),
        esc(&short),
    );
    right.push_str("</div>\n");

    // ENV
    let mut perms = Map::new();
    perms.insert("can_view_user_generated_access_tokens".into(), json!(ur("view_user_generated_access_tokens")));
    perms.insert("can_manage_sis_pseudonyms".into(), json!(acct.can("manage_sis")));
    perms.insert("can_manage_user_details".into(), json!(ur("manage_user_details")));
    perms.insert("can_manage_dsr_requests".into(), json!(acct.can("manage_dsr_requests")));
    if temporary_enrollments {
        perms.insert("can_read_sis".into(), json!(acct.can("read_sis")));
        for (key, right) in [
            ("can_add_temporary_enrollments", "temporary_enrollments_add"),
            ("can_edit_temporary_enrollments", "temporary_enrollments_edit"),
            ("can_delete_temporary_enrollments", "temporary_enrollments_delete"),
        ] {
            perms.insert(key.into(), json!(acct.can(right)));
        }
        let view = ["temporary_enrollments_add", "temporary_enrollments_edit", "temporary_enrollments_delete"]
            .iter()
            .any(|r| acct.can(r));
        perms.insert("can_view_temporary_enrollments".into(), json!(view));
        for (key, right) in [
            ("can_allow_course_admin_actions", "allow_course_admin_actions"),
            ("can_add_ta", "add_ta_to_course"),
            ("can_add_student", "add_student_to_course"),
            ("can_add_teacher", "add_teacher_to_course"),
            ("can_add_designer", "add_designer_to_course"),
            ("can_add_observer", "add_observer_to_course"),
        ] {
            perms.insert(key.into(), json!(acct.can(right)));
        }
    }
    // in an account context the layout's `current_context` is the account
    if account_id.is_none() {
        env.insert(
            "current_context".into(),
            // `ApplicationController#user_url` is the profile URL for the current user
            json!({ "id": target_id.to_string(), "name": name, "type": "User",
                    "url": if target_id == me { format!("{base}/about/{target_id}") } else { format!("{base}/users/{target_id}") } }),
        );
    }
    env.insert("CONTEXT_USER_DISPLAY_NAME".into(), json!(short));
    env.insert("USER_ID".into(), json!(target_id));
    env.insert("COURSE_ROLES".into(), Value::Array(course_roles_json(pool, root_id, root_id, &acct).await?));
    env.insert("PERMISSIONS".into(), Value::Object(perms));
    env.insert("ROOT_ACCOUNT_ID".into(), json!(root_id));
    env.insert("TIMEZONES".into(), timezones().clone());
    let default_tz = match shell.root.default_time_zone.as_deref() {
        // unset falls back to `Time.zone`, UTC under the shell's UTC check
        None | Some("" | "Etc/UTC" | "UTC") => "UTC".to_string(),
        Some(_) => return Err(Fallback("users#show root default time zone")),
    };
    env.insert("DEFAULT_TIMEZONE_NAME".into(), json!(default_tz));
    env.insert("PV5_ENABLED".into(), json!(false));
    let suspend: Vec<Value> = logins
        .iter()
        .filter(|p| p.sis_user_id.as_deref().is_none_or(str::is_empty) || ps_manage_sis)
        .map(|p| json!({ "id": p.id, "workflow_state": p.workflow_state, "unique_id": p.unique_id }))
        .collect();
    env.insert("user_suspend_status".into(), json!({ "pseudonyms": suspend }));
    // `users/_logins`' js_env runs after the page's own keys
    if can_manage {
        env.insert("PASSWORD_POLICY".into(), json!({ "minimum_character_length": "8", "maximum_login_attempts": "10" }));
        if let Some((policies, options)) = site_admin_login_env {
            env.insert("PASSWORD_POLICIES".into(), policies);
            env.insert("ACCOUNT_SELECT_OPTIONS".into(), options);
        }
    }

    let crumb_url = if target_id == me { format!("/about/{me}") } else { format!("/users/{target_id}") };
    let page = Page {
        title: Some(short.clone()),
        js_bundles,
        css_bundles,
        env,
        body_classes: vec!["full-width"],
        crumbs: vec![Crumb::link(format!("{short}'s profile"), crumb_url)],
        context_asset: Some(format!("user_{target_id}")),
        context_in_env: true,
        extra_features: if account_id.is_none() {
            vec![("canvas_k6_theme", json!(false)), ("lti_asset_processor_course", json!(false))]
        } else {
            vec![]
        },
        content: o,
        right_side: Some(right),
        ..Page::default()
    };
    let page = match account_id {
        Some(id) => AccountShell::load_tz(&req, &shell, id, &[]).await?.page(page),
        None => page,
    };
    page::render(&req, &shell, page).await
}

const LAST_LOGIN_NEVER: &str = "<ul class=\"login_details_list\">\n<li class='login_details'>\n<span class=\"login_details_label\">Last request:</span>\n<span class=\"login_details_value\">never</span>\n</li>\n<li class='login_details' style=\"display: none;\">\n<span class=\"login_details_label\">Current login:</span>\n<span class=\"login_details_value\">never</span>\n</li>\n<li class='login_details' style=\"display: none;\">\n<span class=\"login_details_label\">Current login IP:</span>\n<span class=\"login_details_value\">none</span>\n</li>\n<li class='login_details' style=\"display: none;\">\n<span class=\"login_details_label\">Last login:</span>\n<span class=\"login_details_value\">never</span>\n</li>\n<li class='login_details' style=\"display: none;\">\n<span class=\"login_details_label\">Last login IP:</span>\n<span class=\"login_details_value\">none</span>\n</li>\n</ul>\n<a href=\"#\" class=\"login_details_link\">more...</a>\n";

fn ts(t: Option<chrono::NaiveDateTime>) -> Value {
    t.map_or(Value::Null, |t| json!(t.format("%Y-%m-%dT%H:%M:%SZ").to_string()))
}

/// `pseudonyms.to_json(except: extension_exclusions)` for one login.
fn login_json(p: &cdb::LoginPseudonymRow) -> Value {
    let stuck: Vec<&str> = p.stuck_sis_fields.as_deref().map_or(vec![], |s| s.split(',').filter(|f| !f.is_empty()).collect());
    let mut m = Map::new();
    m.insert("id".into(), json!(p.id));
    m.insert("user_id".into(), json!(p.user_id));
    m.insert("account_id".into(), json!(p.account_id));
    m.insert("workflow_state".into(), json!(p.workflow_state));
    m.insert("unique_id".into(), json!(p.unique_id));
    m.insert("login_count".into(), json!(p.login_count));
    m.insert("failed_login_count".into(), json!(p.failed_login_count));
    m.insert("last_request_at".into(), ts(p.last_request_at));
    m.insert("last_login_at".into(), ts(p.last_login_at));
    m.insert("current_login_at".into(), ts(p.current_login_at));
    m.insert("last_login_ip".into(), json!(p.last_login_ip));
    m.insert("current_login_ip".into(), json!(p.current_login_ip));
    m.insert("position".into(), json!(p.position));
    m.insert("created_at".into(), ts(Some(p.created_at)));
    m.insert("updated_at".into(), ts(Some(p.updated_at)));
    m.insert("password_auto_generated".into(), json!(p.password_auto_generated));
    m.insert("deleted_at".into(), ts(p.deleted_at));
    m.insert("sis_batch_id".into(), json!(p.sis_batch_id));
    m.insert("sis_user_id".into(), json!(p.sis_user_id));
    m.insert("communication_channel_id".into(), json!(p.communication_channel_id));
    m.insert("sis_communication_channel_id".into(), json!(p.sis_communication_channel_id));
    m.insert("stuck_sis_fields".into(), json!(stuck));
    m.insert("integration_id".into(), json!(p.integration_id));
    m.insert("authentication_provider_id".into(), json!(p.authentication_provider_id));
    m.insert("declared_user_type".into(), json!(p.declared_user_type));
    m.insert("unique_ids".into(), json!({}));
    m.insert("unique_id_normalized".into(), json!(p.unique_id_normalized));
    json!({ "pseudonym": Value::Object(m) })
}

/// `users/_logins` for at most one login, all in the domain root account,
/// Canvas-authenticated, with no login history.
fn logins_fieldset(
    base: &str,
    target: i64,
    logins: &[cdb::LoginPseudonymRow],
    update: bool,
    manage_sis: bool,
    can_add: bool,
    root_name: &str,
    passwordable: bool,
) -> String {
    let mut o = String::from(
        "<fieldset\nid=\"login_information\"\nclass=\"responsive\"\n>\n<legend>\n<h4 class=\"profileHeader\">\nLogin Information\n</h4>\n</legend>\n<table class=\"ic-Table\">\n",
    );
    let rows = logins.len() + 1;
    for p in logins {
        o.push_str(&format!(
            "<tr class=\"login\" >\n<td class=\"sso-icon\" data-pseudonym-id=\"{}\">\n</td>\n<th class='overview' scope='row'>\n<b class='unique_id'>{}</b>\n",
            p.id,
            esc(&p.unique_id)
        ));
        // read_sis on the account is implied by the admin's manage_sis here
        if p.sis_user_id.is_some() || manage_sis {
            o.push_str(&format!(
                "<div>\nSIS ID: <span id=\"sis_user_id_{id}\" class=\"sis_user_id\">{}</span>\n</div>\n<div style=\"display:none\" class=\"can_edit_sis_user_id\">{manage_sis}</div>\n",
                esc(p.sis_user_id.as_deref().unwrap_or("")),
                id = p.id,
            ));
        }
        if p.integration_id.is_some() || manage_sis {
            o.push_str(&format!(
                "<div>\nIntegration ID: <span id=\"integration_id_{id}\" class=\"integration_id\">{}</span>\n</div>\n",
                esc(p.integration_id.as_deref().unwrap_or("")),
                id = p.id,
            ));
        }
        o.push_str(&format!(
            "</th>\n<td class='account'>\n<a class=\"account_name\" href=\"{base}/accounts/{}\">{}</a>\n</td>\n<td class='details'>\n</td>\n",
            p.account_id,
            esc(root_name)
        ));
        if update {
            let delete = if p.sis_user_id.is_some() { manage_sis } else { update };
            o.push_str(&format!(
                "<td class='links {pw} '>\n<a href=\"#\" rel=\"{base}/users/{target}/pseudonyms/{id}\" class=\"edit_pseudonym_link\" data-account-id=\"{aid}\"><i class=\"icon-edit standalone-icon\"></i></a>\n<a href=\"#\" rel=\"{base}/users/{target}/pseudonyms/{id}\" class=\"delete_pseudonym_link\" style=\"{hide}\"><i class=\"icon-end standalone-icon\"></i></a>\n<div id=\"edit_pseudonym_mount_point\"></div>\n</td>\n",
                id = p.id,
                aid = p.account_id,
                hide = if rows <= 2 || !delete { "display: none;" } else { "" },
                pw = if passwordable { "passwordable" } else { "" },
            ));
        } else {
            o.push_str("<td>&nbsp;</td>\n");
        }
        o.push_str("</tr>\n");
    }
    o.push_str(&format!(
        "<tr class=\"login blank\" style=\"display: none\">\n<td class=\"sso-icon\" >\n</td>\n<th class='overview' scope='row'>\n<b class='unique_id'></b>\n</th>\n<td class='account'>\n<a class=\"account_name\" href=\"{base}/accounts/%7B%7B%20account_id%20%7D%7D\">&nbsp;</a>\n</td>\n<td class='details'>\n</td>\n<td class='links  '>\n<a href=\"#\" rel=\"{base}/users/{target}/pseudonyms/%7B%7B%20id%20%7D%7D\" class=\"edit_pseudonym_link\" data-account-id=\"\"><i class=\"icon-edit standalone-icon\"></i></a>\n<a href=\"#\" rel=\"{base}/users/{target}/pseudonyms/%7B%7B%20id%20%7D%7D\" class=\"delete_pseudonym_link\" style=\"{}\"><i class=\"icon-end standalone-icon\"></i></a>\n<div id=\"edit_pseudonym_mount_point\"></div>\n</td>\n</tr>\n",
        if rows <= 2 { "display: none;" } else { "" },
    ));
    if can_add {
        o.push_str(&format!(
            "<tr class=\"add_holder\">\n<td colspan=\"5\">\n<a href=\"#\" rel=\"{base}/users/{target}/pseudonyms\" data-can-manage-sis=\"{manage_sis}\"  class=\"add_pseudonym_link\">Add Login</a>\n<div id=\"add_pseudonym_mount_point\"></div>\n</td>\n</tr>\n"
        ));
    }
    let mut details: Vec<Value> = logins.iter().map(login_json).collect();
    details.push(Value::Null);
    o.push_str(&format!(
        "</table>\n<div class='inst-extension-login-information' data-extension-details=\"{}\"></div>\n</fieldset>\n",
        esc(&serde_json::to_string(&details).unwrap_or_default())
    ));
    o
}

/// `users/_enrollment`.
fn enrollment_li(base: &str, v: &EnrollmentView, read_reports: bool) -> String {
    let e = &v.row;
    let unpublished = matches!(e.course_state.as_str(), "created" | "claimed");
    let name = esc(e.course_name.as_deref().unwrap_or(""));
    let state = e.workflow_state.as_str();
    let mut o = format!(
        "<li class=\"{} {state} clearfix\">\n<a href=\"/courses/{cid}/users/{uid}\" style=\"float: left; max-width: 800px;\">\n<span\nclass=\"name\"\ntitle=\"{name}\"\nstyle=\"word-break: break-word\">\n{name}\n",
        if unpublished { "unpublished" } else { "" },
        cid = e.course_id,
        uid = v.user_id,
    );
    if unpublished {
        o.push_str("<i class=\"icon-unpublish\" title=\"This course hasn&#39;t been published yet\"></i>\n");
    }
    o.push_str("</span>\n");
    if e.term_name.as_deref() != Some("Default Term") {
        o.push_str(&format!(
            "<span\nclass=\"subtitle\"\nstyle=\"word-break: break-word\">\n{}\n</span>\n",
            esc(e.term_name.as_deref().unwrap_or(""))
        ));
    }
    let readable_state = match state {
        "active" => "Active",
        "completed" => "Completed",
        "creation_pending" => "Pending",
        _ => "Invited",
    };
    o.push_str(&format!(
        "<span\nclass=\"subtitle\"\nstyle=\"word-break: break-word\">\n{readable_state},\nEnrolled as: {}\n</span>\n</a>\n<span style=\"float: right; margin-right: 5px; margin-top: 3px;\">\n",
        readable_type(&e.kind)
    ));
    if v.can_delete {
        o.push_str(&format!(
            "<a href=\"#\" rel=\"{base}/api/v1/courses/{}/enrollments/{}?task=delete\" class=\"unenroll_link\" role=\"button\">\n<i class=\"icon-end standalone-icon\"></i>\n<span class=\"screenreader-only\">Unenroll</span>\n</a>\n",
            e.course_id, e.id
        ));
    }
    o.push_str("</span>\n");
    if matches!(e.kind.as_str(), "TeacherEnrollment" | "TaEnrollment" | "DesignerEnrollment") && read_reports {
        o.push_str(&format!(
            "<div style='clear:left'>\n<a href=\"{base}/users/{}/teacher_activity/course/{}\">See Student Interactions Report</a>\n</div>\n",
            v.user_id,
            e.course_id
        ));
    }
    o.push_str("<span class=\"clear\"></span>\n</li>\n");
    o
}
