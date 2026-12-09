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
use crate::routes::calendar::tz::CalTz;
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
    /// the viewer's `course_nickname`, which `long_name` shows over the name
    nickname: Option<String>,
    user_id: i64,
    can_delete: bool,
    /// `state_based_on_date` and `readable_state_based_on_date`, filled in
    /// once nothing is left to fall back on (they may save the state).
    state: String,
    display: String,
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
    // the page reads the viewer's course nicknames itself (`long_name`)
    let shell = Shell::load_k5_nicknames(&req).await?;
    if shell.k5_user {
        return Err(Fallback("k5 user"));
    }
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
        return Err(Fallback::NOT_FOUND);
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
    // `User#pronouns`: only when the domain root `can_add_pronouns?`, the
    // default ones translated
    let pronouns = match user.pronouns.as_deref() {
        Some(p) if shell.root_settings.truthy("can_add_pronouns") => Some(match p {
            "she_her" => crate::i18n::t_inferred(&shell.locale, "She/Her", &[]),
            "he_him" => crate::i18n::t_inferred(&shell.locale, "He/Him", &[]),
            "they_them" => crate::i18n::t_inferred(&shell.locale, "They/Them", &[]),
            other => other.to_string(),
        }),
        _ => None,
    };
    // `@user.time_zone.try(:name)`
    let time_zone = user
        .time_zone
        .as_deref()
        .and_then(crate::time_parse::rails_zone_name);
    // `Time.zone`, for `datetime_string`
    let zone = shell.zone()?;
    // `@context` is the user: `CONTEXT_TIMEZONE` is `User#time_zone`, when set
    let context_zone = match user.time_zone.as_deref().and_then(crate::time_parse::known_zone) {
        Some(z) if account_id.is_none() => {
            crate::page::layout::preflight_zone(&z.iana)?;
            Some(z.iana)
        }
        _ => None,
    };
    if user.has_otp {
        return Err(Fallback("users#show reset_mfa"));
    }
    // `User#sortable_name`: the column, else `last_name_first(name)`
    let sortable_name = match user.sortable_name.clone() {
        Some(s) => s,
        None => super::profile_api::sortable_name_of(user.name.as_deref()),
    };
    // `UserMergeData.split_time`
    let split_days = canvas_db::accounts_ext_rows::setting_get(pool, "user_merge_to_split_time")
        .await?
        .map_or(180, |v| crate::api::paginate::ruby_to_i(&v));
    let extras = sdb::show_extras(pool, target_id, root_id, split_days).await?;
    // account_users render nothing on the page; their rights are in the facts
    // `users/_observers`, for `can_do(@user, @current_user, :manage, :manage_user_details)`
    let observers = if extras.observers && (ur("manage") || ur("manage_user_details")) {
        let trusted = if root_id == shell.site_admin { vec![root_id] } else { vec![root_id, shell.site_admin] };
        let observers = sdb::show_observers(pool, target_id, &trusted).await?;
        if observers.iter().any(|o| o.pseudonym_account_id.is_none()) {
            return Err(Fallback("users#show observer with no login"));
        }
        observers
    } else {
        Vec::new()
    };
    // `cached_current_group_memberships_by_date`, and for someone else only
    // those whose group roster the viewer reads (`GroupMembership` `:read`)
    let mut groups = if extras.group_memberships {
        sdb::show_group_memberships(pool, target_id).await?
    } else {
        Vec::new()
    };
    if me != target_id && !groups.is_empty() {
        let scope = canvas_policy::enrollment_facts::GroupScope {
            users: vec![UserId(me)],
            groups: groups.iter().map(|g| g.group_id).collect(),
            ..Default::default()
        };
        let gfacts = canvas_policy::enrollment_facts::load_groups(pool, &scope).await?;
        let readable: Vec<bool> = PolicyFlags::new(&req.ctx.app.flags)
            .settle(&fenv, |flags| {
                let p = Policy::new(&gfacts, flags, now);
                groups
                    .iter()
                    .map(|m| {
                        p.facts
                            .group_facts
                            .groups
                            .get(&m.group_id)
                            .is_some_and(|g| {
                                !g.non_collaborative && p.grants(g, me_id, "read_roster")
                            })
                    })
                    .collect()
            })
            .await?;
        let mut keep = readable.into_iter();
        groups.retain(|_| keep.next().unwrap_or(false));
    }
    // `Enrollment#long_name(@current_user)`: the viewer's course nicknames
    let course_ids: Vec<i64> = enrollments.iter().map(|e| e.course_id).collect();
    let Some(nicknames) = canvas_db::serializer_course_rows::course_nicknames(pool, me, &course_ids).await? else {
        return Err(Fallback("users#show inline course nicknames"));
    };
    if shell.root_settings.get("password_policy").is_some() || shell.root_settings.truthy("admins_can_change_passwords") {
        return Err(Fallback("users#show password policy"));
    }
    // the sidebar's pairing code: `generate_observer_pairing_code`, a student
    // enrollment, and `root_account.self_registration?`
    let pairing = ur("generate_observer_pairing_code")
        && canvas_db::calendar_rows::user_has_student_enrollment(pool, target_id).await?
        && sdb::account_has_self_registration(pool, root_id).await?;
    // `account.canvas_authentication?`; other providers change only the
    // logins they back, which fall back below
    let canvas_auth = sdb::canvas_auth_provider_self_registration(pool, root_id).await?.is_some();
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
            unreachable!("rights.courses has every enrollment course");
        };
        if me != target_id && !cr[0] {
            return Err(Fallback("users#show enrollment visibility"));
        }
        if e.temporary_source.is_some() || e.associated_user_id.is_some() || e.kind == "StudentViewEnrollment" {
            return Err(Fallback("users#show temporary, linked or fake student enrollment"));
        }
        if e.date_state.is_none() {
            return Err(Fallback("enrollment without an enrollment_states row"));
        }
        let can_delete = match e.kind.as_str() {
            "TeacherEnrollment" => cr[1],
            "TaEnrollment" => cr[2],
            "DesignerEnrollment" => cr[3],
            "ObserverEnrollment" => cr[4],
            _ => cr[5],
        } && (target_id != me || acct.can("allow_course_admin_actions"));
        views.push(EnrollmentView {
            nickname: nicknames.iter().find(|(c, _)| *c == e.course_id).map(|(_, n)| n.clone()),
            row: e,
            user_id: target_id,
            can_delete,
            state: String::new(),
            display: String::new(),
        });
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
    // rendering each enrollment brings its `enrollment_states` row up to date
    for v in &mut views {
        use crate::routes::enrollments::current_state as cs;
        let e = &v.row;
        let stored = cs::Stored {
            state: e.date_state.as_deref(),
            restricted_access: e.restricted_access,
            state_is_current: e.state_is_current,
            access_is_current: e.access_is_current,
            state_valid_until: e.state_valid_until,
        };
        let cur = cs::current(pool, e.id, stored, now).await?;
        v.state = if matches!(
            e.workflow_state.as_str(),
            "invited" | "active" | "completed"
        ) {
            cur.effective().to_string()
        } else {
            e.workflow_state.clone()
        };
        v.display = cur.display().to_string();
    }

    let mut o = String::new();
    o.push_str("<div>\n<h1 class=\"screenreader-only\">User Profile</h1>\n");
    // `@context_account.has_outcomes?`: the context account is the root
    if extras.root_outcomes {
        o.push_str(&format!(
            "<div style=\"float: right;\">\n<div>\n<a href=\"/accounts/{root_id}/outcomes/users/{target_id}\" class=\"\">See Outcome Results for {}</a>\n</div>\n</div>\n",
            esc(&short)
        ));
    }
    o.push_str(&format!(
        "<h2>{} {}</h2>\n",
        esc(&short),
        pronouns
            .as_deref()
            .map(|p| format!("<i>({})</i>", esc(p)))
            .unwrap_or_default()
    ));
    o.push_str("<style type=\"text/css\" media=\"screen\">\n  #user-info-fieldsets{\n    margin-bottom: 2em;\n  }\n  #user-info-fieldsets table th{\n    text-align: left;\n    padding-right: 2em;\n  }\n  ul.context_list .subtitle {\n    line-height: 1.0em;\n  }\n</style>\n");
    o.push_str("<div id=\"user-info-fieldsets\">\n");

    // users/_name
    o.push_str("<fieldset id=\"name_and_email\">\n<legend>Name and Email</legend>\n<table class=\"ic-table\">\n<tr>\n<td>\n<table class=\"profile_table details user_details\">\n");
    o.push_str(&format!(
        "<tr>\n<th>Full Name:</th>\n<td class=\"name\">{}</td>\n</tr>\n<tr>\n<th>Display Name:</th>\n<td class=\"short_name\">{}</td>\n</tr>\n<tr>\n<th>Sortable Name:</th>\n<td class=\"sortable_name\">{}</td>\n</tr>\n",
        esc(&name),
        esc(&short),
        esc(&sortable_name),
    ));
    if ur("read_email_addresses") {
        let email = cdb::user_primary_email(pool, target_id).await?;
        o.push_str(&format!(
            "<tr>\n<th>Default Email:</th>\n<td class=\"email\" style=\"word-break: break-all\">{}</td>\n</tr>\n",
            esc(email.as_deref().unwrap_or(""))
        ));
    }
    o.push_str(&format!(
        "<tr>\n<th>Time Zone:</th>\n<td class=\"time_zone\">{}</td>\n</tr>\n",
        esc(time_zone.as_deref().unwrap_or("None"))
    ));
    o.push_str("<td class=\"links\" colspan=\"2\" style=\"text-align: right; font-size: 0.8em; padding-top: 10px;\">\n");
    let mut links: Vec<String> = Vec::new();
    if ur("rename") {
        links.push("<a href=\"#\" class=\"edit_user_link\">Edit</a>".into());
    }
    if can_masquerade {
        links.push(format!("<a href=\"{base}/?become_user_id={target_id}\"> Act as User</a>"));
    }
    if ur("merge") {
        let mut merge = format!("<a class=\"merge_user_link\" href=\"{base}/users/{target_id}/admin_merge\">Merge with Another User</a>");
        if extras.splittable {
            merge.push_str(&format!("\n| <a class=\"split_user_link\" href=\"{base}/users/{target_id}/admin_split\">Split Merged Users</a>"));
        }
        links.push(merge);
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
    let when = |t: Option<chrono::NaiveDateTime>| match t {
        Some(t) => crate::i18n::datetime_string_event(&shell.locale, zone.utc_to_local(t), zone.utc_to_local(now)),
        None => "never".to_string(),
    };
    o.push_str(&last_login_html(&when, &LoginTimes::aggregated(&logins)));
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
        // `admins_can_change_passwords` fell back above)
        let passwordable = target_id == me && canvas_auth;
        o.push_str(&logins_fieldset(&zone, &when, &base, target_id, &logins, ps_update, ps_manage_sis, can_add_login, shell.root.name.as_deref().unwrap_or(""), passwordable, canvas_auth));
    }
    js_bundles.push("user");

    if !observers.is_empty() {
        o.push_str(&format!(
            "<fieldset>\n<legend>Observers</legend>\n<table class=\"ic-Table\">\n<caption class=\"screenreader-only\">List of observers for {}</caption>\n<thead>\n<tr>\n<th scope=\"col\">Name</th>\n<th scope=\"col\">Email</th>\n<th scope=\"col\">Last Request</th>\n</tr>\n</thead>\n<tbody>\n",
            esc(&name)
        ));
        for ob in &observers {
            o.push_str(&format!(
                "<tr>\n<td>\n<a href=\"{base}/accounts/{}/users/{}\">\n{}\n</a>\n</td>\n<td>{}</td>\n<td>{}</td>\n</tr>\n",
                ob.pseudonym_account_id.unwrap_or(root_id),
                ob.id,
                esc(ob.name.as_deref().unwrap_or("")),
                esc(ob.email.as_deref().unwrap_or("")),
                esc(&when(ob.last_request_at)),
            ));
        }
        o.push_str("</tbody>\n</table>\n</fieldset>\n");
    }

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
    if !groups.is_empty() {
        o.push_str(&format!(
            "<h3>Groups ({})</h3>\n<div class=\"groups\" style=\"font-size: 1.2em\">\n<ul class=\"unstyled_list context_list\" style=\"margin-left: 5px; font-size: 0.9em; max-width: 800px; margin-bottom: 10px; max-height: 200px; overflow: auto; position: relative;\">\n",
            groups.len()
        ));
        for g in &groups {
            o.push_str(&format!(
                "<li>\n<a href=\"/groups/{}\">\n<span\nclass=\"name\"\nstyle=\"word-break: break-word\">\n{}\n</span>\n<span\nclass=\"subtitle\"\nstyle=\"word-break: break-word\">\n{}\n</span>\n</a>\n</li>\n",
                g.group_id,
                esc(g.group_name.as_deref().unwrap_or("")),
                esc(g.context_name.as_deref().unwrap_or(""))
            ));
        }
        o.push_str("</ul>\n</div>\n");
    }
    if views.is_empty() && adminable.is_empty() && groups.is_empty() {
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
        // `message_user_path`: the name goes in unescaped, then the view's `h`
        esc(&format!("/conversations?context_id=&user_id={target_id}&user_name={name}")),
        // `context_user_name_display`
        esc(&match &pronouns {
            Some(p) => format!("{short} ({p})"),
            None => short.clone(),
        }),
    );
    if pairing {
        right.push_str("<div id=\"pairing-code\"></div>\n");
    }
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
    let default_tz = crate::time_parse::account_zone_name(shell.root.default_time_zone.as_deref());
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

    if let Some(z) = context_zone {
        env.insert("CONTEXT_TIMEZONE".into(), json!(z));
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
        Some(id) => AccountShell::load(&req, &shell, id, &[]).await?.page(page),
        None => page,
    };
    page::render(&req, &shell, page).await
}


fn ts(zone: &CalTz, t: Option<chrono::NaiveDateTime>) -> Value {
    t.map_or(Value::Null, |t| json!(crate::time_parse::oj_time(zone, t)))
}

/// `pseudonyms.to_json(except: extension_exclusions)` for one login.
fn login_json(zone: &CalTz, p: &cdb::LoginPseudonymRow) -> Value {
    let stuck: Vec<&str> = p.stuck_sis_fields.as_deref().map_or(vec![], |s| s.split(',').filter(|f| !f.is_empty()).collect());
    let mut m = Map::new();
    m.insert("id".into(), json!(p.id));
    m.insert("user_id".into(), json!(p.user_id));
    m.insert("account_id".into(), json!(p.account_id));
    m.insert("workflow_state".into(), json!(p.workflow_state));
    m.insert("unique_id".into(), json!(p.unique_id));
    m.insert("login_count".into(), json!(p.login_count));
    m.insert("failed_login_count".into(), json!(p.failed_login_count));
    m.insert("last_request_at".into(), ts(zone, p.last_request_at));
    m.insert("last_login_at".into(), ts(zone, p.last_login_at));
    m.insert("current_login_at".into(), ts(zone, p.current_login_at));
    m.insert("last_login_ip".into(), json!(p.last_login_ip));
    m.insert("current_login_ip".into(), json!(p.current_login_ip));
    m.insert("position".into(), json!(p.position));
    m.insert("created_at".into(), ts(zone, Some(p.created_at)));
    m.insert("updated_at".into(), ts(zone, Some(p.updated_at)));
    m.insert("password_auto_generated".into(), json!(p.password_auto_generated));
    m.insert("deleted_at".into(), ts(zone, p.deleted_at));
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

/// The times and addresses `users/_last_login` shows of one login.
#[derive(Default)]
struct LoginTimes<'a> {
    last_request_at: Option<chrono::NaiveDateTime>,
    current_login_at: Option<chrono::NaiveDateTime>,
    current_login_ip: Option<&'a str>,
    last_login_at: Option<chrono::NaiveDateTime>,
    last_login_ip: Option<&'a str>,
}

impl<'a> LoginTimes<'a> {
    fn of(p: &'a cdb::LoginPseudonymRow) -> Self {
        LoginTimes {
            last_request_at: p.last_request_at,
            current_login_at: p.current_login_at,
            current_login_ip: p.current_login_ip.as_deref(),
            last_login_at: p.last_login_at,
            last_login_ip: p.last_login_ip.as_deref(),
        }
    }

    /// `UsersHelper#aggregated_login_details`.
    fn aggregated(logins: &'a [cdb::LoginPseudonymRow]) -> Self {
        match logins {
            [] => LoginTimes::default(),
            [p] => LoginTimes::of(p),
            _ => {
                // `max_by` keeps the first of equal maxima
                let current = logins
                    .iter()
                    .filter(|p| p.current_login_at.is_some())
                    .fold(None::<&cdb::LoginPseudonymRow>, |best, p| match best {
                        Some(b) if b.current_login_at >= p.current_login_at => Some(b),
                        _ => Some(p),
                    });
                let mut logins_at: Vec<(chrono::NaiveDateTime, Option<&str>)> = logins
                    .iter()
                    .flat_map(|p| [(p.current_login_at, p.current_login_ip.as_deref()), (p.last_login_at, p.last_login_ip.as_deref())])
                    .filter_map(|(t, ip)| t.map(|t| (t, ip)))
                    .collect();
                logins_at.sort_by_key(|(t, _)| *t);
                let last = logins_at.len().checked_sub(2).map(|i| logins_at[i]);
                LoginTimes {
                    last_request_at: logins.iter().filter_map(|p| p.last_request_at).max(),
                    current_login_at: current.and_then(|p| p.current_login_at),
                    current_login_ip: current.and_then(|p| p.current_login_ip.as_deref()),
                    last_login_at: last.map(|(t, _)| t),
                    last_login_ip: last.and_then(|(_, ip)| ip),
                }
            }
        }
    }
}

/// `users/_last_login`.
fn last_login_html(when: &dyn Fn(Option<chrono::NaiveDateTime>) -> String, t: &LoginTimes) -> String {
    format!(
        "<ul class=\"login_details_list\">\n<li class='login_details'>\n<span class=\"login_details_label\">Last request:</span>\n<span class=\"login_details_value\">{}</span>\n</li>\n<li class='login_details' style=\"display: none;\">\n<span class=\"login_details_label\">Current login:</span>\n<span class=\"login_details_value\">{}</span>\n</li>\n<li class='login_details' style=\"display: none;\">\n<span class=\"login_details_label\">Current login IP:</span>\n<span class=\"login_details_value\">{}</span>\n</li>\n<li class='login_details' style=\"display: none;\">\n<span class=\"login_details_label\">Last login:</span>\n<span class=\"login_details_value\">{}</span>\n</li>\n<li class='login_details' style=\"display: none;\">\n<span class=\"login_details_label\">Last login IP:</span>\n<span class=\"login_details_value\">{}</span>\n</li>\n</ul>\n<a href=\"#\" class=\"login_details_link\">more...</a>\n",
        esc(&when(t.last_request_at)),
        esc(&when(t.current_login_at)),
        esc(t.current_login_ip.unwrap_or("none")),
        esc(&when(t.last_login_at)),
        esc(t.last_login_ip.unwrap_or("none")),
    )
}

/// `users/_logins`, every login Canvas-authenticated in the domain root
/// account.
fn logins_fieldset(
    zone: &CalTz,
    when: &dyn Fn(Option<chrono::NaiveDateTime>) -> String,
    base: &str,
    target: i64,
    logins: &[cdb::LoginPseudonymRow],
    update: bool,
    manage_sis: bool,
    can_add: bool,
    root_name: &str,
    passwordable: bool,
    canvas_auth: bool,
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
            "</th>\n<td class='account'>\n<a class=\"account_name\" href=\"{base}/accounts/{}\">{}</a>\n</td>\n<td class='details'>\n{}</td>\n",
            p.account_id,
            esc(root_name),
            if rows > 2 { last_login_html(when, &LoginTimes::of(p)) } else { String::new() },
        ));
        if update {
            let delete = if p.sis_user_id.is_some() { manage_sis } else { update };
            o.push_str(&format!(
                "<td class='links {pw} {da}'>\n<a href=\"#\" rel=\"{base}/users/{target}/pseudonyms/{id}\" class=\"edit_pseudonym_link\" data-account-id=\"{aid}\"><i class=\"icon-edit standalone-icon\"></i></a>\n<a href=\"#\" rel=\"{base}/users/{target}/pseudonyms/{id}\" class=\"delete_pseudonym_link\" style=\"{hide}\"><i class=\"icon-end standalone-icon\"></i></a>\n<div id=\"edit_pseudonym_mount_point\"></div>\n</td>\n",
                id = p.id,
                aid = p.account_id,
                hide = if rows <= 2 || !delete { "display: none;" } else { "" },
                pw = if passwordable { "passwordable" } else { "" },
                da = if canvas_auth { "" } else { "delegated-auth" },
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
    let mut details: Vec<Value> = logins.iter().map(|p| login_json(zone, p)).collect();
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
    // `long_name`: the course name, then the section's when it differs
    let course_name = v.nickname.as_deref().or(e.course_name.as_deref()).unwrap_or("Course");
    let name = esc(&match e.section_name.as_deref() {
        Some(s) if s != course_name => format!("{course_name}, {s}"),
        _ => course_name.to_string(),
    });
    let state = v.state.as_str();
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
    // `Enrollment.workflow_readable_type`
    let readable_state = match v.display.as_str() {
        "active" => "Active",
        "completed" => "Completed",
        "deleted" => "Deleted",
        "invited" => "Invited",
        "pending" | "creation_pending" => "Pending",
        "rejected" => "Rejected",
        "inactive" => "Inactive",
        _ => "",
    };
    // `readable_role_name`
    let role = if e.role_built_in {
        readable_type(&e.kind).to_string()
    } else {
        esc(&e.role_name)
    };
    o.push_str(&format!(
        "<span\nclass=\"subtitle\"\nstyle=\"word-break: break-word\">\n{readable_state},\nEnrolled as: {role}\n</span>\n</a>\n<span style=\"float: right; margin-right: 5px; margin-top: 3px;\">\n"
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
