//! `GET /users/:id` (`users#show`, HTML), rendering `users/show.html.erb`
//! with `_name`, `_logins`, `_observers` and `_enrollment`.

use std::collections::HashMap;
use std::sync::OnceLock;

use axum::extract::{Path, Request, State};
use axum::response::Response;
use canvas_core::yaml::Value as Yaml;
use canvas_db::courses_rows as cdb;
use canvas_db::users_rows as sdb;
use canvas_policy::Policy;
use canvas_policy::enrollment_facts::{GroupScope, load_groups};
use canvas_policy::facts::Settings;
use canvas_policy::ids::{AccountId, CourseId, UserId};
use serde_json::{Map, Value, json};

use crate::AppState;
use crate::api::Fallback;
use crate::page::error_pages::ErrorAt;
use crate::routes::calendar::tz::CalTz;
use crate::page::{self, AccountShell, Crumb, Page, Req, Shell};
use crate::policy_flags::PolicyFlags;
use crate::routes::accounts::pages::course_roles_json;

pub async fn show(State(app): State<AppState>, Path(id): Path<String>, req: Request) -> Response {
    serve_show(app, req, id, None).await
}

/// `GET /accounts/:account_id/users/:id`: the same page inside the account's shell.
pub async fn show_in_account(
    State(app): State<AppState>,
    Path((account_id, id)): Path<(String, String)>,
    req: Request,
) -> Response {
    serve_show(app, req, id, Some(account_id)).await
}

async fn serve_show(app: AppState, req: Request, id: String, account_id: Option<String>) -> Response {
    let (parts, body) = req.into_parts();
    let headers = parts.headers.clone();
    let facts = crate::rescue::RequestFacts::new(&parts);
    crate::routes::auth::login_redirect::serve_user(app, Request::from_parts(parts, body), move |r| show_page(r, id, account_id, headers, facts)).await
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
    "manage",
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
    "remove_student_from_course",
    "remove_teacher_from_course",
    "remove_ta_from_course",
    "remove_designer_from_course",
    "remove_observer_from_course",
];

const USER_RIGHTS: &[&str] = &[
    "read_full_profile",
    "read",
    "read_as_admin",
    "manage",
    "manage_user_details",
    "rename",
    "merge",
    "view_statistics",
    "view_user_generated_access_tokens",
    "generate_observer_pairing_code",
    "read_email_addresses",
    "read_reports",
    "remove_avatar",
    "terminate_sessions",
    "reset_mfa",
];

struct EnrollmentView {
    row: sdb::ShowEnrollmentRow,
    /// `Course#friendly_name` (`alt_name` when `elementary_enabled?`), highest precedence
    friendly_name: Option<String>,
    /// the viewer's `course_nickname`, which `long_name` shows over the name
    nickname: Option<String>,
    user_id: i64,
    can_delete: bool,
    /// `state_based_on_date` and `readable_state_based_on_date`, filled in
    /// once nothing is left to fall back on (they may save the state).
    state: String,
    display: String,
}

pub(crate) struct LoginPerms {
    read_sis: bool,
    update: bool,
    manage_sis: bool,
    delete: bool,
    change_password: bool,
    canvas_auth: bool,
    account_name: String,
    auth_type: Option<String>,
}

fn sso_icon(auth_type: Option<&str>) -> Option<(&'static str, &'static str)> {
    match auth_type? {
        "apple" => Some((include_str!("../../../../../../app/views/shared/svg/_svg_icon_apple.svg"), "Apple")),
        "canvas" => Some((include_str!("../../../../../../app/views/shared/svg/_svg_icon_canvas.svg"), "Canvas")),
        "clever" => Some((include_str!("../../../../../../app/views/shared/svg/_svg_icon_clever.svg"), "Clever")),
        "facebook" => Some((include_str!("../../../../../../app/views/shared/svg/_svg_icon_facebook.svg"), "Facebook")),
        "github" => Some((include_str!("../../../../../../app/views/shared/svg/_svg_icon_github.svg"), "GitHub")),
        "google" => Some((include_str!("../../../../../../app/views/shared/svg/_svg_icon_google.svg"), "Google")),
        "linkedin" => Some((include_str!("../../../../../../app/views/shared/svg/_svg_icon_linkedin.svg"), "LinkedIn")),
        "microsoft" => Some((include_str!("../../../../../../app/views/shared/svg/_svg_icon_microsoft.svg"), "Microsoft")),
        _ => None,
    }
}

fn yaml_to_json(v: &Yaml) -> Value {
    match v {
        Yaml::Nil => Value::Null,
        Yaml::Bool(b) => Value::Bool(*b),
        Yaml::Int(n) => json!(n),
        Yaml::Float(f) => json!(f),
        Yaml::Str(s) | Yaml::Symbol(s) => Value::String(s.clone()),
        Yaml::Array(arr) => Value::Array(arr.iter().map(yaml_to_json).collect()),
        Yaml::Hash(entries) | Yaml::HashWithIndifferentAccess(entries) => {
            let mut m = Map::new();
            for (k, val) in entries {
                let ks = match k {
                    Yaml::Str(s) | Yaml::Symbol(s) => s.clone(),
                    Yaml::Int(n) => n.to_string(),
                    _ => continue,
                };
                m.insert(ks, yaml_to_json(val));
            }
            Value::Object(m)
        }
        _ => Value::Null,
    }
}

/// `Account#password_policy`: default policy merged with `settings[:password_policy]`.
pub(crate) fn password_policy_json(settings_raw: Option<&str>) -> Value {
    let mut m = Map::new();
    m.insert("minimum_character_length".into(), json!("8"));
    m.insert("maximum_login_attempts".into(), json!("10"));
    if let Some(raw) = settings_raw.filter(|s| !s.trim().is_empty())
        && let Ok(Yaml::Hash(entries) | Yaml::HashWithIndifferentAccess(entries)) = canvas_core::yaml::decode(raw)
        && let Some((_, pp)) = entries.iter().find(|(k, _)| matches!(k, Yaml::Symbol(s) | Yaml::Str(s) if s == "password_policy"))
        && let Value::Object(custom) = yaml_to_json(pp)
    {
        for (k, v) in custom {
            m.insert(k, v);
        }
    }
    Value::Object(m)
}

use crate::routes::enrollments::current_state::state_rank;

/// `Enrollment::TYPE_RANKS[:default]`.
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
/// or course from get_context, or no context.
async fn unauthorized(
    req: &Req,
    shell: &Shell,
    headers: &axum::http::HeaderMap,
    account_id: Option<i64>,
    course: Option<page::CourseShell>,
) -> Result<Response, Fallback> {
    use crate::routes::groups_collab::pages as gp;
    if let Some(course) = course {
        use crate::routes::discussions::pages::{CourseUnauthOpts, render_course_unauthorized};
        return render_course_unauthorized(
            req, shell, course, headers, CourseUnauthOpts { js_env_from_view: true, ..Default::default() },
        ).await;
    }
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
    facts: crate::rescue::RequestFacts,
) -> Result<Response, Fallback> {
    let include_deleted = req.params.value("include_deleted_users").is_some_and(super::param_to_bool);
    // the page reads the viewer's course nicknames itself (`long_name`)
    let shell = Shell::load_k5_nicknames(&req).await?;
    let pool = req.ctx.app.db.default_pool();
    let me = shell.user.id;
    let root_id = shell.root.id;
    let now = req.ctx.clock.now_naive();
    // get_context checks course, then account, then group. Only Course
    // and Account implement the all_users association used by show.
    let account = account_raw.as_deref().or_else(|| req.params.get("account_id"));
    let course = if let Some(raw) = req.params.get("course_id") {
        let id = match crate::routes::courses::page_course_id(&req, raw, &headers, None).await? {
            Ok(id) => id,
            Err(res) => return Ok(res),
        };
        req.ctx.note_course_activity(id).await?;
        let opts = page::LoadOpts { any_root: true, k5: true, horizon: true, ..Default::default() };
        Some(page::CourseShell::load_opts(&req, &shell, id, &[], opts).await?)
    } else {
        None
    };
    if course.is_none() && account.is_none() && let Some(raw) = req.params.get("group_id") {
        let Some(id) = crate::api::find::group_id(&req.ctx, raw).await? else {
            return page::error_pages::not_found_page(&req, &headers, None).await;
        };
        if canvas_db::groups_collab_store::find_active_group(pool, id).await?.is_none() {
            return page::error_pages::not_found_page(&req, &headers, None).await;
        }
        let group = page::GroupShell::load_any_root(&req, &shell, id, &[]).await?;
        let act = crate::rescue::Action {
            controller: "users", action: "show", path_params: &[("id", &raw_id)],
            format_json: false, context: Some(("Group", id)),
        };
        let raised = crate::rescue::Raised {
            class: "NoMethodError", message: "undefined method 'all_users' for an instance of Group",
        };
        // The exception clears the breadcrumbs. The sidebar and js_env
        // still identify the group selected by get_context.
        let mut page = group.page(Page::default());
        page.crumbs.clear();
        return crate::rescue::server_error(&req, &shell, &facts, &act, &raised, page).await;
    }
    let target_id = super::api_find_user(&req.ctx, &raw_id).await?;
    let account_id = match (&course, account) {
        (Some(c), _) => {
            if !canvas_db::modules_rows::user_has_any_enrollment_in_course(pool, c.course.id, target_id).await? {
                return unauthorized(&req, &shell, &headers, None, course).await;
            }
            None
        }
        (None, None) => None,
        (None, Some(raw)) => {
            // `get_context`: `api_find(Account.active, ...)`
            let id = crate::api::find::account_id(&req.ctx, raw)
                .await?
                .ok_or_else(|| Fallback::not_found_at(ErrorAt::default()))?;
            let in_scope = if include_deleted {
                sdb::user_has_any_pseudonym_in_account(pool, id, target_id).await?
            } else {
                canvas_db::accounts_ext_rows::user_associated_with_account(pool, id, target_id).await?
            };
            if !in_scope {
                return unauthorized(&req, &shell, &headers, Some(id), None).await;
            }
            Some(id)
        }
    };
    let user_context = account_id.is_none() && course.is_none();
    let context_account_id = account_id.unwrap_or(root_id);
    let Some(user) = sdb::show_user(pool, target_id).await? else {
        return unauthorized(&req, &shell, &headers, account_id, course).await;
    };
    let enrollments = sdb::show_enrollments(pool, target_id).await?;
    let logins = cdb::login_pseudonyms(pool, target_id).await?;
    let course_ids: Vec<CourseId> = {
        let mut v: Vec<i64> = enrollments.iter().map(|e| e.course_id).collect();
        v.sort_unstable();
        v.dedup();
        v.into_iter().map(CourseId).collect()
    };
    let enrollment_ids: Vec<i64> = enrollments.iter().map(|e| e.id).collect();
    let mut acct_ids: Vec<i64> = vec![root_id, shell.site_admin, context_account_id];
    for p in &logins {
        acct_ids.push(p.account_id);
    }
    for e in &enrollments {
        acct_ids.push(e.course_account_id);
        acct_ids.push(e.course_root_account_id);
    }
    acct_ids.sort_unstable();
    acct_ids.dedup();
    let facts = load_groups(
        pool,
        &GroupScope {
            users: vec![UserId(me), UserId(target_id)],
            accounts: acct_ids.iter().copied().map(AccountId).collect(),
            courses: course_ids.clone(),
            enrollments: enrollment_ids,
            ..Default::default()
        },
    )
    .await?;
    if !facts.users.contains_key(&UserId(target_id)) {
        return Err(Fallback::NOT_FOUND);
    }
    let context_root_id = facts
        .accounts
        .get(&AccountId(context_account_id))
        .and_then(|a| a.root)
        .map_or(context_account_id, |r| r.0);
    let fenv = canvas_flags::Env {
        pool,
        registry: &req.ctx.app.flags,
        site_admin_id: Some(shell.site_admin),
        domain_root_account_id: Some(root_id),
        local: req.ctx.app.test_mode,
    };
    let root_target = canvas_flags::Target::account(&fenv, root_id).await?;
    let context_root_target = if context_root_id == root_id {
        root_target.clone()
    } else {
        canvas_flags::Target::account(&fenv, context_root_id).await?
    };
    let temporary_enrollments = fenv.feature_enabled(&context_root_target, "temporary_enrollments").await?;
    let root_temporary_enrollments = if context_root_id == root_id {
        temporary_enrollments
    } else {
        fenv.feature_enabled(&root_target, "temporary_enrollments").await?
    };
    let user_session_termination = fenv.feature_enabled(&root_target, "user_session_termination").await?;
    let course_admin_masq_check = fenv.feature_enabled(&root_target, "course_admin_role_masquerade_permission_check").await?;

    // Load login account info & auth provider types
    let login_acct_ids: Vec<i64> = {
        let mut v: Vec<i64> = logins.iter().map(|p| p.account_id).collect();
        v.push(root_id);
        v.push(context_root_id);
        v.sort_unstable();
        v.dedup();
        v
    };
    let login_accts: HashMap<i64, sdb::ShowLoginAccount> = sdb::show_login_accounts(pool, &login_acct_ids)
        .await?
        .into_iter()
        .map(|a| (a.id, a))
        .collect();
    let provider_ids: Vec<i64> = {
        let mut v: Vec<i64> = logins.iter().filter_map(|p| p.authentication_provider_id).collect();
        v.sort_unstable();
        v.dedup();
        v
    };
    let provider_types: HashMap<i64, String> = sdb::show_auth_provider_types(pool, &provider_ids)
        .await?
        .into_iter()
        .collect();

    struct EnrPolicy {
        readable: bool,
        can_delete: bool,
        k5_enabled: bool,
    }
    struct Rights {
        user: Vec<bool>,
        site_admin_logins: bool,
        root_manage_sis: bool,
        root_can_add_login: bool,
        root_masq_subset: bool,
        enr: HashMap<i64, EnrPolicy>,
        login_perms: Vec<LoginPerms>,
    }
    let me_id = Some(UserId(me));
    let rights = PolicyFlags::new(&req.ctx.app.flags)
        .settle(&fenv, |flags| {
            let p = Policy::new(&facts, flags, now);
            let t = &p.facts.users[&UserId(target_id)];
            let user_vec: Vec<bool> = USER_RIGHTS.iter().map(|r| p.grants(t, me_id, r)).collect();
            let u_read = user_vec[USER_RIGHTS.iter().position(|x| *x == "read").expect("read")];
            let root_acct_p = p.account(AccountId(root_id));
            let root_logins = p.grants(root_acct_p, me_id, "manage_user_logins");
            let root_subset = p.has_subset_of_account_permissions(UserId(target_id), me_id, AccountId(root_id));
            let root_can_add_login = root_logins && root_subset && u_read;
            let root_manage_sis = p.grants(root_acct_p, me_id, "manage_sis") && root_can_add_login;
            let root_masq_subset = p.has_subset_of_account_permissions_for_masquerade(UserId(target_id), me_id, AccountId(root_id))
                && (!course_admin_masq_check
                    || p.includes_subset_of_course_admin_permissions(UserId(target_id), me_id, AccountId(root_id)));

            let mut enr_map = HashMap::with_capacity(enrollments.len());
            for e in &enrollments {
                let c = &p.facts.courses[&CourseId(e.course_id)];
                let g = |r: &str| p.grants(c, me_id, r);
                let readable = me == target_id
                    || p.facts
                        .group_facts
                        .enrollments
                        .get(&e.id)
                        .is_some_and(|enr| p.grants(enr, me_id, "read"));
                let can_delete = if e.kind == "StudentViewEnrollment" {
                    g("use_student_view")
                } else {
                    let granular = match e.kind.as_str() {
                        "TeacherEnrollment" => g("remove_teacher_from_course"),
                        "TaEnrollment" => g("remove_ta_from_course"),
                        "DesignerEnrollment" => g("remove_designer_from_course"),
                        "ObserverEnrollment" => g("remove_observer_from_course"),
                        _ => g("remove_student_from_course"),
                    };
                    granular
                        && (target_id != me
                            || p.grants(p.account(AccountId(e.course_account_id)), me_id, "allow_course_admin_actions"))
                };
                let k5_enabled = p
                    .inherited_setting(AccountId(e.course_account_id), "enable_as_k5_account", false)
                    .0;
                enr_map.insert(e.id, EnrPolicy { readable, can_delete, k5_enabled });
            }

            let login_perms = login_perms(&p, &logins, &login_accts, &provider_types, target_id, me, u_read);

            Rights {
                user: user_vec,
                site_admin_logins: p.grants(p.account(AccountId(shell.site_admin)), me_id, "manage_user_logins"),
                root_manage_sis,
                root_can_add_login,
                root_masq_subset,
                enr: enr_map,
                login_perms,
            }
        })
        .await?;
    let ur = |r: &str| rights.user[USER_RIGHTS.iter().position(|x| *x == r).expect("user right")];
    if !ur("read_full_profile") {
        return unauthorized(&req, &shell, &headers, account_id, course).await;
    }
    // `users/_logins` for a site admin login manager: every root account's
    // password policy and an account picker
    let site_admin_login_env = if rights.site_admin_logins {
        let roots = sdb::active_root_accounts(pool).await?;
        let policies: Map<String, Value> = roots
            .iter()
            .map(|(id, _, st)| (id.to_string(), password_policy_json(st.as_deref())))
            .collect();
        let mut options: Vec<(String, i64)> = roots
            .iter()
            .map(|(id, name, _)| (name.clone().unwrap_or_else(|| format!("Unnamed Account ({id})")), *id))
            .collect();
        // Ruby's `sort_by(&:first)` on `{label:, value:}` is stable over SQL heap order
        options.sort_by(|a, b| a.0.as_bytes().cmp(b.0.as_bytes()));
        let options: Vec<Value> = options.into_iter().map(|(label, value)| json!({ "label": label, "value": value })).collect();
        Some((Value::Object(policies), Value::Array(options)))
    } else {
        None
    };
    let root_acct = AccountShell::load(&req, &shell, root_id, ACCOUNT_RIGHTS).await?;
    let ctx_acct = if context_account_id == root_id {
        None
    } else {
        Some(AccountShell::load(&req, &shell, context_account_id, ACCOUNT_RIGHTS).await?)
    };
    let acct = ctx_acct.as_ref().unwrap_or(&root_acct);
    let ctx_root_acct = if context_root_id == root_id {
        &root_acct
    } else if context_root_id == context_account_id {
        acct
    } else {
        // load context's root account if distinct from domain root
        &root_acct
    };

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
        Some(z) if user_context => {
            crate::page::layout::preflight_zone(&z.iana)?;
            Some(z.iana)
        }
        _ => None,
    };
    // `User#sortable_name`: the column, else `last_name_first(name)`
    let sortable_name = match user.sortable_name.clone() {
        Some(s) => s,
        None => super::profile_api::sortable_name_of(user.name.as_deref()),
    };
    // `UserMergeData.split_time`
    let split_days = canvas_db::accounts_ext_rows::setting_get(pool, "user_merge_to_split_time")
        .await?
        .map_or(180, |v| crate::api::paginate::ruby_to_i(&v));
    let extras = sdb::show_extras(pool, target_id, context_account_id, split_days).await?;
    // `users/_observers`, for `can_do(@user, @current_user, :manage, :manage_user_details)`
    let default_acct_id = if extras.observers {
        Some(crate::site_admin::default_at(&req.ctx.app, now).await?.id)
    } else {
        None
    };
    let observers = if extras.observers && (ur("manage") || ur("manage_user_details")) {
        let trusted = if root_id == shell.site_admin { vec![root_id] } else { vec![root_id, shell.site_admin] };
        sdb::show_observers(pool, target_id, &trusted).await?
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
        let scope = GroupScope {
            users: vec![UserId(me)],
            groups: groups.iter().map(|g| g.group_id).collect(),
            ..Default::default()
        };
        let gfacts = load_groups(pool, &scope).await?;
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
    // `Enrollment#long_name(@current_user)`: the viewer's course nicknames (external or inline)
    let enr_course_ids: Vec<i64> = enrollments.iter().map(|e| e.course_id).collect();
    let nicknames: Vec<(i64, String)> = match canvas_db::serializer_course_rows::course_nicknames(pool, me, &enr_course_ids).await? {
        Some(n) => n,
        None => {
            let viewer_prefs = sdb::find_user(pool, me).await?.and_then(|u| u.preferences);
            let decoded = super::decode_prefs_hash(viewer_prefs.as_deref())?;
            let map = super::super::dashboard::read_all_nicknames(pool, me, &decoded).await?;
            enr_course_ids.iter().filter_map(|cid| map.get(cid).map(|n| (*cid, n.clone()))).collect()
        }
    };
    // the sidebar's pairing code: `generate_observer_pairing_code`, a student
    // enrollment, and `@context_account.root_account.self_registration?`
    let pairing = ur("generate_observer_pairing_code")
        && canvas_db::calendar_rows::user_has_student_enrollment(pool, target_id).await?
        && sdb::account_has_self_registration(pool, context_root_id).await?;
    // The page only renders the link. The storage backend matters on read.
    let show_page_views = canvas_db::page_views::config(pool).await?.enabled && ur("view_statistics");

    // enrollments: visibility, date state, removal right, order
    let mut views = Vec::new();
    for e in enrollments {
        let ep = &rights.enr[&e.id];
        if !ep.readable {
            continue;
        }
        let friendly_name = if ep.k5_enabled {
            Settings::parse(e.course_settings.as_deref())
                .str("alt_name")
                .filter(|s| !s.is_empty())
                .map(str::to_string)
        } else {
            None
        };
        views.push(EnrollmentView {
            friendly_name,
            nickname: nicknames.iter().find(|(c, _)| *c == e.course_id).map(|(_, n)| n.clone()),
            row: e,
            user_id: target_id,
            can_delete: ep.can_delete,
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

    // `masquerade`: `can_masquerade?(@real_current_user || @current_user, @domain_root_account)`
    let target_fake_student = Settings::parse(user.preferences.as_deref()).truthy("fake_student");
    let has_trusted_login = logins.iter().any(|p| p.account_id == root_id || p.account_id == shell.site_admin);
    let can_masquerade = target_id != me
        && (target_fake_student || (root_acct.can("become_user") && has_trusted_login && rights.root_masq_subset));

    let base = req.base_url();
    let default_host = req.test_host.as_deref().unwrap_or("localhost");
    let name = user.name.clone().unwrap_or_default();
    let short = user.short_name.clone().filter(|s| !s.is_empty()).unwrap_or_else(|| name.clone());

    // Precompute avatar HTML (before any `enrollment_states` writes)
    let avatar_html = if shell.avatars_enabled {
        let reported = {
            use crate::routes::auth::session_cookie::{SessionHash, SessionVal};
            let sess = SessionHash::from_headers_with_expiry(
                &req.ctx.app.cookie_key,
                &headers,
                req.ctx.clock.now().timestamp(),
                req.ctx.session_expire_after,
            );
            sess.get(&format!("reported_{target_id}"))
                .is_some_and(|v| !matches!(v, SessionVal::Nil | SessionVal::Bool(false)))
        };
        let is_acct_admin = acct.can("manage");
        let approved = user.avatar_state.as_deref() == Some("approved");
        let (av_url, av_alt) = if reported && !is_acct_admin && !approved {
            ("/images/messages/avatar-50.png".to_string(), String::new())
        } else {
            let setting = shell.root_settings.str("avatars").unwrap_or("enabled");
            let fallback = format!("{base}/images/messages/avatar-50.png");
            let url = if setting == "disabled" {
                fallback
            } else {
                let source = user.avatar_image_source.as_deref();
                let mut resolved = None;
                if (setting == "enabled" || (setting == "enabled_pending" && approved) || setting == "sis_only")
                    && let Some(img) = user.avatar_image_url.as_deref().filter(|s| !s.is_empty())
                {
                    let located = if matches!(source, Some("attachment" | "external"))
                        && super::profile_api::file_association_access_any_ctx(&req.ctx, target_id).await?
                    {
                        canvas_serializers::avatar::avatar_location(target_id, img).unwrap_or_else(|| img.to_string())
                    } else {
                        img.to_string()
                    };
                    resolved = Some(canvas_serializers::avatar::avatar_fallback_url(Some(&located), &base));
                }
                if resolved.is_none() && setting == "enabled" && source == Some("gravatar") {
                    let email = cdb::user_primary_email(pool, target_id).await?;
                    resolved = Some(canvas_serializers::avatar::gravatar_url(email.as_deref(), 50, None, &base));
                }
                resolved.unwrap_or(fallback)
            };
            (url, short.clone())
        };
        let mut row = format!(
            "<tr>\n<th>Profile Picture:</th>\n<td>\n<span class=\"avatar_image\">\n<span class=\"fs-exclude avatar \" style=\"background-image: url({})\"><span class=\"screenreader-only\">{}</span></span>\n</span>\n",
            esc(&av_url),
            esc(&av_alt),
        );
        if ur("remove_avatar") {
            row.push_str(&format!(
                "<a href=\"{base}/images/users/{target_id}\" class=\"remove_avatar_picture_link\">Remove avatar picture</a>\n"
            ));
        } else if !reported {
            row.push_str(&format!(
                "<a href=\"{base}/images/users/{target_id}/report\" class=\"report_avatar_picture_link\">Report inappropriate picture</a>\n"
            ));
        }
        row.push_str("</td>\n</tr>\n");
        Some(row)
    } else {
        None
    };

    // Precompute email, delete-from-account, adminable accounts before any `enrollment_states` writes
    let target_email = if ur("read_email_addresses") {
        cdb::user_primary_email(pool, target_id).await?
    } else {
        None
    };
    let delete_from_account_link = {
        let first_in_root = logins.iter().position(|p| p.account_id == context_root_id);
        let first_sis = match first_in_root {
            Some(idx) => Some((logins[idx].sis_user_id.is_some(), &rights.login_perms[idx])),
            None => None,
        };
        let can_remove = match first_sis {
            Some((sis, lp)) => {
                let can_del = if sis { lp.manage_sis } else { lp.update };
                can_del && (lp.manage_sis || !sdb::has_active_sis_login_in(pool, me, context_root_id).await?)
            }
            None if sdb::has_account_associations(pool, target_id).await? => {
                let can_del = rights.root_can_add_login;
                can_del && (rights.root_manage_sis || !sdb::has_active_sis_login_in(pool, me, context_root_id).await?)
            }
            None => false,
        };
        if can_remove && course.is_none() {
            let acct_name = login_accts
                .get(&context_root_id)
                .and_then(|a| a.name.as_deref())
                .or(shell.root.name.as_deref())
                .unwrap_or("");
            Some(format!(
                // write-safety: a link, not a write
                "<a href=\"{base}/accounts/{context_root_id}/users/{target_id}/delete\">Delete from {}</a>",
                esc(acct_name)
            ))
        } else {
            None
        }
    };
    let adminable = if extras.account_users { sdb::adminable_accounts(pool, target_id).await? } else { Vec::new() };
    let course_roles = course_roles_json(pool, context_account_id, context_root_id, acct).await?;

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
        let cur = cs::current(pool, e.id, stored, now)
            .await
            .map_err(crate::api::Fallback::after_write)?;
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
    // `@context_account.has_outcomes?`
    if extras.root_outcomes {
        o.push_str(&format!(
            "<div style=\"float: right;\">\n<div>\n<a href=\"/accounts/{context_account_id}/outcomes/users/{target_id}\" class=\"\">See Outcome Results for {}</a>\n</div>\n</div>\n",
            esc(&short)
        ));
    }
    if user.workflow_state == "deleted" {
        o.push_str("<div class=\"alert alert-danger\">\n<i class=\"icon-warning\" aria-hidden=\"true\"></i> This user has been deleted.\n");
        if let Some(mid) = user.merged_into_user_id {
            let mname = user.merged_into_user_name.as_deref().unwrap_or("");
            o.push_str(&format!(
                "They were merged into <a href=\"/users/{mid}\">{}</a>.\n",
                esc(mname)
            ));
        }
        o.push_str("</div>\n");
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
    if let Some(av) = &avatar_html {
        o.push_str(av);
    }
    if ur("read_email_addresses") {
        o.push_str(&format!(
            "<tr>\n<th>Default Email:</th>\n<td class=\"email\" style=\"word-break: break-all\">{}</td>\n</tr>\n",
            esc(target_email.as_deref().unwrap_or(""))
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
        let path = course.as_ref().map(|c| format!("/courses/{}", c.course.id)).unwrap_or_else(|| format!("{base}/"));
        links.push(format!("<a href=\"{path}?become_user_id={target_id}\"> Act as User</a>"));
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
    if let Some(del_link) = delete_from_account_link {
        links.push(del_link);
    }
    if root_acct.can("manage_site_settings") {
        // write-safety: a link, not a write
        links.push(format!("<a class=\"destroy_user_link\" href=\"{base}/api/v1/users/{target_id}\">Delete from ALL accounts</a>"));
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
        let can_reset_mfa = user.has_otp && ur("reset_mfa");
        o.push_str(&logins_fieldset(
            &zone,
            &when,
            &base,
            default_host,
            root_id,
            target_id,
            &logins,
            &rights.login_perms,
            rights.root_can_add_login,
            rights.root_manage_sis,
            can_reset_mfa,
        ));
    }
    js_bundles.push("user");

    if !observers.is_empty() {
        o.push_str(&format!(
            "<fieldset>\n<legend>Observers</legend>\n<table class=\"ic-Table\">\n<caption class=\"screenreader-only\">List of observers for {}</caption>\n<thead>\n<tr>\n<th scope=\"col\">Name</th>\n<th scope=\"col\">Email</th>\n<th scope=\"col\">Last Request</th>\n</tr>\n</thead>\n<tbody>\n",
            esc(&name)
        ));
        let fallback_acct = default_acct_id.unwrap_or(root_id);
        for ob in &observers {
            o.push_str(&format!(
                "<tr>\n<td>\n<a href=\"{base}/accounts/{}/users/{}\">\n{}\n</a>\n</td>\n<td>{}</td>\n<td>{}</td>\n</tr>\n",
                ob.pseudonym_account_id.unwrap_or(fallback_acct),
                ob.id,
                esc(ob.name.as_deref().unwrap_or("")),
                esc(ob.email.as_deref().unwrap_or("")),
                esc(&when(ob.last_request_at)),
            ));
        }
        o.push_str("</tbody>\n</table>\n</fieldset>\n");
    }

    // temporary enrollments fieldset (shown when flag on, at least one temp enrollment, and viewer has temp perm)
    let can_view_temp = ["temporary_enrollments_add", "temporary_enrollments_edit", "temporary_enrollments_delete"]
        .iter()
        .any(|r| acct.can(r));
    let temp_views: Vec<&EnrollmentView> = views.iter().filter(|v| v.row.temporary_source.is_some()).collect();
    let regular_views: Vec<&EnrollmentView> = views.iter().filter(|v| v.row.temporary_source.is_none()).collect();
    if root_temporary_enrollments && !temp_views.is_empty() && can_view_temp {
        o.push_str(&format!(
            "<fieldset id=\"courses\" class=\"\">\n<legend>Temporary Enrollments</legend>\n<div style=\"overflow: hidden; font-size: 0.8em;\" id=\"content\">\n<div id=\"temporary_enrollments_courses_list\" style=\"\">\n<h3>Courses ({})</h3>\n<div class=\"courses\" style=\"font-size: 1.2em\">\n<ul class=\"unstyled_list context_list\" style=\"margin-left: 5px; font-size: 0.9em; margin-bottom: 10px; max-height: 200px; overflow: auto; position: relative;\">\n",
            temp_views.len(),
        ));
        for v in &temp_views {
            o.push_str(&enrollment_li(&base, &when, v, ur("read_reports")));
        }
        o.push_str("</ul>\n</div>\n</div>\n</fieldset>\n");
    }

    // enrollments
    o.push_str("<fieldset id=\"courses\" class=\"\">\n<legend>Enrollments</legend>\n<div style=\"overflow: hidden; font-size: 0.8em;\" id=\"content\">\n");
    o.push_str(&format!(
        "<div id=\"courses_list\" style=\"{}\">\n<h3>Courses {}</h3>\n<div class=\"courses\" style=\"font-size: 1.2em\">\n<ul class=\"unstyled_list context_list\" style=\"margin-left: 5px; font-size: 0.9em; margin-bottom: 10px; max-height: 200px; overflow: auto; position: relative;\">\n",
        if views.is_empty() { "display: none;" } else { "" },
        if regular_views.is_empty() { String::new() } else { format!("({})", regular_views.len()) },
    ));
    for v in &regular_views {
        o.push_str(&enrollment_li(&base, &when, v, ur("read_reports")));
    }
    o.push_str("</ul>\n</div>\n</div>\n");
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
    let context = course.as_ref().map(|c| format!("course_{}", c.course.id)).unwrap_or_default();
    let mut right = format!(
        "<div>\n<a href=\"{}\" class=\"btn button-sidebar-wide\">\n<i class=\"icon-email\"></i>\nMessage {}\n</a>\n<div id=\"dsr-modal-mount-point\"></div>\n<div id=\"manage-temp-enrollments-mount-point\"></div>\n",
        // `message_user_path`: the name goes in unescaped, then the view's `h`
        esc(&format!("/conversations?context_id={context}&user_id={target_id}&user_name={name}")),
        // `context_user_name_display`
        esc(&match &pronouns {
            Some(p) => format!("{short} ({p})"),
            None => short.clone(),
        }),
    );
    if user_session_termination && ur("terminate_sessions") {
        right.push_str("<div id=\"terminate-sessions-mount-point\"></div>\n");
    }
    if pairing {
        right.push_str("<div id=\"pairing-code\"></div>\n");
    }
    right.push_str("</div>\n");

    // ENV
    let mut perms = Map::new();
    perms.insert("can_view_user_generated_access_tokens".into(), json!(ur("view_user_generated_access_tokens")));
    perms.insert("can_manage_sis_pseudonyms".into(), json!(ctx_root_acct.can("manage_sis")));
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
        perms.insert("can_view_temporary_enrollments".into(), json!(can_view_temp));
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
    // Course and account shells supply their own current_context.
    if user_context && (ur("read") || ur("read_as_admin")) {
        env.insert(
            "current_context".into(),
            // `ApplicationController#user_url` is the profile URL for the current user
            json!({ "id": target_id.to_string(), "name": name, "type": "User",
                    "url": if target_id == me { format!("{base}/about/{target_id}") } else { format!("{base}/users/{target_id}") } }),
        );
    }
    env.insert("CONTEXT_USER_DISPLAY_NAME".into(), json!(short));
    env.insert("USER_ID".into(), json!(target_id));
    env.insert("COURSE_ROLES".into(), Value::Array(course_roles));
    env.insert("PERMISSIONS".into(), Value::Object(perms));
    env.insert("ROOT_ACCOUNT_ID".into(), json!(context_root_id));
    env.insert("TIMEZONES".into(), timezones().clone());
    let default_tz = crate::time_parse::account_zone_name(shell.root.default_time_zone.as_deref());
    env.insert("DEFAULT_TIMEZONE_NAME".into(), json!(default_tz));
    env.insert("PV5_ENABLED".into(), json!(false));
    let suspend: Vec<Value> = logins
        .iter()
        .zip(&rights.login_perms)
        .filter(|(p, lp)| p.sis_user_id.as_deref().is_none_or(str::is_empty) || lp.manage_sis)
        .map(|(p, _)| json!({ "id": p.id, "workflow_state": p.workflow_state, "unique_id": p.unique_id }))
        .collect();
    env.insert("user_suspend_status".into(), json!({ "pseudonyms": suspend }));
    // `users/_logins`' js_env runs after the page's own keys
    if can_manage {
        env.insert("PASSWORD_POLICY".into(), password_policy_json(shell.root.settings.as_deref()));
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
        extra_features: if user_context {
            vec![("canvas_k6_theme", json!(false)), ("lti_asset_processor_course", json!(false))]
        } else {
            vec![]
        },
        content: o,
        right_side: Some(right),
        ..Page::default()
    };
    let page = match (course, account_id) {
        (Some(course), _) => course.page(page),
        (None, Some(id)) => AccountShell::load(&req, &shell, id, &[])
            .await
            .map_err(crate::api::Fallback::after_write)?
            .page(page),
        (None, None) => page,
    };
    let mut res = page::render(&req, &shell, page)
        .await
        .map_err(crate::api::Fallback::after_write)?;
    if user.workflow_state == "deleted" {
        *res.status_mut() = axum::http::StatusCode::NOT_FOUND;
        res.extensions_mut().insert(crate::session_sync::Filters::Ran);
    }
    Ok(res)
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
    let uids = p
        .unique_ids
        .as_deref()
        .and_then(|s| serde_json::from_str::<Value>(s).ok())
        .unwrap_or_else(|| json!({}));
    m.insert("unique_ids".into(), uids);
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

/// `users/_logins`, with SSO icons, other-root account links, per-login permissions and MFA reset.
#[allow(clippy::too_many_arguments)]
pub(crate) fn logins_fieldset(
    zone: &CalTz,
    when: &dyn Fn(Option<chrono::NaiveDateTime>) -> String,
    base: &str,
    default_host: &str,
    root_id: i64,
    target: i64,
    logins: &[cdb::LoginPseudonymRow],
    perms: &[LoginPerms],
    can_add: bool,
    root_manage_sis: bool,
    can_reset_mfa: bool,
) -> String {
    let mut o = String::from(
        "<fieldset\nid=\"login_information\"\nclass=\"responsive\"\n>\n<legend>\n<h4 class=\"profileHeader\">\nLogin Information\n</h4>\n</legend>\n<table class=\"ic-Table\">\n",
    );
    let rows = logins.len() + 1;
    for (p, lp) in logins.iter().zip(perms) {
        o.push_str(&format!("<tr class=\"login\" >\n<td class=\"sso-icon\" data-pseudonym-id=\"{}\">\n", p.id));
        if let Some((svg, display)) = sso_icon(lp.auth_type.as_deref()) {
            o.push_str(svg);
            if !svg.ends_with('\n') {
                o.push('\n');
            }
            o.push_str(&format!(
                "<span class=\"screenreader-only\">\nThis login is for {}\n</span>\n",
                esc(display)
            ));
        }
        o.push_str(&format!(
            "</td>\n<th class='overview' scope='row'>\n<b class='unique_id'>{}</b>\n",
            esc(&p.unique_id)
        ));
        if (p.sis_user_id.is_some() && lp.read_sis) || lp.manage_sis {
            o.push_str(&format!(
                "<div>\nSIS ID: <span id=\"sis_user_id_{id}\" class=\"sis_user_id\">{}</span>\n</div>\n<div style=\"display:none\" class=\"can_edit_sis_user_id\">{}</div>\n",
                esc(p.sis_user_id.as_deref().unwrap_or("")),
                lp.manage_sis,
                id = p.id,
            ));
        }
        if (p.integration_id.is_some() && lp.read_sis) || lp.manage_sis {
            o.push_str(&format!(
                "<div>\nIntegration ID: <span id=\"integration_id_{id}\" class=\"integration_id\">{}</span>\n</div>\n",
                esc(p.integration_id.as_deref().unwrap_or("")),
                id = p.id,
            ));
        }
        let acct_href = if p.account_id == root_id {
            format!("{base}/accounts/{}", p.account_id)
        } else {
            format!("http://{default_host}/accounts/{}/users/{target}", p.account_id)
        };
        o.push_str(&format!(
            "</th>\n<td class='account'>\n<a class=\"account_name\" href=\"{acct_href}\">{}</a>\n</td>\n<td class='details'>\n{}</td>\n",
            esc(&lp.account_name),
            if rows > 2 { last_login_html(when, &LoginTimes::of(p)) } else { String::new() },
        ));
        if lp.update {
            o.push_str(&format!(
                "<td class='links {pw} {da}'>\n<a href=\"#\" rel=\"{base}/users/{target}/pseudonyms/{id}\" class=\"edit_pseudonym_link\" data-account-id=\"{aid}\"><i class=\"icon-edit standalone-icon\"></i></a>\n<a href=\"#\" rel=\"{base}/users/{target}/pseudonyms/{id}\" class=\"delete_pseudonym_link\" style=\"{hide}\"><i class=\"icon-end standalone-icon\"></i></a>\n<div id=\"edit_pseudonym_mount_point\"></div>\n</td>\n",
                id = p.id,
                aid = p.account_id,
                hide = if rows <= 2 || !lp.delete { "display: none;" } else { "" },
                pw = if lp.change_password { "passwordable" } else { "" },
                da = if lp.canvas_auth { "" } else { "delegated-auth" },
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
    if can_add || can_reset_mfa {
        o.push_str("<tr class=\"add_holder\">\n<td colspan=\"5\">\n");
        if can_add {
            o.push_str(&format!(
                "<a href=\"#\" rel=\"{base}/users/{target}/pseudonyms\" data-can-manage-sis=\"{root_manage_sis}\"  class=\"add_pseudonym_link\">Add Login</a>\n<div id=\"add_pseudonym_mount_point\"></div>\n"
            ));
        }
        if can_add && can_reset_mfa {
            o.push_str(" | ");
        }
        if can_reset_mfa {
            o.push_str(&format!(
                "<a href=\"/users/{target}/mfa\" class=\"reset_mfa_link\">Reset Multi-Factor Authentication</a>\n"
            ));
        }
        o.push_str("</td>\n</tr>\n");
    }
    let mut details: Vec<Value> = logins.iter().map(|p| login_json(zone, p)).collect();
    details.push(Value::Null);
    o.push_str(&format!(
        "</table>\n<div class='inst-extension-login-information' data-extension-details=\"{}\"></div>\n</fieldset>\n",
        esc(&serde_json::to_string(&details).unwrap_or_default())
    ));
    o
}

/// `users/_logins`' per-login rights: `can_do(pseudonym, @current_user, ...)`
/// and the login's account's name and auth provider type.
pub(crate) fn login_perms(
    p: &Policy,
    logins: &[cdb::LoginPseudonymRow],
    login_accts: &HashMap<i64, sdb::ShowLoginAccount>,
    provider_types: &HashMap<i64, String>,
    target_id: i64,
    me: i64,
    u_read: bool,
) -> Vec<LoginPerms> {
    let me_id = Some(UserId(me));
    logins
        .iter()
        .map(|ps| {
            let acct_p = p.account(AccountId(ps.account_id));
            let info = login_accts.get(&ps.account_id);
            let acct_settings = Settings::parse(info.and_then(|a| a.settings.as_deref()));
            let canvas_auth = info.is_some_and(|a| a.canvas_auth);
            let auth_type = ps.authentication_provider_id.and_then(|id| provider_types.get(&id).cloned());
            let read_sis = p.grants(acct_p, me_id, "read_sis");
            let update = p.grants(acct_p, me_id, "manage_user_logins")
                && p.has_subset_of_account_permissions(UserId(target_id), me_id, AccountId(ps.account_id))
                && u_read;
            let manage_sis = p.grants(acct_p, me_id, "manage_sis") && update;
            let delete = if ps.sis_user_id.is_some() { manage_sis } else { update };
            let passwordable = auth_type.as_deref() == Some("canvas") || (auth_type.is_none() && canvas_auth);
            let change_password = passwordable
                && (target_id == me || (acct_settings.truthy("admins_can_change_passwords") && update));
            LoginPerms {
                read_sis,
                update,
                manage_sis,
                delete,
                change_password,
                canvas_auth,
                account_name: info.and_then(|a| a.name.clone()).unwrap_or_default(),
                auth_type,
            }
        })
        .collect()
}

/// `users/_enrollment`.
fn enrollment_li(
    base: &str,
    when: &dyn Fn(Option<chrono::NaiveDateTime>) -> String,
    v: &EnrollmentView,
    read_reports: bool,
) -> String {
    let e = &v.row;
    let unpublished = matches!(e.course_state.as_str(), "created" | "claimed");
    // `long_name`: `friendly_name` (elementary `alt_name`), else user nickname, else course name
    let course_name = v
        .friendly_name
        .as_deref()
        .or(v.nickname.as_deref())
        .or(e.course_name.as_deref())
        .unwrap_or("Course");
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
        "<span\nclass=\"subtitle\"\nstyle=\"word-break: break-word\">\n{readable_state},\nEnrolled as: {role}\n"
    ));
    if e.temporary_source.is_some()
        && let (Some(st), Some(en)) = (e.start_at, e.end_at)
    {
        o.push_str(&format!(
            "| {} - {}\n| {}\n",
            esc(&when(Some(st))),
            esc(&when(Some(en))),
            esc(e.temporary_source_name.as_deref().unwrap_or("")),
        ));
    }
    if e.associated_user_id.is_some() {
        o.push_str(&format!(
            "(Linked to {})\n",
            esc(e.associated_user_name.as_deref().unwrap_or("")),
        ));
    }
    o.push_str("</span>\n</a>\n<span style=\"float: right; margin-right: 5px; margin-top: 3px;\">\n");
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
