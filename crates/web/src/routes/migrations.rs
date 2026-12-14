//! The `migrations` route group:
//! - `ContentMigrationsController` (`/api/v1/{courses,accounts,groups,users}/:id/content_migrations*`)
//! - `ContentImportsController` (`/api/v1/courses/:course_id/course_copy*`)
//! - `MigrationIssuesController` (`/api/v1/{courses,accounts,groups,users}/:id/content_migrations/:cm_id/migration_issues*`)
//! - `ContentExportsApiController` & `ContentExportsController` (`/api/v1/{courses,groups,users}/:id/content_exports*`, `/api/v1/courses/:id/content_list`, `/courses/:id/content_exports*`)
//! - `MasterCourses::MasterTemplatesController` (`/api/v1/courses/:id/blueprint_templates/*`, `/api/v1/courses/:id/blueprint_subscriptions*`)
//! - `EpubExportsController` (`/api/v1/epub_exports`, `/api/v1/courses/:id/epub_exports*`)

mod content_exports;
mod content_imports;
mod content_migrations;
mod content_shares;
mod epub_exports;
mod exports_page;
mod import_page;
mod master_courses;
mod migration_issues;
pub(crate) use migration_issues::migration_with_issues;
mod user_exports_page;
mod web_zip_exports;

use std::collections::BTreeSet;

use axum::Router;
use axum::http::{HeaderValue, StatusCode, header};
use axum::response::Response;
use canvas_core::yaml::{self, RubyValue, Value as YVal};
use canvas_db::feature_flags::ContextRef;
use canvas_db::migrations_rows::{self as db, ContentMigrationRow, MigrationCourseRow};
use canvas_flags::{Env, Target};
use canvas_jobs::queue::{Strand, priority};
use canvas_jobs::ruby::{self as ruby_jobs, PerformableMethod, RubyJob, RubyOptions, shard_id_from_default};
use canvas_policy::Policy;
use canvas_policy::enrollment_facts::{GroupScope, load_groups};
use canvas_policy::facts::Facts;
use canvas_policy::ids::{AccountId, CourseId, UserId};
use chrono::{NaiveDateTime, TimeDelta};
use serde_json::{Map, Value, json};

use crate::AppState;
use crate::api::{ApiError, Call, Fallback, Page, Param};
use crate::policy_flags::PolicyFlags;

pub type Outcome = Result<Response, Fallback>;

pub(crate) const GRANULAR_MANAGE_COURSE_CONTENT: &[&str] = &[
    "manage_course_content_add",
    "manage_course_content_edit",
    "manage_course_content_delete",
];

pub(crate) const GRANULAR_FILE_PERMS: &[&str] = &[
    "manage_files_add",
    "manage_files_edit",
    "manage_files_delete",
];

pub fn routes() -> Router<AppState> {
    Router::new()
        .merge(content_migrations::routes())
        .merge(content_imports::routes())
        .merge(migration_issues::routes())
        .merge(content_exports::routes())
        .merge(master_courses::routes())
        .merge(epub_exports::routes())
        .merge(web_zip_exports::routes())
        .merge(content_shares::routes())
        .merge(import_page::routes())
}

// ---------------------------------------------------------------------------
// Policy & auth helpers
// ---------------------------------------------------------------------------

pub(crate) struct Perm<'a> {
    pub facts: Facts,
    pub site_admin: i64,
    flags: PolicyFlags<'a>,
    pub env: Env<'a>,
    pub now: NaiveDateTime,
}

impl<'a> Perm<'a> {
    pub async fn load(call: &'a Call, scope: &GroupScope) -> Result<Perm<'a>, Fallback> {
        let app = &call.ctx.app;
        let pool = app.db.default_pool();
        let site_admin = crate::site_admin::id(&call.ctx).await?;
        let mut scope = scope.clone();
        scope
            .accounts
            .extend([AccountId(site_admin), AccountId(call.ctx.domain_root_account.id)]);
        Ok(Perm {
            facts: load_groups(pool, &scope).await?,
            site_admin,
            flags: PolicyFlags::new(&app.flags),
            env: Env {
                pool,
                registry: &app.flags,
                site_admin_id: Some(site_admin),
                domain_root_account_id: Some(call.ctx.domain_root_account.id),
                local: app.test_mode,
            },
            now: call.ctx.clock.now_naive(),
        })
    }

    pub async fn ask<T>(&mut self, mut ask: impl FnMut(&Policy) -> T) -> Result<T, Fallback> {
        let (facts, now) = (&self.facts, self.now);
        Ok(self
            .flags
            .settle(&self.env, |features| ask(&Policy::new(facts, features, now)))
            .await?)
    }

    pub async fn feature_enabled(&self, target: ContextRef, flag: &str) -> Result<bool, Fallback> {
        let Some(t) = Target::load(&self.env, target).await? else {
            return Ok(false);
        };
        Ok(self.env.feature_enabled(&t, flag).await?)
    }

    pub async fn feature_allowed(&self, target: ContextRef, flag: &str) -> Result<bool, Fallback> {
        let Some(t) = Target::load(&self.env, target).await? else {
            return Ok(false);
        };
        Ok(self.env.feature_allowed(&t, flag).await?)
    }
}

pub(crate) fn require_user(call: &Call) -> Result<Option<Response>, Fallback> {
    match &call.ctx.login {
        None => Ok(Some(call.error(ApiError::Unauthenticated))),
        Some(l) if l.pseudonym.is_none() => Err(Fallback::LOGIN_REQUIRED),
        Some(_) => Ok(None),
    }
}

pub(crate) fn unauthorized(call: &Call) -> Response {
    if call.ctx.login.is_some() {
        call.error(ApiError::Unauthorized)
    } else {
        let mut res = call.error(ApiError::Unauthenticated);
        let h = res.headers_mut();
        h.insert(header::PRAGMA, HeaderValue::from_static("no-cache"));
        h.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
        res
    }
}

pub(crate) fn not_found(call: &Call) -> Response {
    call.error(ApiError::NotFound)
}

pub(crate) fn bad_request_msg(call: &Call, msg: impl Into<String>) -> Response {
    call.error(ApiError::Json(
        StatusCode::BAD_REQUEST,
        json!({ "message": msg.into() }),
    ))
}

/// An API action's `render status: ...` with no JSON template:
/// `ActionView::MissingTemplate`, rescued at :info by
/// `rescue_expected_error_type`, so `rescue_action_in_api` adds no report id.
pub(crate) fn missing_template_api(call: &Call) -> Response {
    let body = json!({ "errors": [{ "message": "An error occurred.", "error_code": "internal_server_error" }] });
    call.error(ApiError::Json(StatusCode::INTERNAL_SERVER_ERROR, body))
}

pub(crate) fn strip_json(raw: &str) -> &str {
    raw.strip_suffix(".json").unwrap_or(raw)
}

/// `scope.find(params[...])`'s id: [`crate::api::find::NO_ROW`] when no row
/// can match.
pub(crate) fn find_param(raw: &str) -> Result<i64, Fallback> {
    Ok(crate::api::find::find_id(strip_json(raw))?.unwrap_or(crate::api::find::NO_ROW))
}

/// `scope.where(id: params[...])`'s id: [`crate::api::find::NO_ROW`] when no
/// row can match.
pub(crate) fn where_param(raw: &str) -> i64 {
    crate::api::find::where_id(strip_json(raw)).unwrap_or(crate::api::find::NO_ROW)
}

pub(crate) async fn resolve_course(
    call: &Call,
    raw: &str,
) -> Result<Option<MigrationCourseRow>, Fallback> {
    // `api_find(Course, raw)`
    let Some(id) = crate::api::find::course_id(call, strip_json(raw)).await? else {
        return Ok(None);
    };
    Ok(db::course_by_id(call.ctx.app.db.default_pool(), id).await?)
}

/// `attachment_json(export.attachment, user, {}, can_view_hidden_files: true)`'s
/// result for an export, migration or epub file. Those files live in the
/// export's, migration's or user's context, so no module item can gate them,
/// and the callers pass no includes or blueprint course: nothing is left for
/// the serializer to bail on.
pub(crate) fn export_attachment_json(r: canvas_serializers::Json) -> Map<String, Value> {
    r.expect("attachment_json for an export file")
}

pub(crate) fn iso8601(t: NaiveDateTime) -> String {
    t.format("%Y-%m-%dT%H:%M:%SZ").to_string()
}

pub(crate) fn iso8601_opt(t: Option<NaiveDateTime>) -> Value {
    t.map_or(Value::Null, |dt| Value::String(iso8601(dt)))
}

pub(crate) fn value_to_boolean(raw: Option<&str>) -> bool {
    let Some(s) = raw else { return false };
    matches!(s.trim().to_ascii_lowercase().as_str(), "1" | "true" | "t" | "yes" | "y" | "on")
}

pub(crate) fn param_to_boolean(p: Option<&Param>) -> bool {
    match p {
        Some(Param::Bool(b)) => *b,
        Some(Param::Str(s)) | Some(Param::Num(s)) => value_to_boolean(Some(s)),
        _ => false,
    }
}

pub(crate) fn param_as_str(p: &Param) -> Option<String> {
    match p {
        Param::Str(s) | Param::Num(s) => Some(s.clone()),
        Param::Bool(b) => Some(if *b { "true".into() } else { "false".into() }),
        Param::Null => None,
        _ => None,
    }
}

pub(crate) fn param_to_json(p: &Param) -> Value {
    match p {
        Param::Str(s) => Value::String(s.clone()),
        Param::Num(s) => s
            .parse::<i64>()
            .map(Value::from)
            .or_else(|_| s.parse::<f64>().map(Value::from))
            .unwrap_or_else(|_| Value::String(s.clone())),
        Param::Bool(b) => Value::Bool(*b),
        Param::Null => Value::Null,
        Param::List(list) => Value::Array(list.iter().map(param_to_json).collect()),
        Param::Hash(h) => Value::Object(
            h.iter()
                .map(|(k, v)| (k.clone(), param_to_json(v)))
                .collect(),
        ),
    }
}

pub(crate) fn page_bounds(call: &Call) -> Result<(i64, i64), Response> {
    let Some(page) = Page::from_params(&call.params, 0) else {
        return Err(not_found(call));
    };
    let offset = (page.current - 1)
        .saturating_mul(i128::from(page.per_page))
        .min(i128::from(i64::MAX)) as i64;
    Ok((page.per_page, offset))
}

pub(crate) fn with_links(call: &Call, res: Response, url: &str, total: i64) -> Response {
    let Some(page) = Page::from_params(&call.params, total.max(0) as usize) else {
        return res;
    };
    let link = page.link_header(url, &call.params);
    crate::api::with_link(res, &link)
}

// ---------------------------------------------------------------------------
// Context abstraction (Course / Account / Group / User)
// ---------------------------------------------------------------------------

#[derive(Clone, Debug)]
pub(crate) enum MigContext {
    Course(MigrationCourseRow),
    Account(db::MigrationAccountRow),
    Group(db::MigrationGroupRow),
    User(db::MigrationUserRow),
}

impl MigContext {
    pub fn context_type(&self) -> &'static str {
        match self {
            MigContext::Course(_) => "Course",
            MigContext::Account(_) => "Account",
            MigContext::Group(_) => "Group",
            MigContext::User(_) => "User",
        }
    }

    pub fn id(&self) -> i64 {
        match self {
            MigContext::Course(c) => c.id,
            MigContext::Account(a) => a.id,
            MigContext::Group(g) => g.id,
            MigContext::User(u) => u.id,
        }
    }

    pub fn root_account_id(&self) -> i64 {
        match self {
            MigContext::Course(c) => c.root_account_id,
            MigContext::Account(a) => a.root_account_id.unwrap_or(a.id),
            MigContext::Group(g) => g.root_account_id.unwrap_or(0),
            MigContext::User(_) => 0,
        }
    }

    pub fn api_prefix(&self) -> &'static str {
        match self {
            MigContext::Course(_) => "courses",
            MigContext::Account(_) => "accounts",
            MigContext::Group(_) => "groups",
            MigContext::User(_) => "users",
        }
    }

    pub fn add_to_scope(&self, scope: &mut GroupScope) {
        match self {
            MigContext::Course(c) => {
                scope.courses.push(CourseId(c.id));
                scope.accounts.push(AccountId(c.account_id));
                scope.accounts.push(AccountId(c.root_account_id));
            }
            MigContext::Account(a) => {
                scope.accounts.push(AccountId(a.id));
                if let Some(ra) = a.root_account_id {
                    scope.accounts.push(AccountId(ra));
                }
            }
            MigContext::Group(g) => {
                scope.groups.push(g.id);
                if let Some(ra) = g.root_account_id {
                    scope.accounts.push(AccountId(ra));
                }
            }
            MigContext::User(u) => {
                scope.users.push(UserId(u.id));
            }
        }
    }

    pub fn grants_any(&self, p: &Policy, me: Option<UserId>, rights: &[&str]) -> bool {
        match self {
            MigContext::Course(c) => {
                let Some(row) = p.facts.courses.get(&CourseId(c.id)) else {
                    return false;
                };
                rights.iter().any(|r| p.grants(row, me, r))
            }
            MigContext::Account(a) => {
                if !p.facts.accounts.contains_key(&AccountId(a.id)) {
                    return false;
                }
                let row = p.account(AccountId(a.id));
                rights.iter().any(|r| p.grants(row, me, r))
            }
            MigContext::Group(g) => {
                let Some(row) = p.facts.group_facts.groups.get(&g.id) else {
                    return false;
                };
                rights.iter().any(|r| p.grants(row, me, r))
            }
            MigContext::User(u) => {
                let Some(row) = p.facts.users.get(&UserId(u.id)) else {
                    return false;
                };
                rights.iter().any(|r| p.grants(row, me, r))
            }
        }
    }

    pub fn grants(&self, p: &Policy, me: Option<UserId>, right: &str) -> bool {
        self.grants_any(p, me, &[right])
    }
}

pub(crate) async fn load_context(
    call: &Call,
    kind: &str,
    raw_id: &str,
) -> Result<Option<MigContext>, Fallback> {
    let pool = call.ctx.app.db.default_pool();
    let me = call.ctx.login.as_ref().map(|l| l.user.id);
    match kind {
        "Course" => Ok(resolve_course(call, raw_id)
            .await?
            .filter(|c| c.workflow_state != "deleted")
            .map(MigContext::Course)),
        "Account" => {
            let Some(id) = crate::api::find::account_id(&call.ctx, strip_json(raw_id)).await? else {
                return Ok(None);
            };
            Ok(db::account_by_id(pool, id)
                .await?
                .filter(|a| a.workflow_state != "deleted")
                .map(MigContext::Account))
        }
        "Group" => {
            let Some(id) = crate::api::find::group_id(&call.ctx, strip_json(raw_id)).await? else {
                return Ok(None);
            };
            Ok(db::group_by_id(pool, id)
                .await?
                .filter(|g| g.workflow_state != "deleted")
                .map(MigContext::Group))
        }
        "User" => {
            let root = call.ctx.domain_root_account.id;
            let Some(id) = crate::api::find::user_id(pool, root, me, strip_json(raw_id)).await? else {
                return Ok(None);
            };
            Ok(db::user_by_id(pool, id)
                .await?
                .filter(|u| u.workflow_state != "deleted")
                .map(MigContext::User))
        }
        _ => Ok(None),
    }
}

// ---------------------------------------------------------------------------
// MD5 + CC::CCHelper.create_key + ContentMigration.process_copy_params
// ---------------------------------------------------------------------------

/// Pure-Rust RFC 1321 MD5 hex digest (no extra crate dependencies).
pub(crate) fn md5_hex(data: &[u8]) -> String {
    const S: [u32; 64] = [
        7, 12, 17, 22, 7, 12, 17, 22, 7, 12, 17, 22, 7, 12, 17, 22, 5, 9, 14, 20, 5, 9, 14, 20, 5,
        9, 14, 20, 5, 9, 14, 20, 4, 11, 16, 23, 4, 11, 16, 23, 4, 11, 16, 23, 4, 11, 16, 23, 6, 10,
        15, 21, 6, 10, 15, 21, 6, 10, 15, 21, 6, 10, 15, 21,
    ];
    const K: [u32; 64] = [
        0xd76aa478, 0xe8c7b756, 0x242070db, 0xc1bdceee, 0xf57c0faf, 0x4787c62a, 0xa8304613,
        0xfd469501, 0x698098d8, 0x8b44f7af, 0xffff5bb1, 0x895cd7be, 0x6b901122, 0xfd987193,
        0xa679438e, 0x49b40821, 0xf61e2562, 0xc040b340, 0x265e5a51, 0xe9b6c7aa, 0xd62f105d,
        0x02441453, 0xd8a1e681, 0xe7d3fbc8, 0x21e1cde6, 0xc33707d6, 0xf4d50d87, 0x455a14ed,
        0xa9e3e905, 0xfcefa3f8, 0x676f02d9, 0x8d2a4c8a, 0xfffa3942, 0x8771f681, 0x6d9d6122,
        0xfde5380c, 0xa4beea44, 0x4bdecfa9, 0xf6bb4b60, 0xbebfbc70, 0x289b7ec6, 0xeaa127fa,
        0xd4ef3085, 0x04881d05, 0xd9d4d039, 0xe6db99e5, 0x1fa27cf8, 0xc4ac5665, 0xf4292244,
        0x432aff97, 0xab9423a7, 0xfc93a039, 0x655b59c3, 0x8f0ccc92, 0xffeff47d, 0x85845dd1,
        0x6fa87e4f, 0xfe2ce6e0, 0xa3014314, 0x4e0811a1, 0xf7537e82, 0xbd3af235, 0x2ad7d2bb,
        0xeb86d391,
    ];
    let mut a0: u32 = 0x67452301;
    let mut b0: u32 = 0xefcdab89;
    let mut c0: u32 = 0x98badcfe;
    let mut d0: u32 = 0x10325476;

    let bit_len = (data.len() as u64).wrapping_mul(8);
    let mut msg = Vec::with_capacity(data.len() + 72);
    msg.extend_from_slice(data);
    msg.push(0x80);
    while (msg.len() % 64) != 56 {
        msg.push(0);
    }
    msg.extend_from_slice(&bit_len.to_le_bytes());

    for chunk in msg.chunks_exact(64) {
        let mut m = [0u32; 16];
        for i in 0..16 {
            m[i] = u32::from_le_bytes([
                chunk[4 * i],
                chunk[4 * i + 1],
                chunk[4 * i + 2],
                chunk[4 * i + 3],
            ]);
        }
        let (mut a, mut b, mut c, mut d) = (a0, b0, c0, d0);
        for i in 0..64 {
            let (f, g) = match i {
                0..=15 => ((b & c) | ((!b) & d), i),
                16..=31 => ((d & b) | ((!d) & c), (5 * i + 1) % 16),
                32..=47 => (b ^ c ^ d, (3 * i + 5) % 16),
                _ => (c ^ (b | (!d)), (7 * i) % 16),
            };
            let temp = d;
            d = c;
            c = b;
            b = b.wrapping_add(
                a.wrapping_add(f)
                    .wrapping_add(K[i])
                    .wrapping_add(m[g])
                    .rotate_left(S[i]),
            );
            a = temp;
        }
        a0 = a0.wrapping_add(a);
        b0 = b0.wrapping_add(b);
        c0 = c0.wrapping_add(c);
        d0 = d0.wrapping_add(d);
    }

    let mut out = String::with_capacity(32);
    for word in [a0, b0, c0, d0] {
        for byte in word.to_le_bytes() {
            use std::fmt::Write;
            let _ = write!(&mut out, "{byte:02x}");
        }
    }
    out
}

/// `CC::CCHelper.create_key(object, prepend = "", global: false)` on single-shard default shard.
/// Note: on single-shard (`default_shard_id == 0`), `Shard.global_id_for(id)` equals `id`.
pub(crate) fn cc_create_key(asset_string: &str, prepend: &str, global: bool) -> String {
    let prefix = if global { 'g' } else { 'i' };
    let input = format!("{prepend}{asset_string}");
    format!("{prefix}{}", md5_hex(input.as_bytes()))
}

pub(crate) fn generate_uuid() -> String {
    let mut b = [0u8; 16];
    getrandom::fill(&mut b).expect("OS randomness");
    b[6] = (b[6] & 0x0f) | 0x40;
    b[8] = (b[8] & 0x3f) | 0x80;
    format!(
        "{:02x}{:02x}{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}{:02x}{:02x}{:02x}{:02x}",
        b[0], b[1], b[2], b[3], b[4], b[5], b[6], b[7],
        b[8], b[9], b[10], b[11], b[12], b[13], b[14], b[15]
    )
}

pub(crate) fn collection_name(key: &str) -> String {
    match key {
        "modules" => "context_modules".into(),
        "module_items" => "content_tags".into(),
        "pages" => "wiki_pages".into(),
        "files" => "attachments".into(),
        other => other.to_string(),
    }
}

pub(crate) fn asset_string_prefix(key: &str) -> String {
    match key {
        "quizzes" => "quizzes:quiz".into(),
        "announcements" => "discussion_topic".into(),
        "context_modules" => "context_module".into(),
        "content_tags" => "content_tag".into(),
        "wiki_pages" => "wiki_page".into(),
        "attachments" => "attachment".into(),
        "assignments" => "assignment".into(),
        "assignment_groups" => "assignment_group".into(),
        "discussion_topics" => "discussion_topic".into(),
        "calendar_events" => "calendar_event".into(),
        "folders" => "folder".into(),
        "rubrics" => "rubric".into(),
        "learning_outcomes" => "learning_outcome".into(),
        "learning_outcome_groups" => "learning_outcome_group".into(),
        "context_external_tools" => "context_external_tool".into(),
        "assessment_question_banks" => "assessment_question_bank".into(),
        "groups" => "group".into(),
        other => other.strip_suffix('s').unwrap_or(other).to_string(),
    }
}

/// `ContentMigration.process_copy_params(hash, for_content_export:, return_asset_strings:, global_identifiers:)`.
pub(crate) fn process_copy_params(
    map: &indexmap::IndexMap<String, Param>,
    for_content_export: bool,
    return_asset_strings: bool,
    global_identifiers: bool,
) -> Vec<(RubyValue, RubyValue)> {
    let mut out = Vec::new();
    for (raw_key, val) in map {
        let key = collection_name(raw_key);
        let mapped_val = match val {
            Param::Hash(sub) => {
                let mut sub_entries = Vec::new();
                for (sk, sv) in sub {
                    let new_sk = if for_content_export {
                        if return_asset_strings {
                            sk.clone()
                        } else {
                            cc_create_key(sk, "", global_identifiers)
                        }
                    } else if let Some(stripped) = sk.strip_prefix("id_") {
                        stripped.to_string()
                    } else {
                        sk.clone()
                    };
                    sub_entries.push((RubyValue::Str(new_sk), param_to_ruby_value(sv)));
                }
                // `export.selected_content =` stores it in the HWIA `settings`,
                // which converts nested hashes
                if for_content_export {
                    RubyValue::HashWithIndifferentAccess(sub_entries)
                } else {
                    RubyValue::Hash(sub_entries)
                }
            }
            Param::List(items) => {
                let mut sub_entries = Vec::new();
                if for_content_export {
                    let prefix = asset_string_prefix(&key);
                    for item in items {
                        if let Some(id_s) = param_as_str(item) {
                            let asset_str = format!("{prefix}_{id_s}");
                            let k = if return_asset_strings {
                                asset_str
                            } else {
                                cc_create_key(&asset_str, "", global_identifiers)
                            };
                            sub_entries.push((RubyValue::Str(k), RubyValue::Str("1".into())));
                        }
                    }
                } else {
                    for item in items {
                        if let Some(id_s) = param_as_str(item) {
                            sub_entries.push((RubyValue::Str(id_s), RubyValue::Str("1".into())));
                        }
                    }
                }
                if for_content_export {
                    RubyValue::HashWithIndifferentAccess(sub_entries)
                } else {
                    RubyValue::Hash(sub_entries)
                }
            }
            other => param_to_ruby_value(other),
        };
        out.push((RubyValue::Str(key), mapped_val));
    }
    out
}

pub(crate) fn param_to_ruby_value(p: &Param) -> RubyValue {
    match p {
        Param::Str(s) | Param::Num(s) => RubyValue::Str(s.clone()),
        Param::Bool(b) => RubyValue::Bool(*b),
        Param::Null => RubyValue::Nil,
        Param::List(items) => RubyValue::Array(items.iter().map(param_to_ruby_value).collect()),
        Param::Hash(map) => RubyValue::Hash(
            map.iter()
                .map(|(k, v)| (RubyValue::Str(k.clone()), param_to_ruby_value(v)))
                .collect(),
        ),
    }
}

// ---------------------------------------------------------------------------
// YAML helpers (decoding/encoding migration_settings, settings, restrictions)
// ---------------------------------------------------------------------------

pub(crate) fn parse_yaml_doc(raw: Option<&str>) -> Option<YVal> {
    let s = raw?.trim();
    if s.is_empty() {
        return None;
    }
    yaml::decode(s).ok()
}

pub(crate) fn yaml_to_json(v: &YVal) -> Value {
    match v {
        YVal::Nil => Value::Null,
        YVal::Bool(b) => Value::Bool(*b),
        YVal::Int(n) => Value::Number((*n).into()),
        YVal::Float(f) => serde_json::Number::from_f64(*f)
            .map(Value::Number)
            .unwrap_or(Value::Null),
        YVal::BigDecimal(s) => yaml::parse_bigdecimal(s)
            .ok()
            .and_then(serde_json::Number::from_f64)
            .map(Value::Number)
            .unwrap_or_else(|| Value::String(s.clone())),
        YVal::Str(s) | YVal::Symbol(s) => Value::String(s.clone()),
        YVal::Binary(b) => Value::String(String::from_utf8_lossy(b).into_owned()),
        YVal::Date(d) => Value::String(format!("{:04}-{:02}-{:02}", d.year, d.month, d.day)),
        YVal::Time(t) | YVal::DateTime(t) => Value::String(format!(
            "{:04}-{:02}-{:02}T{:02}:{:02}:{:02}Z",
            t.year, t.month, t.day, t.hour, t.min, t.sec
        )),
        YVal::Array(items) => Value::Array(items.iter().map(yaml_to_json).collect()),
        YVal::Hash(entries) | YVal::HashWithIndifferentAccess(entries) => {
            let mut m = Map::new();
            for (k, val) in entries {
                let ks = match k {
                    YVal::Str(s) | YVal::Symbol(s) => s.clone(),
                    YVal::Int(n) => n.to_string(),
                    other => format!("{other:?}"),
                };
                m.insert(ks, yaml_to_json(val));
            }
            Value::Object(m)
        }
        YVal::Object { ivars, .. } => {
            let mut m = Map::new();
            for (k, val) in ivars {
                let ks = match k {
                    YVal::Str(s) | YVal::Symbol(s) => s.clone(),
                    other => format!("{other:?}"),
                };
                m.insert(ks, yaml_to_json(val));
            }
            Value::Object(m)
        }
    }
}

pub(crate) fn yval_to_ruby(v: &YVal) -> RubyValue {
    match v {
        YVal::Nil => RubyValue::Nil,
        YVal::Bool(b) => RubyValue::Bool(*b),
        YVal::Int(n) => RubyValue::Int(*n),
        YVal::Float(f) => RubyValue::Float(*f),
        YVal::BigDecimal(s) => RubyValue::Str(s.clone()),
        YVal::Str(s) => RubyValue::Str(s.clone()),
        YVal::Binary(b) => RubyValue::Str(String::from_utf8_lossy(b).into_owned()),
        YVal::Symbol(s) => RubyValue::Symbol(s.clone()),
        YVal::Date(d) => RubyValue::Str(format!("{:04}-{:02}-{:02}", d.year, d.month, d.day)),
        YVal::Time(t) | YVal::DateTime(t) => RubyValue::Time(*t),
        YVal::Array(a) => RubyValue::Array(a.iter().map(yval_to_ruby).collect()),
        YVal::Hash(entries) => RubyValue::Hash(entries.iter().map(|(k, v)| (yval_to_ruby(k), yval_to_ruby(v))).collect()),
        // a stored HWIA (`settings[:k] = {...}` converts nested hashes) stays one
        YVal::HashWithIndifferentAccess(entries) => RubyValue::HashWithIndifferentAccess(
            entries.iter().map(|(k, v)| (yval_to_ruby(k), yval_to_ruby(v))).collect(),
        ),
        YVal::Object { class, ivars } => RubyValue::Object {
            class: class.clone(),
            ivars: ivars
                .iter()
                .map(|(k, v)| (yval_to_ruby(k), yval_to_ruby(v)))
                .collect(),
        },
    }
}

pub(crate) fn hash_set_str(entries: &mut Vec<(RubyValue, RubyValue)>, key: &str, val: RubyValue) {
    for (k, v) in entries.iter_mut() {
        let matches = matches!(k, RubyValue::Str(s) | RubyValue::Symbol(s) if s == key);
        if matches {
            *v = val;
            return;
        }
    }
    entries.push((RubyValue::Str(key.into()), val));
}

pub(crate) fn hash_set_sym(entries: &mut Vec<(RubyValue, RubyValue)>, key: &str, val: RubyValue) {
    for (k, v) in entries.iter_mut() {
        let matches = matches!(k, RubyValue::Str(s) | RubyValue::Symbol(s) if s == key);
        if matches {
            *v = val;
            return;
        }
    }
    entries.push((RubyValue::Symbol(key.into()), val));
}

pub(crate) fn hash_get<'a>(entries: &'a [(RubyValue, RubyValue)], key: &str) -> Option<&'a RubyValue> {
    entries.iter().find_map(|(k, v)| match k {
        RubyValue::Str(s) | RubyValue::Symbol(s) if s == key => Some(v),
        _ => None,
    })
}

pub(crate) fn hash_remove(entries: &mut Vec<(RubyValue, RubyValue)>, key: &str) {
    entries.retain(|(k, _)| !matches!(k, RubyValue::Str(s) | RubyValue::Symbol(s) if s == key));
}

pub(crate) fn encode_hwia(entries: Vec<(RubyValue, RubyValue)>) -> String {
    // ActiveSupport::HashWithIndifferentAccess YAML with string keys.
    let stringified: Vec<(RubyValue, RubyValue)> = entries
        .into_iter()
        .map(|(k, v)| {
            let k2 = match k {
                RubyValue::Symbol(s) => RubyValue::Str(s),
                other => other,
            };
            (k2, v)
        })
        .collect();
    // Use RubyValue::Hash (ActiveRecord `serialize :migration_settings` reads Hash and converts via `with_indifferent_access` / HWIA).
    // Wait: Rails `migration_settings` accessor returns `self["migration_settings"] ||= {}.with_indifferent_access`, and YAML dumps it as `!ruby/hash:ActiveSupport::HashWithIndifferentAccess`.
    // Using `yaml::encode` on `YVal::HashWithIndifferentAccess` emits the exact `!ruby/hash:ActiveSupport::HashWithIndifferentAccess` header!
    let y_entries: Vec<(YVal, YVal)> = stringified
        .iter()
        .map(|(k, v)| (ruby_to_yval(k), ruby_to_yval(v)))
        .collect();
    yaml::encode(&YVal::HashWithIndifferentAccess(y_entries))
}

pub(crate) fn encode_sym_hash(entries: Vec<(RubyValue, RubyValue)>) -> String {
    yaml::encode_ruby(&RubyValue::Hash(entries))
}

pub(crate) fn ruby_to_yval(v: &RubyValue) -> YVal {
    match v {
        RubyValue::Nil => YVal::Nil,
        RubyValue::Bool(b) => YVal::Bool(*b),
        RubyValue::Int(n) => YVal::Int(*n),
        RubyValue::Float(f) => YVal::Float(*f),
        RubyValue::Str(s) => YVal::Str(s.clone()),
        RubyValue::Symbol(s) => YVal::Symbol(s.clone()),
        RubyValue::Time(t) => YVal::Time(*t),
        RubyValue::Array(a) => YVal::Array(a.iter().map(ruby_to_yval).collect()),
        RubyValue::Hash(entries) => YVal::Hash(
            entries
                .iter()
                .map(|(k, v)| (ruby_to_yval(k), ruby_to_yval(v)))
                .collect(),
        ),
        RubyValue::HashWithIndifferentAccess(entries) => YVal::HashWithIndifferentAccess(
            entries
                .iter()
                .map(|(k, v)| (ruby_to_yval(k), ruby_to_yval(v)))
                .collect(),
        ),
        RubyValue::Object { class, ivars } => YVal::Object {
            class: class.clone(),
            ivars: ivars
                .iter()
                .map(|(k, v)| (ruby_to_yval(k), ruby_to_yval(v)))
                .collect(),
        },
        _ => YVal::Nil,
    }
}

pub(crate) fn yval_truthy(v: Option<&YVal>) -> bool {
    match v {
        Some(YVal::Bool(b)) => *b,
        Some(YVal::Str(s)) | Some(YVal::Symbol(s)) => value_to_boolean(Some(s)),
        Some(YVal::Int(n)) => *n != 0,
        _ => false,
    }
}

pub(crate) fn ruby_truthy(v: Option<&RubyValue>) -> bool {
    match v {
        Some(RubyValue::Bool(b)) => *b,
        Some(RubyValue::Str(s)) | Some(RubyValue::Symbol(s)) => value_to_boolean(Some(s)),
        Some(RubyValue::Int(n)) => *n != 0,
        _ => false,
    }
}

pub(crate) fn yaml_hash_entries(raw: Option<&str>) -> Vec<(RubyValue, RubyValue)> {
    match parse_yaml_doc(raw) {
        Some(YVal::Hash(entries)) | Some(YVal::HashWithIndifferentAccess(entries)) => entries
            .iter()
            .map(|(k, v)| (yval_to_ruby(k), yval_to_ruby(v)))
            .collect(),
        _ => Vec::new(),
    }
}

// ---------------------------------------------------------------------------
// Migration Plugins Registry (matches default_plugins.rb + in-repo engines)
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, Debug)]
pub(crate) struct MigrationPluginDef {
    pub id: &'static str,
    pub name: &'static str,
    pub display_name: Option<&'static str>,
    pub select_text: &'static str,
    pub worker_class: &'static str,
    pub requires_file_upload: bool,
    pub skip_conversion_step: bool,
    pub no_selective_import: bool,
    pub required_settings: &'static [&'static str],
    pub valid_contexts: &'static [&'static str],
    pub hidden: bool,
}

/// Exact order returned by `ContentMigration.migration_plugins(exclude_hidden: true)` in Rails.
pub(crate) const MIGRATION_PLUGINS: &[MigrationPluginDef] = &[
    MigrationPluginDef {
        id: "zip_file_importer",
        name: ".zip file",
        display_name: Some("File Import"),
        select_text: "Unzip .zip file into folder",
        worker_class: "Canvas::Migration::Worker::ZipFileWorker",
        requires_file_upload: true,
        skip_conversion_step: false,
        no_selective_import: true,
        required_settings: &["source_folder_id"],
        valid_contexts: &["Course", "Group", "User"],
        hidden: false,
    },
    MigrationPluginDef {
        id: "canvas_cartridge_importer",
        name: "Canvas Cartridge Importer",
        display_name: Some("Canvas Common Cartridge"),
        select_text: "Canvas Course Export Package",
        worker_class: "CC::Importer::CCWorker",
        requires_file_upload: true,
        skip_conversion_step: false,
        no_selective_import: false,
        required_settings: &[],
        valid_contexts: &["Account", "Course"],
        hidden: false,
    },
    MigrationPluginDef {
        id: "common_cartridge_importer",
        name: "Common Cartridge Importer",
        display_name: Some("Common Cartridge"),
        select_text: "Common Cartridge 1.x Package",
        worker_class: "CC::Importer::CCWorker",
        requires_file_upload: true,
        skip_conversion_step: false,
        no_selective_import: false,
        required_settings: &[],
        valid_contexts: &["Account", "Course"],
        hidden: false,
    },
    MigrationPluginDef {
        id: "course_copy_importer",
        name: "Copy Canvas Course",
        display_name: Some("Course Copy"),
        select_text: "Copy a Canvas Course",
        worker_class: "Canvas::Migration::Worker::CourseCopyWorker",
        requires_file_upload: false,
        skip_conversion_step: true,
        no_selective_import: false,
        required_settings: &["source_course_id"],
        valid_contexts: &["Course"],
        hidden: false,
    },
    MigrationPluginDef {
        id: "moodle_converter",
        name: "Moodle Importer",
        display_name: None,
        select_text: "Moodle 1.9/2.x",
        worker_class: "CC::Importer::CCWorker",
        requires_file_upload: false,
        skip_conversion_step: false,
        no_selective_import: false,
        required_settings: &[],
        valid_contexts: &["Account", "Course"],
        hidden: false,
    },
    MigrationPluginDef {
        id: "qti_converter",
        name: "QTI Converter",
        display_name: Some("QTI"),
        select_text: "QTI .zip file",
        worker_class: "Canvas::Migration::Worker::QtiWorker",
        requires_file_upload: true,
        skip_conversion_step: false,
        no_selective_import: false,
        required_settings: &[],
        valid_contexts: &["Account", "Course"],
        hidden: false,
    },
    MigrationPluginDef {
        id: "academic_benchmark_importer",
        name: "Academic Benchmark Importer",
        display_name: None,
        select_text: "",
        worker_class: "CC::Importer::CCWorker",
        requires_file_upload: false,
        skip_conversion_step: false,
        no_selective_import: false,
        required_settings: &[],
        valid_contexts: &["Account"],
        hidden: true,
    },
];

pub(crate) fn find_migration_plugin(name: &str) -> Option<MigrationPluginDef> {
    if name.contains("context_external_tool") {
        return Some(MigrationPluginDef {
            id: "context_external_tool",
            name: "context_external_tool",
            display_name: None,
            select_text: "",
            worker_class: "CC::Importer::CCWorker",
            requires_file_upload: true,
            skip_conversion_step: false,
            no_selective_import: false,
            required_settings: &[],
            valid_contexts: &["Course"],
            hidden: true,
        });
    }
    MIGRATION_PLUGINS.iter().copied().find(|p| p.id == name)
}

pub(crate) fn plugin_title(migration_type: Option<&str>) -> Option<&'static str> {
    let mt = migration_type?;
    let p = MIGRATION_PLUGINS.iter().find(|p| p.id == mt)?;
    Some(p.display_name.unwrap_or(p.name))
}

// ---------------------------------------------------------------------------
// ContentMigration#queue_migration (Ruby delayed_job enqueue)
// ---------------------------------------------------------------------------

pub(crate) async fn queue_content_migration(
    call: &Call,
    cm: &mut ContentMigrationRow,
    plugin: MigrationPluginDef,
    root_account_settings: Option<&str>,
) -> Result<(), Fallback> {
    let pool = call.ctx.app.db.default_pool();
    queue_content_migration_at(pool, call.ctx.clock.now_naive(), cm, plugin, root_account_settings).await
}

/// [`queue_content_migration`] for a caller without an API [`Call`] (the
/// Respondus SOAP endpoint). `cm.migration_type` is the effective type
/// (`super || migration_settings["migration_type"]`).
pub(crate) async fn queue_content_migration_at(
    pool: &canvas_db::PgPool,
    now: chrono::NaiveDateTime,
    cm: &mut ContentMigrationRow,
    plugin: MigrationPluginDef,
    root_account_settings: Option<&str>,
) -> Result<(), Fallback> {
    queue_migration(pool, now, cm, Some(plugin), root_account_settings).await
}

/// `ContentMigration#queue_migration` for a migration whose type may have no
/// plugin (`Canvas::Plugin.find(migration_type)` is nil): that one fails
/// with `last_error`.
pub(crate) async fn queue_migration(
    pool: &canvas_db::PgPool,
    now: chrono::NaiveDateTime,
    cm: &mut ContentMigrationRow,
    plugin: Option<MigrationPluginDef>,
    root_account_settings: Option<&str>,
) -> Result<(), Fallback> {
    let ms = yaml_hash_entries(cm.migration_settings.as_deref());
    let plugin = plugin.map(|p| QueuePlugin {
        worker: Worker::Class(p.worker_class.to_string()),
        skip_conversion_step: p.skip_conversion_step,
    });
    // only a `Worker::Nil` raises
    let _ = queue_migration_core(pool, now, cm, ms, plugin, root_account_settings).await?;
    Ok(())
}

/// `plugin.settings["worker"]` resolved by `Canvas::Migration::Worker.const_get`.
pub(crate) enum Worker {
    Class(String),
    /// `NameError`: the migration fails with "doesn't have a worker".
    Unknown,
    /// `const_get(nil)`: a `TypeError` escapes `queue_migration`.
    Nil,
}

impl Worker {
    pub(crate) fn from_setting(name: Option<&str>) -> Worker {
        match name {
            None => Worker::Nil,
            // `Canvas::Migration::Worker::CCWorker` is an alias, so YAML
            // dumps the real class name.
            Some("CCWorker") => Worker::Class("CC::Importer::CCWorker".into()),
            Some(n @ ("CourseCopyWorker" | "ZipFileWorker" | "QtiWorker")) => {
                Worker::Class(format!("Canvas::Migration::Worker::{n}"))
            }
            Some(_) => Worker::Unknown,
        }
    }
}

pub(crate) struct QueuePlugin {
    pub worker: Worker,
    pub skip_conversion_step: bool,
}

/// `ContentMigration#queue_migration` for a migration whose plugin settings
/// come from its `PluginSetting` (AcademicBenchmark), with the settings it
/// was saved with. `Ok(Err(message))` is the `TypeError` a nil worker raises.
pub(crate) async fn queue_migration_with_settings(
    pool: &canvas_db::PgPool,
    now: chrono::NaiveDateTime,
    cm: &mut ContentMigrationRow,
    ms: Vec<(RubyValue, RubyValue)>,
    worker: Option<&str>,
    root_account_settings: Option<&str>,
) -> Result<Result<(), String>, Fallback> {
    let plugin = QueuePlugin { worker: Worker::from_setting(worker), skip_conversion_step: false };
    queue_migration_core(pool, now, cm, ms, Some(plugin), root_account_settings).await
}

/// `migration_settings` as Rails saves them; a `!ruby/class` value needs the
/// Ruby value encoder.
fn encode_settings(ms: Vec<(RubyValue, RubyValue)>) -> String {
    if ms.iter().any(|(_, v)| matches!(v, RubyValue::Class(_))) {
        let entries = ms
            .into_iter()
            .map(|(k, v)| (if let RubyValue::Symbol(s) = k { RubyValue::Str(s) } else { k }, v))
            .collect();
        return canvas_core::yaml::encode_ruby(&RubyValue::HashWithIndifferentAccess(entries));
    }
    encode_hwia(ms)
}

async fn queue_migration_core(
    pool: &canvas_db::PgPool,
    now: chrono::NaiveDateTime,
    cm: &mut ContentMigrationRow,
    mut ms: Vec<(RubyValue, RubyValue)>,
    plugin: Option<QueuePlugin>,
    root_account_settings: Option<&str>,
) -> Result<Result<(), String>, Fallback> {
    let default_shard = canvas_db::default_shard_id(pool).await?;
    let shard_id = shard_id_from_default(default_shard);

    let skip_job_progress = ruby_truthy(hash_get(&ms, "skip_job_progress"));

    let mut progress_row = None;
    if !skip_job_progress {
        cm.progress = Some(0.0);
        progress_row = Some(
            db::reset_or_create_progress(
                pool,
                "ContentMigration",
                cm.id,
                "content_migration",
                cm.user_id,
                "queued",
                now,
            )
            .await?,
        );
    }

    let exp_hours: i64 = db::setting_value(pool, "content_migration_job_expiration_hours")
        .await?
        .and_then(|s| s.parse().ok())
        .unwrap_or(48);
    let expires_at = now + TimeDelta::hours(exp_hours);

    // Check `blocked_by_current_migration?`
    let mtype = cm.migration_type.as_deref().unwrap_or("");
    if mtype != "zip_file_importer" {
        if let Some(ref ct) = cm.context_type {
            let block_hours: i64 = db::setting_value(pool, "content_migration_job_block_hours")
                .await?
                .and_then(|s| s.parse().ok())
                .unwrap_or(4);
            let cutoff = now - TimeDelta::hours(block_hours);
            if db::has_blocking_migration(pool, ct, cm.context_id, cm.id, cutoff).await? {
                cm.workflow_state = "queued".into();
                let ms_yaml = encode_settings(ms);
                *cm = db::update_content_migration(
                    pool,
                    cm.id,
                    &cm.workflow_state,
                    Some(&ms_yaml),
                    cm.started_at,
                    cm.finished_at,
                    cm.source_course_id,
                    cm.attachment_id,
                    cm.progress,
                    now,
                )
                .await?;
                let delay_mins: i64 =
                    db::setting_value(pool, "content_migration_requeue_delay_minutes")
                        .await?
                        .and_then(|s| s.parse().ok())
                        .unwrap_or(60);
                let run_at = now + TimeDelta::minutes(delay_mins);
                let job = RubyJob::PerformableMethod(
                    PerformableMethod::on_record("ContentMigration", cm.id, "queue_migration")
                        .arg(RubyValue::Nil)
                        .kwarg("retry_count", RubyValue::Int(1))
                        .kwarg("expires_at", ruby_jobs::naive_utc_to_time_with_zone(expires_at))
                        // `delay` inside the migration's own method
                        .sender(ruby_jobs::Sender::SelfObject),
                );
                let opts = RubyOptions {
                    priority: priority::NORMAL,
                    run_at: Some(run_at),
                    shard_id,
                    ..RubyOptions::default()
                };
                let mut conn = pool.acquire().await?;
                let enq = ruby_jobs::enqueue(&mut conn, &job, &opts, now)
                    .await
                    .map_err(Fallback::after_write)?;
                if let (Some(p), Some(jid)) = (progress_row, enq.id()) {
                    db::set_progress_delayed_job_id(pool, p.id, jid, now).await?;
                }
                return Ok(Ok(()));
            }
        }
    }

    // Clear previous issues
    db::delete_migration_issues(pool, cm.id).await?;

    // `set_default_settings`
    if let Some(YVal::Hash(acc_entries)) | Some(YVal::HashWithIndifferentAccess(acc_entries)) =
        parse_yaml_doc(root_account_settings)
    {
        for (k, v) in &acc_entries {
            if matches!(k, YVal::Str(s) | YVal::Symbol(s) if s == "default_migration_settings") {
                if let YVal::Hash(def_entries) | YVal::HashWithIndifferentAccess(def_entries) = v {
                    let mut merged: Vec<(RubyValue, RubyValue)> = def_entries
                        .iter()
                        .map(|(dk, dv)| (yval_to_ruby(dk), yval_to_ruby(dv)))
                        .collect();
                    for (mk, mv) in ms {
                        let key_str = match &mk {
                            RubyValue::Str(s) | RubyValue::Symbol(s) => s.clone(),
                            _ => continue,
                        };
                        hash_set_str(&mut merged, &key_str, mv);
                    }
                    ms = merged;
                }
            }
        }
    }

    if hash_get(&ms, "overwrite_quizzes").is_none() {
        let default_ow = mtype == "course_copy_importer"
            || mtype == "master_course_import"
            || mtype == "canvas_cartridge_importer";
        hash_set_str(&mut ms, "overwrite_quizzes", RubyValue::Bool(default_ow));
    }
    if mtype == "common_cartridge_importer" && hash_get(&ms, "prefer_existing_tools").is_none() {
        hash_set_str(&mut ms, "prefer_existing_tools", RubyValue::Bool(true));
    }
    // `check_quiz_id_prepender` (Course and Account respond_to?(:assessment_questions))
    if matches!(cm.context_type.as_deref(), Some("Course") | Some("Account")) {
        let has_prepender = hash_get(&ms, "id_prepender")
            .is_some_and(|v| !matches!(v, RubyValue::Nil | RubyValue::Bool(false)));
        let ow_q = ruby_truthy(hash_get(&ms, "overwrite_questions"));
        let ow_qz = ruby_truthy(hash_get(&ms, "overwrite_quizzes"));
        if !has_prepender && (!ow_q || !ow_qz) {
            hash_set_str(&mut ms, "id_prepender", RubyValue::Int(cm.id));
        }
    }

    // Build queue_opts: strand or n_strand
    let strand = if let Some(RubyValue::Str(s)) = hash_get(&ms, "strand") {
        if !s.is_empty() {
            Strand::One(s.clone())
        } else {
            default_migration_n_strand(cm, &ms)
        }
    } else {
        default_migration_n_strand(cm, &ms)
    };

    let queue_opts = RubyOptions {
        priority: priority::LOW,
        max_attempts: 1,
        expires_at: Some(expires_at),
        strand,
        shard_id,
        ..RubyOptions::default()
    };

    let Some(plugin) = plugin else {
        let message = format!("No migration plugin of type {mtype} found.");
        hash_set_str(&mut ms, "last_error", RubyValue::Str(message));
        let ms_yaml = encode_settings(ms);
        cm.workflow_state = "failed".into();
        *cm = db::update_content_migration(
            pool,
            cm.id,
            &cm.workflow_state,
            Some(&ms_yaml),
            cm.started_at,
            cm.finished_at,
            cm.source_course_id,
            cm.attachment_id,
            cm.progress,
            now,
        )
        .await?;
        return Ok(Ok(()));
    };
    let ready_to_import = cm.workflow_state == "exported" && !plugin.skip_conversion_step;
    let worker_class = match (&plugin.worker, ready_to_import) {
        (_, true) => String::new(),
        (Worker::Class(c), false) => c.clone(),
        (Worker::Nil, false) => return Ok(Err("no implicit conversion of nil into String".into())),
        (Worker::Unknown, false) => {
            let message = format!("The migration plugin {mtype} doesn't have a worker.");
            hash_set_str(&mut ms, "last_error", RubyValue::Str(message));
            let ms_yaml = encode_settings(ms);
            cm.workflow_state = "failed".into();
            if cm.finished_at.is_none() {
                cm.finished_at = Some(now);
            }
            *cm = db::update_content_migration(
                pool,
                cm.id,
                &cm.workflow_state,
                Some(&ms_yaml),
                cm.started_at,
                cm.finished_at,
                cm.source_course_id,
                cm.attachment_id,
                cm.progress,
                now,
            )
            .await?;
            return Ok(Ok(()));
        }
    };
    let ms_yaml = encode_settings(ms);

    if ready_to_import {
        cm.workflow_state = "importing".into();
        if cm.started_at.is_none() {
            cm.started_at = Some(now);
        }
        *cm = db::update_content_migration(
            pool,
            cm.id,
            &cm.workflow_state,
            Some(&ms_yaml),
            cm.started_at,
            cm.finished_at,
            cm.source_course_id,
            cm.attachment_id,
            cm.progress,
            now,
        )
        .await?;
        let job = RubyJob::PerformableMethod(
            PerformableMethod::on_record("ContentMigration", cm.id, "import_content")
                .permanent_fail_cb("fail_with_error!"),
        );
        let mut conn = pool.acquire().await?;
        ruby_jobs::enqueue(&mut conn, &job, &queue_opts, now)
            .await
            .map_err(Fallback::after_write)?;
    } else {
        cm.workflow_state = "exporting".into();
        if cm.started_at.is_none() {
            cm.started_at = Some(now);
        }
        *cm = db::update_content_migration(
            pool,
            cm.id,
            &cm.workflow_state,
            Some(&ms_yaml),
            cm.started_at,
            cm.finished_at,
            cm.source_course_id,
            cm.attachment_id,
            cm.progress,
            now,
        )
        .await?;
        let job = RubyJob::MigrationWorker {
            class: worker_class,
            migration_id: cm.id,
        };
        let mut conn = pool.acquire().await?;
        ruby_jobs::enqueue(&mut conn, &job, &queue_opts, now)
            .await
            .map_err(Fallback::after_write)?;
    }

    Ok(Ok(()))
}

fn default_migration_n_strand(
    cm: &ContentMigrationRow,
    ms: &[(RubyValue, RubyValue)],
) -> Strand {
    let acct_ident = match cm.root_account_id {
        Some(id) => id.to_string(),
        None => "global".into(),
    };
    let initiated = if cm.migration_type.as_deref() == Some("master_course_import") {
        "master_course".to_string()
    } else {
        match hash_get(ms, "initiated_source") {
            Some(RubyValue::Str(s)) | Some(RubyValue::Symbol(s)) => s.clone(),
            _ => "manual".into(),
        }
    };
    Strand::N(
        "migrations:import_content".into(),
        Some(format!("{initiated}_{acct_ident}")),
    )
}

pub(crate) fn uniq_i64(ids: impl IntoIterator<Item = i64>) -> Vec<i64> {
    ids.into_iter()
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect()
}
