//! Loads the `Facts` a request's permission checks read, in a fixed number
//! of queries, from the users, accounts and courses it names. Everything a
//! rule reaches is the actor's or a target user's rows, or an account or
//! course those rows point at, so this closure is complete.

use std::collections::{BTreeSet, HashMap};

use chrono::NaiveDateTime;
use sqlx::{FromRow, PgPool};

use crate::facts::*;
use crate::ids::{AccountId, CourseId, RoleId, UserId};
use crate::registry::BaseRole;

/// Switchman ids per shard (`canvas_core::id::IDS_PER_SHARD`).
pub(crate) const IDS_PER_SHARD: i64 = 10_000_000_000_000;

/// What a request checks: the acting user plus any target users, accounts
/// and courses. Pseudonym checks need only their owner in `users`.
#[derive(Clone, Debug, Default)]
pub struct Scope {
    pub users: Vec<UserId>,
    pub accounts: Vec<AccountId>,
    pub courses: Vec<CourseId>,
}

#[derive(FromRow)]
struct AccountRow {
    id: i64,
    parent_account_id: Option<i64>,
    root_account_id: Option<i64>,
    workflow_state: String,
    account_calendar_visible: bool,
    settings: Option<String>,
}

#[derive(FromRow)]
struct CourseRow {
    id: i64,
    account_id: i64,
    root_account_id: i64,
    workflow_state: String,
    enrollment_term_id: Option<i64>,
    conclude_at: Option<NaiveDateTime>,
    restrict_enrollments_to_course_dates: Option<bool>,
    is_public: Option<bool>,
    template: bool,
    sis_source_id: Option<String>,
    settings: Option<String>,
}

#[derive(FromRow)]
struct EnrollmentRow {
    user_id: i64,
    course_id: i64,
    #[sqlx(rename = "type")]
    kind: String,
    role_id: i64,
    workflow_state: String,
    state: Option<String>,
    restricted_access: Option<bool>,
    associated_user_id: Option<i64>,
    root_account_id: i64,
}

fn ids<T: Copy>(v: impl IntoIterator<Item = T>, raw: impl Fn(T) -> i64) -> Vec<i64> {
    v.into_iter()
        .map(raw)
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect()
}

pub async fn load(pool: &PgPool, scope: &Scope) -> Result<Facts, sqlx::Error> {
    let mut f = Facts::default();
    let mut users = ids(scope.users.iter().copied(), |u| u.0);
    // `User#active_merged_into_user`: the first user down a merged user's
    // `merged_into_user` chain (20 at most) with account associations
    let merged: Vec<(i64, i64)> = sqlx::query_as(
        "WITH RECURSIVE chain(root, id, depth) AS (
             SELECT u.id, u.merged_into_user_id, 1 FROM users u
             WHERE u.id = ANY($1) AND u.merged_into_user_id IS NOT NULL
             UNION ALL
             SELECT c.root, u.merged_into_user_id, c.depth + 1 FROM chain c JOIN users u ON u.id = c.id
             WHERE u.merged_into_user_id IS NOT NULL AND c.depth < 20
         )
         SELECT DISTINCT ON (root) root, id FROM chain
         WHERE EXISTS (SELECT 1 FROM user_account_associations a WHERE a.user_id = chain.id)
         ORDER BY root, depth",
    )
    .bind(&users)
    .fetch_all(pool)
    .await?;
    let merged_into: std::collections::HashMap<i64, i64> = merged.iter().copied().collect();
    users = ids(users.iter().copied().chain(merged.iter().map(|m| m.1)), |u| u);
    let setting = |name: &'static str| {
        sqlx::query_scalar::<_, String>("SELECT value FROM public.settings WHERE name = $1")
            .bind(name)
            .fetch_optional(pool)
    };
    let special = |v: Option<String>| AccountId(v.and_then(|v| v.parse().ok()).unwrap_or(0));
    f.site_admin = special(setting("site_admin_account_id").await?);
    f.default_account = special(setting("default_account_id").await?);
    f.custom_site_admin_roles = setting("allowed_custom_site_admin_roles")
        .await?
        .map(|v| {
            v.split(',')
                .filter(|s| !s.is_empty())
                .map(String::from)
                .collect()
        })
        .unwrap_or_default();
    f.enabled_plugins = sqlx::query_scalar(
        "SELECT name FROM plugin_settings WHERE NOT COALESCE(disabled, false)",
    )
    .fetch_all(pool)
    .await?;

    let user_rows: Vec<(i64, String, Option<String>)> = sqlx::query_as(
        "SELECT id, workflow_state, preferences FROM users WHERE id = ANY($1)",
    )
    .bind(&users)
    .fetch_all(pool)
    .await?;
    for (id, state, prefs) in user_rows {
        let prefs = Settings::parse(prefs.as_deref());
        f.users.insert(
            UserId(id),
            User {
                id: UserId(id),
                deleted: state == "deleted",
                fake_student_pref: prefs.truthy("fake_student"),
                active_merged_into: merged_into.get(&id).copied().map(UserId),
            },
        );
    }

    let enrollments: Vec<EnrollmentRow> = sqlx::query_as(
        "SELECT e.user_id, e.course_id, e.type, e.role_id, e.workflow_state, s.state, s.restricted_access,
                e.associated_user_id, e.root_account_id
         FROM enrollments e LEFT JOIN enrollment_states s ON s.enrollment_id = e.id
         WHERE e.user_id = ANY($1) ORDER BY e.id",
    )
    .bind(&users)
    .fetch_all(pool)
    .await?;
    for e in enrollments {
        let Some(kind) = EnrollmentType::parse(&e.kind) else {
            continue;
        };
        f.enrollments.push(Enrollment {
            user: UserId(e.user_id),
            course: CourseId(e.course_id),
            kind,
            role: RoleId(e.role_id),
            workflow_state: e.workflow_state,
            date_state: e
                .state
                .as_deref()
                .and_then(DateState::parse)
                .unwrap_or(DateState::Missing),
            restricted_access: e.restricted_access.unwrap_or(false),
            associated_user: e.associated_user_id.map(UserId),
            root_account: AccountId(e.root_account_id),
        });
    }

    let account_users: Vec<(i64, i64, i64, String)> = sqlx::query_as(
        "SELECT account_id, user_id, role_id, workflow_state FROM account_users WHERE user_id = ANY($1) ORDER BY id",
    )
    .bind(&users)
    .fetch_all(pool)
    .await?;
    f.account_users = account_users
        .into_iter()
        .map(|(a, u, r, s)| AccountUser {
            account: AccountId(a),
            user: UserId(u),
            role: RoleId(r),
            active: s == "active",
        })
        .collect();

    let logins: Vec<(i64, i64, i64, String)> = sqlx::query_as(
        "SELECT id, user_id, account_id, workflow_state FROM pseudonyms WHERE user_id = ANY($1) ORDER BY position, id",
    )
    .bind(&users)
    .fetch_all(pool)
    .await?;
    f.pseudonyms = logins
        .into_iter()
        .map(|(id, u, a, s)| Pseudonym {
            id,
            user: UserId(u),
            account: AccountId(a),
            active: s != "deleted",
        })
        .collect();

    // Switchman: the association reads the user's home shard; `.shard(user)`
    // reads `associated_shards`, which is only the default shard in OSS.
    let assoc: Vec<(i64, i64, i32, bool, bool)> = sqlx::query_as(
        "SELECT user_id, account_id, depth, div(id, $2) = div(user_id, $2), id < $2
           FROM user_account_associations WHERE user_id = ANY($1) ORDER BY user_id, depth, id",
    )
    .bind(&users)
    .bind(IDS_PER_SHARD)
    .fetch_all(pool)
    .await?;
    f.default_shard_user_accounts = assoc
        .iter()
        .filter(|r| r.4)
        .map(|&(u, a, ..)| (UserId(u), AccountId(a)))
        .collect();
    f.user_accounts = assoc
        .into_iter()
        .filter(|r| r.3)
        .map(|(u, a, d, ..)| (UserId(u), AccountId(a), d))
        .collect();

    let links: Vec<(i64, i64)> = sqlx::query_as(
        "SELECT observer_id, user_id FROM user_observers WHERE observer_id = ANY($1) AND workflow_state <> 'deleted'",
    )
    .bind(&users)
    .fetch_all(pool)
    .await?;
    f.observation_links = links
        .into_iter()
        .map(|(o, s)| (UserId(o), UserId(s)))
        .collect();

    let course_ids = ids(
        scope
            .courses
            .iter()
            .copied()
            .chain(f.enrollments.iter().map(|e| e.course)),
        |c| c.0,
    );
    let courses: Vec<CourseRow> = sqlx::query_as(
        "SELECT id, account_id, root_account_id, workflow_state, enrollment_term_id, conclude_at,
                restrict_enrollments_to_course_dates, is_public, template, sis_source_id, settings
         FROM courses WHERE id = ANY($1)",
    )
    .bind(&course_ids)
    .fetch_all(pool)
    .await?;
    for c in courses {
        let state = match c.workflow_state.as_str() {
            "created" => CourseState::Created,
            "claimed" => CourseState::Claimed,
            "available" => CourseState::Available,
            "completed" => CourseState::Completed,
            _ => CourseState::Deleted,
        };
        f.courses.insert(
            CourseId(c.id),
            Course {
                id: CourseId(c.id),
                account: AccountId(c.account_id),
                root_account: AccountId(c.root_account_id),
                state,
                term: c.enrollment_term_id,
                conclude_at: c.conclude_at,
                restrict_to_dates: c.restrict_enrollments_to_course_dates.unwrap_or(false),
                is_public: c.is_public.unwrap_or(false),
                template: c.template,
                has_sis_source_id: c.sis_source_id.is_some(),
                settings: Settings::parse(c.settings.as_deref()),
            },
        );
    }

    let course_accounts: Vec<(i64, i64)> = sqlx::query_as(
        "SELECT DISTINCT course_id, account_id FROM course_account_associations
         WHERE course_id = ANY($1) AND course_section_id IS NULL",
    )
    .bind(&course_ids)
    .fetch_all(pool)
    .await?;
    f.course_accounts = course_accounts
        .into_iter()
        .map(|(c, a)| (CourseId(c), AccountId(a)))
        .collect();

    let term_ids = ids(f.courses.values().filter_map(|c| c.term), |t| t);
    let terms: Vec<(i64, Option<NaiveDateTime>)> =
        sqlx::query_as("SELECT id, end_at FROM enrollment_terms WHERE id = ANY($1)")
            .bind(&term_ids)
            .fetch_all(pool)
            .await?;
    f.terms = terms
        .into_iter()
        .map(|(id, end_at)| (id, Term { end_at }))
        .collect();

    // every account named so far, with its chain; then the roots' manually
    // created courses accounts, which `create_courses` compares against
    let mut wanted: Vec<AccountId> = [f.site_admin, f.default_account].into();
    wanted.extend(&scope.accounts);
    wanted.extend(f.courses.values().flat_map(|c| [c.account, c.root_account]));
    wanted.extend(f.course_accounts.iter().map(|(_, a)| *a));
    wanted.extend(f.account_users.iter().map(|au| au.account));
    wanted.extend(f.pseudonyms.iter().map(|p| p.account));
    wanted.extend(f.user_accounts.iter().map(|(_, a, _)| *a));
    wanted.extend(f.enrollments.iter().map(|e| e.root_account));
    load_accounts(pool, &mut f.accounts, &wanted).await?;
    let mccs: Vec<AccountId> = f
        .accounts
        .values()
        .filter_map(|a| a.settings.int("manually_created_courses_account_id"))
        .map(AccountId)
        .collect();
    load_accounts(pool, &mut f.accounts, &mccs).await?;

    let role_ids = ids(
        f.account_users
            .iter()
            .map(|au| au.role)
            .chain(f.enrollments.iter().map(|e| e.role)),
        |r| r.0,
    );
    let roles: Vec<(i64, String, String, Option<i64>, String)> = sqlx::query_as(
        "SELECT id, name, base_role_type, account_id, workflow_state FROM roles WHERE id = ANY($1)",
    )
    .bind(&role_ids)
    .fetch_all(pool)
    .await?;
    for (id, name, base, account, state) in roles {
        let state = match state.as_str() {
            "built_in" => RoleState::BuiltIn,
            "active" => RoleState::Active,
            "inactive" => RoleState::Inactive,
            _ => RoleState::Deleted,
        };
        let base = BaseRole::parse(&base).unwrap_or(BaseRole::NoPermissions);
        f.roles.insert(
            RoleId(id),
            Role {
                id: RoleId(id),
                name,
                base,
                account: account.map(AccountId),
                state,
            },
        );
    }

    let account_ids = ids(f.accounts.keys().copied(), |a| a.0);
    let overrides: Vec<(i64, i64, String, bool, bool, bool, bool)> = sqlx::query_as(
        "SELECT context_id, role_id, permission, enabled, locked, applies_to_self, applies_to_descendants
         FROM role_overrides
         WHERE context_type = 'Account' AND context_id = ANY($1) AND role_id = ANY($2) AND enabled IS NOT NULL",
    )
    .bind(&account_ids)
    .bind(&role_ids)
    .fetch_all(pool)
    .await?;
    f.overrides = overrides
        .into_iter()
        .map(
            |(a, r, perm, enabled, locked, applies_to_self, applies_to_descendants)| {
                (
                    (AccountId(a), RoleId(r), perm),
                    RoleOverride {
                        enabled,
                        locked,
                        applies_to_self,
                        applies_to_descendants,
                    },
                )
            },
        )
        .collect::<HashMap<_, _>>();
    Ok(f)
}

/// Adds `role_ids` that `load` didn't reach (no scoped user holds them), with
/// their overrides on the loaded accounts, e.g. the role an admin is granted.
pub async fn load_roles(pool: &PgPool, f: &mut Facts, role_ids: &[RoleId]) -> Result<(), sqlx::Error> {
    let missing = ids(role_ids.iter().copied().filter(|r| !f.roles.contains_key(r)), |r| r.0);
    if missing.is_empty() {
        return Ok(());
    }
    let roles: Vec<(i64, String, String, Option<i64>, String)> = sqlx::query_as(
        "SELECT id, name, base_role_type, account_id, workflow_state FROM roles WHERE id = ANY($1)",
    )
    .bind(&missing)
    .fetch_all(pool)
    .await?;
    for (id, name, base, account, state) in roles {
        let state = match state.as_str() {
            "built_in" => RoleState::BuiltIn,
            "active" => RoleState::Active,
            "inactive" => RoleState::Inactive,
            _ => RoleState::Deleted,
        };
        let base = BaseRole::parse(&base).unwrap_or(BaseRole::NoPermissions);
        f.roles.insert(RoleId(id), Role { id: RoleId(id), name, base, account: account.map(AccountId), state });
    }
    let account_ids = ids(f.accounts.keys().copied(), |a| a.0);
    let overrides: Vec<(i64, i64, String, bool, bool, bool, bool)> = sqlx::query_as(
        "SELECT context_id, role_id, permission, enabled, locked, applies_to_self, applies_to_descendants
         FROM role_overrides
         WHERE context_type = 'Account' AND context_id = ANY($1) AND role_id = ANY($2) AND enabled IS NOT NULL",
    )
    .bind(&account_ids)
    .bind(&missing)
    .fetch_all(pool)
    .await?;
    for (a, r, perm, enabled, locked, applies_to_self, applies_to_descendants) in overrides {
        f.overrides.insert(
            (AccountId(a), RoleId(r), perm),
            RoleOverride { enabled, locked, applies_to_self, applies_to_descendants },
        );
    }
    Ok(())
}

/// Loads `wanted` and their parent chains, skipping accounts already loaded.
async fn load_accounts(
    pool: &PgPool,
    into: &mut HashMap<AccountId, Account>,
    wanted: &[AccountId],
) -> Result<(), sqlx::Error> {
    let missing = ids(
        wanted.iter().copied().filter(|a| !into.contains_key(a)),
        |a| a.0,
    );
    let rows: Vec<AccountRow> = sqlx::query_as(
        "WITH RECURSIVE chain AS (
           SELECT * FROM accounts WHERE id = ANY($1)
           UNION SELECT a.* FROM accounts a JOIN chain ON a.id = chain.parent_account_id
         )
         SELECT id, parent_account_id, root_account_id, workflow_state, account_calendar_visible, settings FROM chain",
    )
    .bind(&missing)
    .fetch_all(pool)
    .await?;
    for a in rows {
        into.insert(
            AccountId(a.id),
            Account {
                id: AccountId(a.id),
                parent: a.parent_account_id.map(AccountId),
                root: a.root_account_id.filter(|r| *r != 0).map(AccountId),
                active: a.workflow_state != "deleted",
                calendar_visible: a.account_calendar_visible,
                settings: Settings::parse(a.settings.as_deref()),
            },
        );
    }
    Ok(())
}
