//! `Api#api_user_content`: the shared port of `UserContent::HtmlRewriter`,
//! `UserContent::FilesHandler` and `Api::Html::Content#rewrite_outgoing`.
//!
//! The HTML work is pure and lives in `canvas_a11y::user_content`; this module
//! resolves the file links it finds against the database and the viewer's
//! permissions. Anything it can't reproduce returns a named [`Fallback`].

use std::collections::{BTreeMap, HashMap, HashSet};

use canvas_a11y::user_content::{
    FileUrlMatch, finish_api_user_content_full, prepare_api_user_content_with_media, substitute_file_urls_html,
};
use canvas_db::user_content_store::{self as store, FileRow};
use canvas_flags::{Env, Target};
use canvas_policy::Policy;
use canvas_policy::files_facts::{FilesScope, load_files};
use canvas_policy::ids::{AccountId, CourseId, UserId};

use crate::api::{Call, Fallback};
use crate::policy_flags::PolicyFlags;

/// What `api_user_content(html, context, user, ..., location:)` is called with.
pub struct Content<'a> {
    /// `context.class.name` (`Course`, `Group`, `User`, `Account`, ...).
    pub ctx_type: &'a str,
    pub ctx_id: i64,
    /// Where `/media_download` links point for media comments, when the caller supports them.
    pub media_ctx: Option<(&'a str, i64)>,
    /// `location:` (an asset string such as `assignment_12`).
    pub location: Option<&'a str>,
    pub viewer: Option<i64>,
    pub is_public: bool,
}

/// The request `api_user_content` runs in.
pub struct Req<'a> {
    pub ctx: &'a crate::ctx::Ctx,
    /// `request.protocol + request.host_with_port`.
    pub origin: &'a str,
    /// `params[:no_verifiers]` is present.
    pub no_verifiers: bool,
}

impl<'a> From<&'a Call> for Req<'a> {
    fn from(call: &'a Call) -> Self {
        Req {
            ctx: &call.ctx,
            origin: &call.origin,
            no_verifiers: call.params.get("no_verifiers").is_some(),
        }
    }
}

/// `api_user_content(html, ...)` for an API call. Blank HTML comes back unchanged.
pub async fn rewrite(call: &Call, html: &str, c: &Content<'_>) -> Result<String, Fallback> {
    rewrite_in(&Req::from(call), html, c).await
}

/// `api_user_content(html, ...)` for any request.
pub async fn rewrite_in(req: &Req<'_>, html: &str, c: &Content<'_>) -> Result<String, Fallback> {
    rewrite_mode(req, html, c, false).await
}

/// `ApplicationController#user_content(html, context:, user:, is_public:, location:)` for an
/// HTML page: the same file links as `api_user_content`, then `UserContent.escape` instead of
/// `rewrite_outgoing`. Content `escape` would change (object/embed, equation images) falls back.
pub async fn rewrite_html(req: &Req<'_>, html: &str, c: &Content<'_>) -> Result<String, Fallback> {
    if html.is_empty() {
        return Ok(String::new());
    }
    let lower = html.to_ascii_lowercase();
    if lower.contains("<object") || lower.contains("<embed") || lower.contains("equation_image") {
        return Err(Fallback("user_content escape"));
    }
    rewrite_mode(req, html, c, true).await
}

async fn rewrite_mode(req: &Req<'_>, html: &str, c: &Content<'_>, html_mode: bool) -> Result<String, Fallback> {
    let call = req;
    if html.chars().all(char::is_whitespace) {
        return Ok(html.to_string());
    }
    let lower = html.to_ascii_lowercase();
    if lower.contains("$canvas_")
        || lower.contains("$wiki_")
        || lower.contains("user_content")
        || lower.contains("data-mathml")
        || lower.contains("<script")
        || lower.contains("<style")
        || lower.contains("<svg")
        || lower.contains("<math")
    {
        return Err(Fallback("api_user_content HTML rewrite"));
    }

    let app = &call.ctx.app;
    let pool = app.db.default_pool();
    let domain_root_id = call.ctx.domain_root_account.id;
    let in_app = c.viewer.is_some()
        && call
            .ctx
            .login
            .as_ref()
            .is_some_and(|l| matches!(l.source, crate::auth::Source::Session));

    let site_admin = crate::site_admin::id(&call.ctx).await?;
    // Outside the app, `rewrite_outgoing` adds the brand's mobile CSS/JS
    let mobile = if html_mode { None } else { mobile_overrides(call, c, site_admin).await? };
    let fenv = Env {
        pool,
        registry: &app.flags,
        site_admin_id: Some(site_admin),
        domain_root_account_id: Some(domain_root_id),
        local: app.test_mode,
    };
    let root_target = Target::account(&fenv, domain_root_id).await?;
    // `add_youtube_banner_if_needed` only runs for `native_app?`
    if !html_mode
        && call.ctx.native_app
        && (lower.contains("youtube") || lower.contains("youtu.be"))
        && fenv.feature_enabled(&root_target, "youtube_overlay").await?
    {
        return Err(Fallback("api_user_content youtube_overlay"));
    }

    let ctx_table = match c.ctx_type {
        "Course" => "courses",
        "Group" => "groups",
        "User" => "users",
        "Account" => "accounts",
        "CourseSection" => "course_sections",
        "AppointmentGroup" => "appointment_groups",
        _ => return Err(Fallback("api_user_content unknown context")),
    };

    let (stage1, file_matches, media_refs) = prepare_api_user_content_with_media(html, ctx_table, c.ctx_id)
        .map_err(|_| Fallback("api_user_content HTML rewrite"))?;

    if html_mode && !media_refs.is_empty() {
        return Err(Fallback("user_content media comment"));
    }
    if !media_refs.is_empty() {
        if c.media_ctx.is_none() {
            return Err(Fallback("api_user_content media context"));
        }
        let mids: Vec<String> = media_refs.iter().map(|m| m.media_id.clone()).collect();
        if canvas_db::calendar_rows::any_media_tracks_for_media_ids(pool, &mids).await? {
            return Err(Fallback("api_user_content media tracks"));
        }
    }

    let mut replacements: HashMap<String, String> = HashMap::new();
    if !file_matches.is_empty() {
        let files = Files {
            call: req,
            c,
            fenv: &fenv,
            site_admin,
            in_app,
        };
        files.resolve(&root_target, &file_matches, &mut replacements).await?;
    }

    let site_target = Target::account(&fenv, site_admin).await?;
    let precise = fenv.feature_enabled(&site_target, "precise_link_replacements").await?;
    if html_mode {
        if precise {
            return Err(Fallback("user_content precise link replacements"));
        }
        return substitute_file_urls_html(&stage1, ctx_table, c.ctx_id, &replacements)
            .map_err(|_| Fallback("user_content HTML rewrite"));
    }
    let media_ctx = c.media_ctx.filter(|_| !media_refs.is_empty());
    // `Canvas::Security.hmac_sha1(snippet)` for `object`/`embed` snapshots.
    let key = call.ctx.app.encryption_keys.first().cloned();
    let signer = key.map(|k| move |snippet: &str| canvas_core::token::hashed(snippet, &k));
    let out = finish_api_user_content_full(
        &stage1,
        ctx_table,
        c.ctx_id,
        media_ctx,
        call.origin,
        &replacements,
        precise,
        signer.as_ref().map(|f| f as &dyn Fn(&str) -> String),
    )
    .map_err(|_| Fallback("api_user_content HTML rewrite"))?;
    Ok(match mobile {
        Some((css, js)) => add_overrides_to_html(&out, &css, &js),
        None => out,
    })
}

/// `include_mobile` (`!in_app?`) and `Context.get_account(context)`'s
/// `effective_brand_config.css_and_js_overrides`: the mobile CSS and JS
/// URLs, ancestors first, or `None` when nothing is added.
async fn mobile_overrides(req: &Req<'_>, c: &Content<'_>, site_admin: i64) -> Result<Option<(Vec<String>, Vec<String>)>, Fallback> {
    let in_app = match &req.ctx.login {
        Some(l) => matches!(l.source, crate::auth::Source::Session),
        // `session[:session_id]`, which isn't modeled
        None => false,
    };
    if in_app {
        return Ok(None);
    }
    let pool = req.ctx.app.db.default_pool();
    let account_id = canvas_db::discussions_store::brand_account_for_context(pool, c.ctx_type, c.ctx_id)
        .await?
        .unwrap_or(req.ctx.domain_root_account.id);
    let overrides = canvas_db::discussions_store::mobile_brand_overrides(pool, account_id, site_admin).await?.map_err(Fallback)?;
    let overrides = overrides.filter(|(css, js)| !css.is_empty() || !js.is_empty());
    if overrides.is_some() && req.ctx.login.is_none() {
        return Err(Fallback("api_user_content brand overrides"));
    }
    Ok(overrides)
}

/// `Api::Html::Content.add_overrides_to_html` on the rewritten fragment: a
/// `<link>` per CSS URL prepended, a `<script>` per JS URL appended, as
/// Nokogiri's HTML5 serializer writes them.
fn add_overrides_to_html(html: &str, css: &[String], js: &[String]) -> String {
    let attr = |u: &str| u.replace('&', "&amp;").replace('\u{a0}', "&nbsp;").replace('"', "&quot;");
    let mut out = String::new();
    for u in css {
        out.push_str(&format!("<link rel=\"stylesheet\" href=\"{}\">", attr(u)));
    }
    out.push_str(html);
    for u in js {
        out.push_str(&format!("<script src=\"{}\"></script>", attr(u)));
    }
    out
}

struct Files<'a> {
    call: &'a Req<'a>,
    c: &'a Content<'a>,
    fenv: &'a Env<'a>,
    site_admin: i64,
    in_app: bool,
}

impl Files<'_> {
    async fn resolve(
        &self,
        root_target: &Target,
        matches: &[FileUrlMatch],
        out: &mut HashMap<String, String>,
    ) -> Result<(), Fallback> {
        let c = self.c;
        let file_assoc = self.fenv.feature_enabled(root_target, "file_association_access").await?;
        let root_disable = self
            .fenv
            .feature_enabled(root_target, "disable_adding_uuid_verifier_in_api")
            .await?;
        let syllabus = match c.location {
            Some(l) if l.contains("course_syllabus_") => {
                self.fenv
                    .feature_enabled(root_target, "disable_file_verifiers_in_public_syllabus")
                    .await?
            }
            _ => false,
        };
        let location = if syllabus || file_assoc { c.location } else { None };
        let no_verifiers = root_disable || self.call.no_verifiers;

        let mut found: HashMap<String, Option<FileRow>> = HashMap::new();
        for m in matches {
            if found.contains_key(&m.raw_match) {
                continue;
            }
            if m.host.as_deref().is_some_and(|h| h != self.call.origin) {
                return Err(Fallback("api_user_content external file host"));
            }
            let f = self.current_attachment(m).await?;
            found.insert(m.raw_match.clone(), f);
        }

        let att_ids: Vec<i64> = {
            let mut v: Vec<i64> = found.values().flatten().map(|f| f.id).collect();
            v.sort_unstable();
            v.dedup();
            v
        };
        let accessible = self.accessible(&att_ids).await?;

        let mut root_flags: HashMap<i64, bool> = HashMap::new();
        root_flags.insert(self.call.ctx.domain_root_account.id, root_disable);
        for m in matches {
            if out.contains_key(&m.raw_match) {
                continue;
            }
            let Some(Some(att)) = found.get(&m.raw_match) else {
                // `processed_url` returns nil; `replacement` keeps the URL.
                out.insert(m.raw_match.clone(), m.raw_match.replace("&amp;", "&"));
                continue;
            };
            let can_access = att.file_state != "deleted" && accessible.contains(&att.id);
            if !can_access && c.viewer.is_some() && self.public_to_auth_users(att).await? {
                return Err(Fallback("api_user_content public_to_auth_users file"));
            }
            let att_disable = match att.root_account_id {
                Some(raid) => match root_flags.get(&raid) {
                    Some(&v) => v,
                    None => {
                        let t = Target::account(self.fenv, raid).await?;
                        let v = self
                            .fenv
                            .feature_enabled(&t, "disable_adding_uuid_verifier_in_api")
                            .await?;
                        root_flags.insert(raid, v);
                        v
                    }
                },
                None => root_disable,
            };
            let url = processed_url(m, att, can_access, location, no_verifiers, c.is_public, self.in_app, att_disable)?;
            out.insert(m.raw_match.clone(), url);
        }
        Ok(())
    }

    /// `replace_with_current_attachment`: the link's attachment, looked up in
    /// the link's context, following a deleted file to its replacement.
    async fn current_attachment(&self, m: &FileUrlMatch) -> Result<Option<FileRow>, Fallback> {
        let pool = self.call.ctx.app.db.default_pool();
        let link_ctx = match (m.context_type.as_deref(), m.context_id.as_deref()) {
            (Some(t), Some(id)) => {
                let class = match t {
                    "courses" => "Course",
                    "groups" => "Group",
                    "users" => "User",
                    _ => return Err(Fallback("api_user_content file link context")),
                };
                let id: i64 = id.parse().map_err(|_| Fallback("api_user_content file link context"))?;
                Some((class, id))
            }
            _ => None,
        };
        let Some(att) = store::find(pool, m.obj_id).await? else {
            return Ok(None);
        };
        let owner = match link_ctx {
            Some((class, id)) => {
                if !context_exists(pool, class, id).await? {
                    return Err(Fallback("api_user_content missing file link context"));
                }
                if att.context_type != class || att.context_id != id {
                    return Ok(None);
                }
                (class, id)
            }
            None => match att.context_type.as_str() {
                "Course" | "Group" | "User" => (
                    match att.context_type.as_str() {
                        "Course" => "Course",
                        "Group" => "Group",
                        _ => "User",
                    },
                    att.context_id,
                ),
                _ => return Err(Fallback("api_user_content file context")),
            },
        };
        if att.file_state != "deleted" {
            return Ok(Some(att));
        }
        // `find_attachment_possibly_replaced`.
        if let Some(rep) = att.replacement_attachment_id {
            if let Some(new_att) = store::find_live_in_context(pool, owner.0, owner.1, rep).await? {
                return Ok(Some(new_att));
            }
        }
        Ok(Some(self.find_by_path(owner, &att).await?.unwrap_or(att)))
    }

    /// `Folder.find_attachment_in_context_with_path(owner, att.full_display_path)`.
    async fn find_by_path(&self, owner: (&str, i64), att: &FileRow) -> Result<Option<FileRow>, Fallback> {
        let pool = self.call.ctx.app.db.default_pool();
        let Some(folder_id) = att.folder_id else {
            return Err(Fallback("api_user_content replaced file without folder"));
        };
        let Some(folder_path) = store::folder_full_name(pool, folder_id).await? else {
            return Err(Fallback("api_user_content replaced file without folder"));
        };
        let display = att.display_name.clone().unwrap_or_default();
        let full = format!("{folder_path}/{display}");
        // Ruby's `split("/")` drops trailing empty fields.
        let mut comps: Vec<&str> = full.split('/').collect();
        while comps.last() == Some(&"") {
            comps.pop();
        }
        if comps.len() < 2 || comps.iter().any(|s| s.contains('%')) {
            return Err(Fallback("api_user_content replaced file path"));
        }
        let (file_name, dirs) = comps.split_last().unwrap();
        let mut parent: Option<i64> = None;
        for dir in dirs {
            let ids = store::active_folders_named(pool, owner.0, owner.1, parent, dir).await?;
            match ids.as_slice() {
                [] => return Ok(None),
                [one] => parent = Some(*one),
                // Rails walks these in table order, which has no ORDER BY.
                _ => return Err(Fallback("api_user_content replaced file ambiguous folder")),
            }
        }
        let files = store::visible_files_in_folder(pool, parent.unwrap()).await?;
        let pick = |by_display: bool| -> Vec<&FileRow> {
            files
                .iter()
                .filter(|f| {
                    let n = if by_display { &f.display_name } else { &f.filename };
                    n.as_deref().is_some_and(|n| n == *file_name || n.eq_ignore_ascii_case(file_name))
                })
                .collect()
        };
        for by_display in [true, false] {
            let hits = pick(by_display);
            if files
                .iter()
                .any(|f| [&f.display_name, &f.filename].iter().any(|n| n.as_deref().is_some_and(|n| n.contains('%') || !n.is_ascii())))
            {
                return Err(Fallback("api_user_content replaced file name"));
            }
            match hits.as_slice() {
                [] => continue,
                [one] => return Ok(Some((*one).clone())),
                _ => return Err(Fallback("api_user_content replaced file ambiguous name")),
            }
        }
        Ok(None)
    }

    /// `user_can_view_attachment? || user_can_download_attachment?`, ignoring `deleted?`.
    async fn accessible(&self, att_ids: &[i64]) -> Result<HashSet<i64>, Fallback> {
        if att_ids.is_empty() {
            return Ok(HashSet::new());
        }
        let app = &self.call.ctx.app;
        let pool = app.db.default_pool();
        let c = self.c;
        let domain_root_id = self.call.ctx.domain_root_account.id;
        let mut scope = FilesScope {
            accounts: vec![AccountId(self.site_admin), AccountId(domain_root_id)],
            attachments: att_ids.to_vec(),
            ..FilesScope::default()
        };
        if let Some(v) = c.viewer {
            scope.users.push(UserId(v));
        }
        match c.ctx_type {
            "Course" => scope.courses.push(CourseId(c.ctx_id)),
            "Group" => scope.groups.push(c.ctx_id),
            "User" => scope.users.push(UserId(c.ctx_id)),
            "Account" => scope.accounts.push(AccountId(c.ctx_id)),
            _ => {}
        }
        let facts = load_files(pool, &scope).await?;
        let mut pflags = PolicyFlags::new(&app.flags);
        let now = self.call.ctx.clock.now_naive();
        let viewer = c.viewer.map(UserId);
        let rights = ["read_as_admin", "manage_files_add", "manage_files_edit", "manage_files_delete"];
        let allowed: Vec<i64> = pflags
            .settle(self.fenv, |features| {
                let p = Policy::new(&facts, features, now);
                let ctx_admin = match c.ctx_type {
                    "Course" => facts
                        .courses
                        .get(&CourseId(c.ctx_id))
                        .is_some_and(|x| rights.iter().any(|r| p.grants(x, viewer, r))),
                    "Group" => facts
                        .group_facts
                        .groups
                        .get(&c.ctx_id)
                        .is_some_and(|x| rights.iter().any(|r| p.grants(x, viewer, r))),
                    "Account" => facts
                        .accounts
                        .get(&AccountId(c.ctx_id))
                        .is_some_and(|x| rights.iter().any(|r| p.grants(x, viewer, r))),
                    "User" => c.viewer == Some(c.ctx_id),
                    _ => false,
                };
                att_ids
                    .iter()
                    .copied()
                    .filter(|aid| {
                        facts.files.attachments.get(aid).is_some_and(|af| {
                            ctx_admin
                                || p.grants(af, viewer, "download")
                                || (c.is_public && p.attachment_locked_for(af, viewer, true).is_none())
                        })
                    })
                    .collect()
            })
            .await
            .map_err(crate::api::raised::db_err)?;
        Ok(allowed.into_iter().collect())
    }

    async fn public_to_auth_users(&self, att: &FileRow) -> Result<bool, Fallback> {
        if att.context_type != "Course" {
            return Ok(false);
        }
        let pool = self.call.ctx.app.db.default_pool();
        Ok(store::course_public_to_auth_users(pool, att.context_id).await?)
    }
}

async fn context_exists(pool: &canvas_db::PgPool, class: &str, id: i64) -> Result<bool, Fallback> {
    Ok(store::context_exists(pool, class, id).await?)
}

/// URL-safe characters `Addressable::URI#query_values=` writes unchanged.
fn plain(s: &str) -> bool {
    s.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.' | b'_' | b'~'))
}

/// `FilesHandler#processed_url` for a link whose attachment was found.
#[allow(clippy::too_many_arguments)]
fn processed_url(
    m: &FileUrlMatch,
    att: &FileRow,
    can_access: bool,
    location: Option<&str>,
    no_verifiers: bool,
    is_public: bool,
    in_app: bool,
    att_disable_verifiers: bool,
) -> Result<String, Fallback> {
    let rest = m.rest.replace("&amp;", "&");
    let (tail, query) = match rest.split_once('?') {
        Some((p, q)) => (p, Some(q)),
        None => (rest.as_str(), None),
    };
    if tail.contains('#') || query.is_some_and(|q| q.contains('#')) {
        return Err(Fallback("api_user_content file link fragment"));
    }
    if !tail.bytes().all(|b| b == b'/' || b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.' | b'_' | b'~')) {
        return Err(Fallback("api_user_content file link path"));
    }
    let mut qv: BTreeMap<String, String> = BTreeMap::new();
    // `uri.query_values = query_values unless query_values.blank?` leaves a bare `?`.
    let bare_query = query == Some("");
    if let Some(q) = query.filter(|q| !q.is_empty()) {
        for pair in q.split('&') {
            let (k, v) = pair.split_once('=').unwrap_or((pair, ""));
            if !plain(k) || !plain(v) || k.is_empty() || !pair.contains('=') || qv.contains_key(k) {
                return Err(Fallback("api_user_content file link query"));
            }
            qv.insert(k.to_string(), v.to_string());
        }
    }
    // `query_values.delete(:location)` uses a symbol, so a `location` already
    // in the URL stays; setting `[:location]` would add a second one.
    if qv.contains_key("location") {
        return Err(Fallback("api_user_content file link location param"));
    }
    if let Some(loc) = location {
        if !plain(loc) {
            return Err(Fallback("api_user_content file link location param"));
        }
        qv.insert("location".into(), loc.to_string());
    }
    let mut no_verifiers = no_verifiers;
    if !can_access {
        no_verifiers = true;
        let ct = att.content_type.as_deref().unwrap_or("");
        let media = ct.starts_with("video") || ct.starts_with("audio") || ct == "application/x-flash-video";
        if media {
            qv.insert("no_preview".into(), "1".into());
        } else if ct.starts_with("image") {
            qv.insert("hidden".into(), "1".into());
        }
    }
    if !no_verifiers && location.is_none() && (is_public || (!in_app && !att_disable_verifiers)) {
        let uuid = att.uuid.as_deref().unwrap_or("");
        if !plain(uuid) {
            return Err(Fallback("api_user_content file verifier"));
        }
        qv.insert("verifier".into(), uuid.to_string());
    }
    let host = m.host.as_deref().unwrap_or("");
    let prefix = match (m.context_type.as_deref(), m.context_id.as_deref()) {
        (Some(t), Some(id)) => format!("/{t}/{id}"),
        _ => String::new(),
    };
    // `uri.path.gsub(%r{/(files|media_attachments_iframe)/#{obj_id}/}, ...)` needs the trailing slash.
    let id = if att.id != m.obj_id && tail.starts_with('/') { att.id } else { m.obj_id };
    let mut url = format!("{host}{prefix}/{}/{id}{tail}", m.kind);
    if !qv.is_empty() {
        url.push('?');
        let pairs: Vec<String> = qv.iter().map(|(k, v)| format!("{k}={v}")).collect();
        url.push_str(&pairs.join("&"));
    } else if bare_query {
        url.push('?');
    }
    Ok(url)
}

/// True when `api_user_content` may change `html`: plain text and blank
/// HTML come back from it unchanged, and the serializers handle those.
fn needs_rewrite(html: &str) -> bool {
    html.contains(['<', '>', '&', '\r', '\0'])
}

/// Renders `raw` into `map` under `location` for a serializer to pick up.
pub async fn prerender(
    call: &Call,
    map: &mut canvas_serializers::PreRendered,
    location: &str,
    raw: &str,
    c: &Content<'_>,
) {
    if !needs_rewrite(raw) {
        return;
    }
    let out = rewrite(call, raw, c).await.map_err(|f| f.0);
    map.insert(location.to_string(), (raw.to_string(), out));
}

/// The loaded assignments' descriptions, as `assignment_json` renders them
/// (`api_user_content(..., location: assignment.asset_string)`).
pub async fn prerender_assignments(
    call: &Call,
    rows: &mut canvas_serializers::assignment::AssignmentRows,
    viewer: Option<i64>,
) {
    let todo: Vec<(i64, i64, String)> = rows
        .assignments
        .values()
        .filter_map(|a| Some((a.id, a.context_id, a.description.clone()?)))
        .collect();
    for (id, course_id, raw) in todo {
        let location = format!("assignment_{id}");
        let c = Content {
            ctx_type: "Course",
            ctx_id: course_id,
            media_ctx: Some(("courses", course_id)),
            location: Some(&location),
            viewer,
            is_public: false,
        };
        prerender(call, &mut rows.base.user_content, &location, &raw, &c).await;
    }
}

/// The loaded submissions' bodies, as `submission_json` renders them
/// (`api_user_content(hash["body"], context, user, location: attempt.asset_string)`).
pub async fn prerender_submissions(
    call: &Call,
    rows: &mut canvas_serializers::assignment::AssignmentRows,
    viewer: Option<i64>,
) {
    let todo: Vec<(i64, i64, String)> = rows
        .submissions
        .values()
        .filter_map(|s| {
            let course = rows.assignments.get(&s.assignment_id)?.context_id;
            Some((s.id, course, s.body.clone()?))
        })
        .collect();
    for (id, course_id, raw) in todo {
        if raw.trim().is_empty() {
            continue;
        }
        let location = format!("submission_{id}");
        let c = Content {
            ctx_type: "Course",
            ctx_id: course_id,
            media_ctx: Some(("courses", course_id)),
            location: Some(&location),
            viewer,
            is_public: false,
        };
        prerender(call, &mut rows.base.user_content, &location, &raw, &c).await;
    }
}

/// The loaded courses' syllabi, as `course_json` renders them
/// (`api_user_content(course.syllabus_body, course, location: "course_syllabus_#{id}")`).
pub async fn prerender_syllabi(call: &Call, rows: &mut canvas_serializers::Rows, viewer: Option<i64>) {
    let todo: Vec<(i64, String)> = rows
        .course_details
        .values()
        .filter_map(|c| Some((c.id, c.syllabus_body.clone()?)))
        .collect();
    for (id, raw) in todo {
        let location = format!("course_syllabus_{id}");
        let c = Content {
            ctx_type: "Course",
            ctx_id: id,
            media_ctx: Some(("courses", id)),
            location: Some(&location),
            viewer,
            is_public: false,
        };
        prerender(call, &mut rows.user_content, &location, &raw, &c).await;
    }
}

/// The loaded topics' and entries' messages, as `discussion_topic_api_json`
/// and `discussion_entry_api_json` render them (`location: asset_string`).
pub async fn prerender_discussions(
    call: &Call,
    rows: &mut canvas_serializers::discussion::DiscussionRows,
    viewer: Option<i64>,
) {
    let mut todo: Vec<(String, String, i64, String)> = Vec::new();
    for t in rows.topics.values() {
        if let Some(m) = &t.message {
            todo.push((t.asset_string(), t.context_type.clone(), t.context_id, m.clone()));
        }
    }
    for e in rows.entries.values() {
        let (Some(m), Some(t)) = (&e.message, e.discussion_topic_id.and_then(|id| rows.topics.get(&id))) else {
            continue;
        };
        todo.push((format!("discussion_entry_{}", e.id), t.context_type.clone(), t.context_id, m.clone()));
    }
    for (location, ctx_type, ctx_id, raw) in todo {
        let table = if ctx_type == "Group" { "groups" } else { "courses" };
        let c = Content {
            ctx_type: &ctx_type,
            ctx_id,
            media_ctx: Some((table, ctx_id)),
            location: Some(&location),
            viewer,
            is_public: false,
        };
        prerender(call, &mut rows.base.user_content, &location, &raw, &c).await;
    }
    // a graded topic's nested `assignment_json` renders its description too
    prerender_assignments(call, &mut rows.assignments, viewer).await;
}

/// `Api#process_incoming_html_content(html)`: strips this host and file
/// verifiers from links and scopes `/files/:id` links to the file's context.
/// Models that save the result also need [`plan_associations`].
pub async fn process_incoming(req: &Req<'_>, html: &str) -> Result<String, Fallback> {
    use canvas_a11y::user_content as uc;
    let (host, port) = host_and_port(req.origin);
    let pool = req.ctx.app.db.default_pool();
    if !uc::incoming_needs_modification(html, Some(host)) {
        return Ok(html.to_string());
    }
    let ids = uc::incoming_attachment_ids(html).map_err(|_| Fallback("process_incoming_html_content rewrite"))?;
    let mut atts = HashMap::new();
    for id in ids {
        if let Some(a) = store::find(pool, id).await? {
            atts.insert(id, (a.context_type, a.context_id));
        }
    }
    uc::process_incoming(html, Some(host), port, &atts).map_err(|_| Fallback("process_incoming_html_content rewrite"))
}

/// `request.host` and `request.port` from the request origin.
fn host_and_port(origin: &str) -> (&str, u16) {
    let (default, rest) = match origin.split_once("://") {
        Some(("https", r)) => (443, r),
        Some((_, r)) => (80, r),
        None => (80, origin),
    };
    match rest.rsplit_once(':') {
        Some((h, p)) => (h, p.parse().unwrap_or(default)),
        None => (rest, default),
    }
}

/// `root_account.feature_enabled?(:allow_attachment_association_creation)`.
async fn association_creation_enabled(req: &Req<'_>) -> Result<bool, Fallback> {
    let app = &req.ctx.app;
    let pool = app.db.default_pool();
    let root = req.ctx.domain_root_account.id;
    let site_admin = crate::site_admin::id(&req.ctx).await?;
    let fenv = Env {
        pool,
        registry: &app.flags,
        site_admin_id: Some(site_admin),
        domain_root_account_id: Some(root),
        local: app.test_mode,
    };
    let t = Target::account(&fenv, root).await?;
    Ok(fenv.feature_enabled(&t, "allow_attachment_association_creation").await?)
}

/// The model a `LinkedAttachmentHandler` html field belongs to.
pub struct Owner<'a> {
    /// `self.class.polymorphic_name` (`DiscussionTopic`, `WikiPage`, ...).
    pub class: &'a str,
    /// `None` for a record not saved yet.
    pub id: Option<i64>,
    /// The model's `context_type`/`context_id`, for the cross-course rule.
    pub context: Option<(&'a str, i64)>,
    pub root_account_id: Option<i64>,
    /// `context_concern` (`syllabus_body` for a course syllabus).
    pub concern: Option<&'a str>,
}

/// The `attachment_associations` rows an after_save will insert.
pub struct Associations {
    class: String,
    concern: Option<String>,
    root_account_id: Option<i64>,
    user: Option<i64>,
    attachment_ids: Vec<i64>,
    /// Associations to drop: linked no more, and the user may delete the file.
    remove_ids: Vec<i64>,
}

/// `LinkedAttachmentHandler#associate_attachments_to_rce_object(html, user)`,
/// worked out before the save so a case it can't port falls back before any
/// write.
pub async fn plan_associations(
    req: &Req<'_>,
    html: Option<&str>,
    owner: &Owner<'_>,
    user: Option<i64>,
) -> Result<Associations, Fallback> {
    let mut plan = Associations {
        class: owner.class.to_string(),
        concern: owner.concern.map(str::to_string),
        root_account_id: owner.root_account_id,
        user,
        attachment_ids: Vec::new(),
        remove_ids: Vec::new(),
    };
    let links = match html {
        Some(h) if !h.is_empty() => {
            canvas_a11y::user_content::associable_links(h).map_err(|_| Fallback("attachment association links"))?
        }
        _ => Vec::new(),
    };
    let pool = req.ctx.app.db.default_pool();
    let current = match owner.id {
        Some(id) => store::associated_attachment_ids(pool, owner.class, id, owner.concern).await?,
        None => Vec::new(),
    };
    let (host, _) = host_and_port(req.origin);
    let mut wanted: Vec<i64> = Vec::new();
    for (link_host, id) in links {
        // `canvas_url?` asks `LoadAccount.from_host`; only this host is known here.
        if link_host.as_deref().is_some_and(|h| h != host && h != req.origin.split("://").nth(1).unwrap_or("")) {
            return Err(Fallback("attachment association foreign host"));
        }
        wanted.push(id);
    }
    let to_delete: Vec<i64> = current.iter().copied().filter(|id| !wanted.contains(id)).collect();
    let to_create: Vec<i64> = wanted.into_iter().filter(|id| !current.contains(id)).collect();
    if (to_create.is_empty() && to_delete.is_empty()) || !association_creation_enabled(req).await? {
        return Ok(plan);
    }
    let Some(uid) = user else {
        return Err(Fallback("attachment association without user"));
    };
    if !to_delete.is_empty() {
        // `keep_associations?`: a Submission keeps them all; otherwise keep the
        // ones whose file the user can't delete.
        if !matches!(owner.class, "Submission" | "Quizzes::QuizSubmission") {
            let mut existing = Vec::new();
            for id in &to_delete {
                if store::find(pool, *id).await?.is_some() {
                    existing.push(*id);
                }
            }
            let can_delete = attachments_granting(req, &existing, uid, "delete").await?;
            plan.remove_ids = existing.into_iter().filter(|id| can_delete.contains(id)).collect();
        }
    }
    let mut atts = Vec::new();
    for id in &to_create {
        if let Some(a) = store::find(pool, *id).await? {
            atts.push(a);
        }
    }
    // `Attachment.where(id:).find_each` walks by id.
    atts.sort_by_key(|a| a.id);
    let target = match owner.class {
        // the after_save sees the new record's id, which no file's context can
        // have yet: every Course or Group file is cross-context
        "Course" | "Group" => Some((owner.class, owner.id.unwrap_or(i64::MIN))),
        _ => owner.context.filter(|(t, _)| matches!(*t, "Course" | "Group")),
    };
    let atts: Vec<FileRow> = atts
        .into_iter()
        .filter(|a| {
            // `exclude_cross_course_attachment_association?`
            !(matches!(a.context_type.as_str(), "Course" | "Group")
                && target.is_some_and(|(t, id)| a.context_type != t || a.context_id != id))
        })
        .collect();
    let ids: Vec<i64> = atts.iter().map(|a| a.id).collect();
    let can_update = attachments_granting(req, &ids, uid, "update").await?;
    plan.attachment_ids = ids.into_iter().filter(|id| can_update.contains(id)).collect();
    Ok(plan)
}

impl Associations {
    /// No rows to insert or delete.
    pub fn is_empty(&self) -> bool {
        self.attachment_ids.is_empty() && self.remove_ids.is_empty()
    }

    /// Inserts the planned rows for the saved model `id`.
    pub async fn apply(&self, req: &Req<'_>, id: i64) -> Result<(), Fallback> {
        let pool = req.ctx.app.db.default_pool();
        if !self.remove_ids.is_empty() {
            store::delete_associations(pool, &self.class, id, self.concern.as_deref(), &self.remove_ids).await?;
        }
        if self.attachment_ids.is_empty() {
            return Ok(());
        }
        let current = store::associated_attachment_ids(pool, &self.class, id, self.concern.as_deref()).await?;
        let rows: Vec<store::NewAssociation<'_>> = self
            .attachment_ids
            .iter()
            .filter(|id| !current.contains(id))
            .map(|&attachment_id| store::NewAssociation {
                ctx_type: &self.class,
                ctx_id: id,
                attachment_id,
                user_id: self.user,
                concern: self.concern.as_deref(),
                root_account_id: self.root_account_id,
            })
            .collect();
        Ok(store::insert_associations(pool, &rows, req.ctx.clock.now_naive()).await?)
    }
}

/// Attachments among `ids` on which `user` has `right` (`Attachment` policy).
async fn attachments_granting(req: &Req<'_>, ids: &[i64], user: i64, right: &str) -> Result<HashSet<i64>, Fallback> {
    if ids.is_empty() {
        return Ok(HashSet::new());
    }
    let app = &req.ctx.app;
    let pool = app.db.default_pool();
    let root = req.ctx.domain_root_account.id;
    let site_admin = crate::site_admin::id(&req.ctx).await?;
    let fenv = Env {
        pool,
        registry: &app.flags,
        site_admin_id: Some(site_admin),
        domain_root_account_id: Some(root),
        local: app.test_mode,
    };
    let scope = FilesScope {
        accounts: vec![AccountId(site_admin), AccountId(root)],
        users: vec![UserId(user)],
        attachments: ids.to_vec(),
        ..FilesScope::default()
    };
    let facts = load_files(pool, &scope).await?;
    let mut pflags = PolicyFlags::new(&app.flags);
    let now = req.ctx.clock.now_naive();
    let allowed: Vec<i64> = pflags
        .settle(&fenv, |features| {
            let p = Policy::new(&facts, features, now);
            ids.iter()
                .copied()
                .filter(|id| facts.files.attachments.get(id).is_some_and(|af| p.grants(af, Some(UserId(user)), right)))
                .collect()
        })
        .await
        .map_err(crate::api::raised::db_err)?;
    Ok(allowed.into_iter().collect())
}

/// `Sanitize.clean(html, CanvasSanitize::SANITIZE)`. The port matches Rails
/// on everything except what html5ever parses unlike Gumbo (`<select>`) and
/// what Ruby raises on (over 400 attributes, a tree over 10,000 deep).
pub fn sanitize(html: &str) -> Result<String, Fallback> {
    canvas_a11y::sanitize::clean_canvas(html).map_err(|_| Fallback("CanvasSanitize HTML sanitization"))
}

/// `Sanitize.clean(html)` with `Sanitize::Config::DEFAULT` (text only).
pub fn sanitize_default(html: &str) -> Result<String, Fallback> {
    canvas_a11y::sanitize::clean_default(html).map_err(|_| Fallback("CanvasSanitize HTML sanitization"))
}

/// `Api::V1::PreviewHtml#render_preview_html`: `process_incoming_html_content`,
/// `Sanitize.clean(html, CanvasSanitize::SANITIZE)`, then `api_user_content`
/// in the request's context.
pub async fn preview_html(call: &Call, ctx_type: &str, ctx_id: i64, html: &str) -> Result<String, Fallback> {
    let req = Req::from(call);
    let html = process_incoming(&req, html).await?;
    let html = sanitize(&html)?;
    let table = if ctx_type == "Group" { "groups" } else { "courses" };
    let c = Content {
        ctx_type,
        ctx_id,
        media_ctx: Some((table, ctx_id)),
        location: None,
        viewer: call.ctx.login.as_ref().map(|l| l.user.id),
        is_public: false,
    };
    rewrite_in(&req, &html, &c).await
}
