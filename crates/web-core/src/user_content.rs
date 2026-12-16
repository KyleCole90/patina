//! `Api#api_user_content`: the shared port of `UserContent::HtmlRewriter`,
//! `UserContent::FilesHandler` and `Api::Html::Content#rewrite_outgoing`.
//!
//! The HTML work is pure and lives in `canvas_a11y::user_content`; this module
//! resolves the file links it finds against the database and the viewer's
//! permissions. Anything it can't reproduce returns a named [`Fallback`].

pub mod file_path;
pub mod message;
pub use message::format_message;

use std::collections::{HashMap, HashSet};

use canvas_a11y::user_content::{
    FileUrlMatch, MediaTrackTag, finish_api_user_content_with_tracks, finish_html_user_content,
    prepare_with_ids,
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
/// `rewrite_outgoing` (with `use_updated_math_rendering: true`).
pub async fn rewrite_html(req: &Req<'_>, html: &str, c: &Content<'_>) -> Result<String, Fallback> {
    if html.is_empty() {
        return Ok(String::new());
    }
    rewrite_mode(req, html, c, true).await
}

async fn rewrite_mode(req: &Req<'_>, html: &str, c: &Content<'_>, html_mode: bool) -> Result<String, Fallback> {
    let call = req;
    if html.chars().all(char::is_whitespace) {
        return Ok(html.to_string());
    }
    let app = &call.ctx.app;
    let pool = app.db.default_pool();
    let domain_root_id = call.ctx.domain_root_account.id;
    let in_app = match &call.ctx.login {
        Some(login) => matches!(login.source, crate::auth::Source::Session),
        None => call.ctx.session.as_ref().is_some_and(|s| s.session_id.is_some()),
    };

    let site_admin = crate::site_admin::id(&call.ctx).await?;
    // Outside the app, `rewrite_outgoing` adds the brand's mobile CSS/JS
    let mobile = if html_mode || in_app { None } else { mobile_overrides(call, c, site_admin).await? };
    let fenv = Env {
        pool,
        registry: &app.flags,
        site_admin_id: Some(site_admin),
        domain_root_account_id: Some(domain_root_id),
        local: app.test_mode,
    };
    let root_target = Target::account(&fenv, domain_root_id).await?;
    let ctx_table = &tableize(c.ctx_type);
    let ctx_table = ctx_table.as_str();

    let (stage1, file_matches, mut media_refs) =
        prepare_with_ids(html, ctx_table, c.ctx_id, crate::api::find::integral_id_for)
            .map_err(|u| html_error(u, "user_content HTML rewrite"))?;
    if html_mode {
        media_refs.clear();
    }

    let mut media_ctx = c.media_ctx;
    let mut media_tracks: HashMap<String, Vec<MediaTrackTag>> = HashMap::new();
    if !media_refs.is_empty() {
        // Api::Html::UrlProxy uses the parent course for both groups
        // and sections. Resolve it only when a media link is present.
        media_ctx = match c.ctx_type {
            "Group" => canvas_db::graphql_discussions::find_group_context(pool, c.ctx_id).await?
                .filter(|g| g.context_type == "Course")
                .map(|g| ("courses", g.context_id)),
            "CourseSection" => canvas_db::polls_ai::course_section_course_id(pool, c.ctx_id).await?
                .map(|id| ("courses", id)),
            _ => media_ctx.or(Some((ctx_table, c.ctx_id))),
        };
        let mut seen = HashSet::new();
        for m in &media_refs {
            if !seen.insert(m.media_id.clone()) {
                continue;
            }
            if let Some(mo) = store::find_active_media_object(pool, &m.media_id).await? {
                let rows = store::media_tracks_for_object(pool, mo.id, mo.attachment_id).await?;
                if !rows.is_empty() {
                    let tags = rows
                        .into_iter()
                        .map(|t| {
                            let locale = t.locale.unwrap_or_default();
                            let label = locale_display_name(&locale).to_string();
                            MediaTrackTag {
                                kind: t.kind.unwrap_or_default(),
                                locale,
                                src: format!(
                                    "{}/media_objects/{}/media_tracks/{}.json",
                                    call.origin, t.media_object_id, t.id
                                ),
                                label,
                            }
                        })
                        .collect();
                    media_tracks.insert(m.media_id.clone(), tags);
                }
            }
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
    // `Canvas::Security.hmac_sha1(snippet)` for `object`/`embed` snapshots.
    let key = call.ctx.app.encryption_keys.first().cloned();
    let signer = key.map(|k| move |snippet: &str| canvas_core::token::hashed(snippet, &k));
    if html_mode {
        let file_host = call.ctx.test_host.clone().unwrap_or_else(|| {
            call.origin
                .split_once("://")
                .map(|(_, r)| r)
                .unwrap_or(call.origin)
                .to_string()
        });
        let uuid_gen = || {
            let mut b = [0u8; 16];
            let _ = getrandom::fill(&mut b);
            b[6] = (b[6] & 0x0f) | 0x40;
            b[8] = (b[8] & 0x3f) | 0x80;
            format!(
                "{:02x}{:02x}{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}{:02x}{:02x}{:02x}{:02x}",
                b[0], b[1], b[2], b[3], b[4], b[5], b[6], b[7], b[8], b[9], b[10], b[11], b[12], b[13], b[14], b[15]
            )
        };
        return finish_html_user_content(
            &stage1,
            ctx_table,
            c.ctx_id,
            &replacements,
            precise,
            &file_host,
            signer.as_ref().map(|f| f as &dyn Fn(&str) -> String),
            Some(&uuid_gen),
        )
        .map_err(|u| html_error(u, "user_content HTML rewrite"));
    }
    let media_ctx = media_ctx.filter(|_| !media_refs.is_empty());
    let out = finish_api_user_content_with_tracks(
        &stage1,
        ctx_table,
        c.ctx_id,
        media_ctx,
        &media_tracks,
        call.origin,
        &replacements,
        precise,
        signer.as_ref().map(|f| f as &dyn Fn(&str) -> String),
    )
    .map_err(|u| html_error(u, "api_user_content HTML rewrite"))?;
    let mut out = match mobile {
        Some((css, js)) => add_overrides_to_html(&out, &css, &js),
        None => out,
    };
    // YoutubeBannerInjectionService runs last, on the serialized HTML5 fragment.
    const MESSAGE: &str = "This page has embedded YouTube content that may display advertisements.";
    if call.ctx.native_app && out.contains("youtube") && !out.contains(MESSAGE)
        && fenv.feature_enabled(&root_target, "youtube_overlay").await?
        && canvas_a11y::user_content::has_youtube_embed(&out)
            .map_err(|u| html_error(u, "api_user_content HTML rewrite"))?
    {
        // The service's static alert after Nokogiri::HTML5.fragment serialization.
        out.insert_str(0, include_str!("user_content/youtube_banner.html"));
    }
    Ok(out)
}

/// `include_mobile` (`!in_app?`) and `Context.get_account(context)`'s
/// `effective_brand_config.css_and_js_overrides`: the mobile CSS and JS
/// URLs, ancestors first, or `None` when nothing is added.
async fn mobile_overrides(req: &Req<'_>, c: &Content<'_>, site_admin: i64) -> Result<Option<(Vec<String>, Vec<String>)>, Fallback> {
    let pool = req.ctx.app.db.default_pool();
    let account_id = canvas_db::discussions_store::brand_account_for_context(pool, c.ctx_type, c.ctx_id)
        .await?
        .unwrap_or(req.ctx.domain_root_account.id);
    let overrides = canvas_db::discussions_store::mobile_brand_overrides(pool, account_id, site_admin).await?.map_err(Fallback)?;
    let overrides = overrides.filter(|(css, js)| !css.is_empty() || !js.is_empty());
    Ok(overrides)
}

/// `LocaleSelection#available_locales[locale] || locale` (`Api::Html::TrackTag#language_name`).
fn locale_display_name(locale: &str) -> &str {
    match locale {
        "id" => "Bahasa Indonesia",
        "ms" => "Bahasa Melayu",
        "ca" => "Català",
        "cy" => "Cymraeg",
        "da" => "Dansk (Danmark)",
        "da-x-k12" => "Dansk (GR/GY)",
        "de" => "Deutsch",
        "en-AU" => "English (Australia)",
        "en-CA" => "English (Canada)",
        "en-GB" => "English (United Kingdom)",
        "en" => "English (United States)",
        "es-ES" => "Español (España)",
        "es" => "Español (Latinoamérica)",
        "fr-CA" => "Français (Canada)",
        "fr" => "Français (France)",
        "ga" => "Gaeilge (Irish) - under development",
        "is" => "Íslenska",
        "it" => "Italiano",
        "ht" => "Kreyòl Ayisyen",
        "hu" => "Magyar",
        "nl" => "Nederlands",
        "nb-x-k12" => "Norsk bokmål (GS/VGS)",
        "nb" => "Norsk bokmål (Norge)",
        "nn" => "Norsk nynorsk",
        "pl" => "Polski",
        "pt-BR" => "Português (Brasil)",
        "pt" => "Português (Portugal)",
        "sl" => "Slovenščina",
        "fi" => "Suomi",
        "sv-x-k12" => "Svenska (GR/GY)",
        "sv" => "Svenska (Sverige)",
        "mi" => "Te reo Māori",
        "vi" => "Tiếng Việt",
        "tr" => "Türkçe",
        "el" => "Ελληνικά",
        "ru" => "Русский",
        "uk" => "Українська",
        "hy" => "Հայերեն",
        "he" => "עברית",
        "ar" => "العربية",
        "fa" => "فارسی",
        "hi" => "हिन्दी (Hindi)",
        "th" => "ไทย",
        "ko" => "한국어",
        "ja" => "日本語",
        "zh-Hans" => "简体中文",
        "zh-Hant" => "繁體中文",
        other => other,
    }
}

/// `Api::Html::Content.add_overrides_to_html` on the rewritten fragment: a
/// `<link>` per CSS URL prepended, a `<script>` per JS URL appended, as
/// Nokogiri's HTML5 serializer writes them.
pub fn add_overrides_to_html(html: &str, css: &[String], js: &[String]) -> String {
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
            // `LoadAccount.infer_shard(_hostname)` always returns `Shard.current`.
            let f = self.current_attachment(m).await?;
            found.insert(m.raw_match.clone(), f);
        }

        let att_ids: Vec<i64> = {
            let mut v: Vec<i64> = found.values().flatten().map(|f| f.id).collect();
            v.sort_unstable();
            v.dedup();
            v
        };
        let mut public_auth_att_ids: HashSet<i64> = HashSet::new();
        if c.viewer.is_some() {
            let mut course_cache: HashMap<i64, bool> = HashMap::new();
            for att in found.values().flatten() {
                if att.context_type == "Course" {
                    let is_pub = match course_cache.get(&att.context_id) {
                        Some(&v) => v,
                        None => {
                            let v = self.public_to_auth_users(att).await?;
                            course_cache.insert(att.context_id, v);
                            v
                        }
                    };
                    if is_pub {
                        public_auth_att_ids.insert(att.id);
                    }
                }
            }
        }
        let accessible = self.accessible(&att_ids, &public_auth_att_ids).await?;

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
            let url = processed_url(m, att, can_access, location, no_verifiers, c.is_public, self.in_app, att_disable);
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
                    "courses" => Some("Course"),
                    "groups" => Some("Group"),
                    "users" => Some("User"),
                    "accounts" => Some("Account"),
                    _ => None,
                };
                match (class, id.parse::<i64>().ok()) {
                    (Some(class), Some(id)) => Some((class, id)),
                    _ => None,
                }
            }
            _ => None,
        };
        let Some(att) = store::find(pool, m.obj_id).await? else {
            return Ok(None);
        };
        // `if match.context_type && match.context_id && (file_context = ...find_by) && file_context.respond_to?(:attachments)`
        let explicit_ctx = match link_ctx {
            Some((class, id)) if context_exists(pool, class, id).await? => Some((class, id)),
            _ => None,
        };
        let owner = match explicit_ctx {
            Some((class, id)) => {
                if att.context_type != class || att.context_id != id {
                    return Ok(None);
                }
                Some((class, id))
            }
            None => match att.context_type.as_str() {
                "Course" => Some(("Course", att.context_id)),
                "Group" => Some(("Group", att.context_id)),
                "User" => Some(("User", att.context_id)),
                "Account" => Some(("Account", att.context_id)),
                _ => None,
            },
        };
        if att.file_state != "deleted" {
            return Ok(Some(att));
        }
        let Some(owner) = owner else {
            return Ok(Some(att));
        };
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
        let folder = match att.folder_id {
            Some(id) => store::folder_full_name(pool, id).await?,
            None => None,
        };
        let folder = match folder {
            Some(path) => path,
            None => {
                let root = att.root_account_id.unwrap_or(self.call.ctx.domain_root_account.id);
                let now = self.call.ctx.clock.now_naive();
                canvas_db::files_store::get_or_create_root_folder(pool, owner.0, owner.1, root, now)
                    .await?
                    .name
                    .unwrap_or_default()
            }
        };
        let path = format!("{folder}/{}", att.display_name.as_deref().unwrap_or_default());
        match file_path::find_attachment_in_context_with_path(pool, owner.0, owner.1, &path).await? {
            Some(id) => Ok(store::find(pool, id).await?),
            None => Ok(None),
        }
    }

    /// `user_can_view_attachment? || user_can_download_attachment?`, ignoring `deleted?`.
    async fn accessible(&self, att_ids: &[i64], public_auth_att_ids: &HashSet<i64>) -> Result<HashSet<i64>, Fallback> {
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
                                || ((c.is_public || public_auth_att_ids.contains(aid))
                                    && p.attachment_locked_for(af, viewer, true).is_none())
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

/// Percent-encode a query key or value the way `Addressable::URI#query_values=` does
/// (leaving RFC 3986 unreserved `A-Za-z0-9-._~` unescaped).
fn addressable_encode(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for &b in s.as_bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.' | b'_' | b'~') {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// Decode a query component as `Addressable::URI#query_values` does (`+` -> space, `%XX` -> byte).
fn addressable_decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut bytes = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'+' {
            bytes.push(b' ');
            i += 1;
        } else if b[i] == b'%' && i + 2 < b.len() && s.is_char_boundary(i + 3) {
            if let Ok(v) = u8::from_str_radix(&s[i + 1..i + 3], 16) {
                bytes.push(v);
                i += 3;
                continue;
            }
            bytes.push(b[i]);
            i += 1;
        } else {
            bytes.push(b[i]);
            i += 1;
        }
    }
    String::from_utf8_lossy(&bytes).into_owned()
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
) -> String {
    let rest = m.rest.replace("&amp;", "&");
    let (before_frag, frag) = match rest.split_once('#') {
        Some((b, f)) => (b, Some(f)),
        None => (rest.as_str(), None),
    };
    let (tail, query) = match before_frag.split_once('?') {
        Some((p, q)) => (p, Some(q)),
        None => (before_frag, None),
    };
    // `uri.query_values` returns a String-keyed Hash (last duplicate wins).
    // `FilesHandler` inserts Symbol keys (`:location`, `:no_preview`, `:hidden`, `:verifier`),
    // which coexist with any same-named String key from the parsed query.
    let mut str_qv: Vec<(String, Option<String>)> = Vec::new();
    let bare_query = query == Some("");
    if let Some(q) = query.filter(|q| !q.is_empty()) {
        for pair in q.split('&') {
            let (raw_k, raw_v) = match pair.split_once('=') {
                Some((k, v)) => (k, Some(v)),
                None => (pair, None),
            };
            let k = addressable_decode(raw_k);
            let v = raw_v.map(addressable_decode);
            if let Some(slot) = str_qv.iter_mut().find(|(ek, _)| *ek == k) {
                slot.1 = v;
            } else {
                str_qv.push((k, v));
            }
        }
    }
    let mut sym_qv: Vec<(String, Option<String>)> = Vec::new();
    let mut put_sym = |k: &str, v: String| {
        if let Some(slot) = sym_qv.iter_mut().find(|(ek, _)| ek == k) {
            slot.1 = Some(v);
        } else {
            sym_qv.push((k.to_string(), Some(v)));
        }
    };
    if let Some(loc) = location {
        put_sym("location", loc.to_string());
    }
    let mut no_verifiers = no_verifiers;
    if !can_access {
        no_verifiers = true;
        let ct = att.content_type.as_deref().unwrap_or("");
        let media = ct.starts_with("video") || ct.starts_with("audio") || ct == "application/x-flash-video";
        if media {
            put_sym("no_preview", "1".into());
        } else if ct.starts_with("image") {
            put_sym("hidden", "1".into());
        }
    }
    if !no_verifiers && location.is_none() && (is_public || (!in_app && !att_disable_verifiers)) {
        let uuid = att.uuid.as_deref().unwrap_or("");
        put_sym("verifier", uuid.to_string());
    }
    let host = m.host.as_deref().unwrap_or("");
    let prefix = match (m.context_type.as_deref(), m.context_id.as_deref()) {
        (Some(t), Some(id)) => format!("/{t}/{id}"),
        _ => String::new(),
    };
    // `uri.path.gsub(%r{/(files|media_attachments_iframe)/#{obj_id}/}, ...)` needs the trailing slash.
    let id = if att.id != m.obj_id && tail.starts_with('/') {
        att.id.to_string()
    } else {
        m.raw_obj_id.clone()
    };
    let mut url = format!("{host}{prefix}/{}/{id}{tail}", m.kind);
    let mut all_qv: Vec<(String, Option<String>)> = str_qv;
    all_qv.extend(sym_qv);
    if !all_qv.is_empty() {
        let mut pairs: Vec<String> = all_qv
            .into_iter()
            .map(|(k, v)| match v {
                Some(v) => format!("{}={}", addressable_encode(&k), addressable_encode(&v)),
                None => addressable_encode(&k),
            })
            .collect();
        pairs.sort();
        url.push('?');
        url.push_str(&pairs.join("&"));
    } else if bare_query {
        url.push('?');
    }
    if let Some(f) = frag {
        url.push('#');
        url.push_str(f);
    }
    url
}

/// True when `api_user_content` may change `html`: plain text and blank
/// HTML come back from it unchanged, and the serializers handle those.
fn needs_rewrite(html: &str) -> bool {
    html.contains(['<', '>', '&', '\r', '\0'])
}

/// Renders `raw` into `map` under `location` for a serializer to pick up.
pub(crate) async fn prerender(
    call: &Call,
    mobile: bool,
    map: &mut canvas_serializers::PreRendered,
    location: &str,
    raw: &str,
    c: &Content<'_>,
) {
    if raw.trim().is_empty() || (!mobile && !needs_rewrite(raw)) {
        return;
    }
    let out = rewrite(call, raw, c).await.map_err(|error| match error {
        Fallback::AFTER_WRITE => canvas_serializers::ProjectionError::DatabaseError,
        _ => canvas_serializers::ProjectionError::RenderError,
    });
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
        prerender(call, rows.base.has_brand_overrides, &mut rows.base.user_content, &location, &raw, &c).await;
    }
}

/// The loaded submissions' bodies, as `submission_json` renders them
/// (`api_user_content(hash["body"], context, user, location: attempt.asset_string)`).
pub async fn prerender_submissions(
    call: &Call,
    rows: &mut canvas_serializers::assignment::AssignmentRows,
    viewer: Option<i64>,
) {
    for sub in rows.submissions.values() {
        if let Some(a) = rows.assignments.get(&sub.assignment_id) {
            prerender_attempt(call, &mut rows.base, viewer, a.context_id, sub).await;
        }
    }
}

pub async fn prerender_attempt(
    call: &Call,
    rows: &mut canvas_serializers::Rows,
    viewer: Option<i64>,
    course: i64,
    sub: &canvas_db::serializer_assignment_rows::Submission,
) {
    if let Some(raw) = &sub.body {
        let location = format!("submission_{}", sub.id);
        let key = format!("{location}_attempt_{:?}", sub.attempt);
        let c = Content {
            ctx_type: "Course",
            ctx_id: course,
            media_ctx: Some(("courses", course)),
            location: Some(&location),
            viewer,
            is_public: false,
        };
        prerender(call, rows.has_brand_overrides, &mut rows.user_content, &key, raw, &c).await;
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
        prerender(call, rows.has_brand_overrides, &mut rows.user_content, &location, &raw, &c).await;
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
        prerender(call, rows.base.has_brand_overrides, &mut rows.base.user_content, &location, &raw, &c).await;
    }
    // a graded topic's nested `assignment_json` renders its description too
    prerender_assignments(call, &mut rows.assignments, viewer).await;
}

/// `Api#process_incoming_html_content(html)`: strips this host and file
/// verifiers from links, scopes `/files/:id` links to the file's context, and
/// normalizes media comment tags back to anchors.
/// Models that save the result also need [`plan_associations`].
pub async fn process_incoming(req: &Req<'_>, html: &str) -> Result<String, Fallback> {
    use canvas_a11y::user_content as uc;
    let (host, port) = host_and_port(req.origin);
    let pool = req.ctx.app.db.default_pool();
    if canvas_a11y::ruby_blank(html) {
        return Ok(html.to_string());
    }
    uc::validate_parsable(html).map_err(|u| unparsable(u, "process_incoming_html_content parse"))?;
    if !uc::incoming_needs_modification(html, Some(host)) {
        return Ok(html.to_string());
    }
    let ids = uc::incoming_attachment_ids(html).map_err(|u| unparsable(u, "process_incoming_html_content rewrite"))?;
    let mut atts = HashMap::new();
    for id in ids {
        if let Some(a) = store::find(pool, id).await? {
            atts.insert(id, (a.context_type, a.context_id));
        }
    }
    let media_ids = uc::incoming_media_comment_ids(html)
        .map_err(|u| unparsable(u, "process_incoming_html_content rewrite"))?;
    let mut media_types = HashMap::new();
    for mid in media_ids {
        if let Some(mo) = store::find_active_media_object(pool, &mid).await? {
            if let Some(mt) = mo.media_type {
                media_types.insert(mid, mt);
            }
        }
    }
    uc::process_incoming_with_media(html, Some(host), port, &atts, &media_types)
        .map_err(|u| unparsable(u, "process_incoming_html_content rewrite"))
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
pub async fn association_creation_enabled(ctx: &crate::ctx::Ctx) -> Result<bool, Fallback> {
    let app = &ctx.app;
    let pool = app.db.default_pool();
    let root = ctx.domain_root_account.id;
    let site_admin = crate::site_admin::id(ctx).await?;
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
            canvas_a11y::user_content::associable_links_with_ids(h, crate::api::find::integral_id_for).map_err(|u| unparsable(u, "attachment association links"))?
        }
        _ => Vec::new(),
    };
    let pool = req.ctx.app.db.default_pool();
    let current = match owner.id {
        Some(id) => store::associated_attachment_ids(pool, owner.class, id, owner.concern).await?,
        None => Vec::new(),
    };
    // Api::Html::Content.canvas_url? asks LoadAccount.from_host. In OSS
    // the only match is HostUrl.default_host, ignoring the port.
    let default = req.ctx.test_host.as_deref().unwrap_or("localhost");
    let default = default.parse::<axum::http::uri::Authority>().ok();
    let mut wanted = Vec::new();
    for (link_host, id) in links {
        if let Some(authority) = link_host {
            let Ok(link) = authority.parse::<axum::http::uri::Authority>() else { continue };
            if !default.as_ref().is_some_and(|host| host.host() == link.host()) {
                continue;
            }
        }
        wanted.push(id);
    }
    let to_delete: Vec<i64> = current.iter().copied().filter(|id| !wanted.contains(id)).collect();
    let to_create: Vec<i64> = wanted.into_iter().filter(|id| !current.contains(id)).collect();
    if (to_create.is_empty() && to_delete.is_empty()) || !association_creation_enabled(&req.ctx).await? {
        return Ok(plan);
    }
    let Some(uid) = user else {
        if req.ctx.app.test_mode {
            let id = owner.id.map(|v| v.to_string()).unwrap_or_default();
            return Err(Fallback::raised(
                "RuntimeError",
                format!("User is required to update attachment links for {}:{id}", owner.class),
            ));
        }
        return Ok(plan);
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
        Ok(store::insert_associations(pool, &rows).await?)
    }
}

/// Attachments among `ids` on which `user` has `right` (`Attachment` policy).
pub async fn attachments_granting(req: &Req<'_>, ids: &[i64], user: i64, right: &str) -> Result<HashSet<i64>, Fallback> {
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

/// `context.class.name.tableize`: `underscore` then ActiveSupport's
/// plural rules for the endings a Canvas class name has.
fn tableize(class: &str) -> String {
    let word = crate::inflector::underscore(class);
    let consonant_y = word.strip_suffix('y').filter(|w| !w.ends_with(['a', 'e', 'i', 'o', 'u']));
    if let Some(stem) = consonant_y {
        format!("{stem}ies")
    } else if word.ends_with(['s', 'x']) || word.ends_with("ch") || word.ends_with("sh") {
        if word.ends_with('s') && !word.ends_with("ss") {
            word
        } else {
            format!("{word}es")
        }
    } else {
        format!("{word}s")
    }
}

/// The `ArgumentError` Nokogiri raises when a parse passes Gumbo's limits,
/// the only error the sanitizers and a bare fragment parse return.
pub fn gumbo_limit(u: canvas_a11y::Unsupported) -> Fallback {
    html_error(u, "Nokogiri HTML5 fragment parse")
}

/// [`html_error`] behind `validate_is_parsable!`, which re-raises the parse's
/// `ArgumentError` as `Api::Html::UnparsableContentError`.
fn unparsable(u: canvas_a11y::Unsupported, reason: &'static str) -> Fallback {
    match u.rails_raises() {
        Some(("ArgumentError", m)) => {
            Fallback::raised("Api::Html::UnparsableContentError", format!("{m} caused by {m}"))
        }
        _ => html_error(u, reason),
    }
}

/// Every server rewrite supplies a signer and UUID generator, accepts
/// equations and media anchors, and looks up files with Switchman. The
/// remaining HTML errors are parser limits and Ruby exceptions.
pub fn html_error(u: canvas_a11y::Unsupported, reason: &'static str) -> Fallback {
    if let Some((class, message)) = u.rails_raises() {
        return Fallback::raised(class, message.to_string());
    }
    match u.0 {
        // HtmlFixer's rescue logs rule.class.id for a missing rule.
        "unknown-rule" => Fallback::raised("NoMethodError", "undefined method 'id' for class NilClass".into()),
        "undefined method 'request_uri' for an instance of URI::Generic" => Fallback::raised("NoMethodError", u.0.into()),
        _ => unreachable!("server {reason} violated its rewrite preconditions: {}", u.0),
    }
}

/// `Sanitize.clean(html, CanvasSanitize::SANITIZE)`.
pub fn sanitize(html: &str) -> Result<String, Fallback> {
    canvas_a11y::sanitize::clean_canvas(html).map_err(gumbo_limit)
}

/// `Sanitize.clean(html, DiscussionEntry.sanitize_config)`: strips `id`
/// everywhere except `a.instructure_inline_media_comment`.
pub fn sanitize_entry(html: &str) -> Result<String, Fallback> {
    canvas_a11y::sanitize::clean_discussion_entry(html).map_err(gumbo_limit)
}

/// `Sanitize.clean(html)` with `Sanitize::Config::DEFAULT` (text only).
pub fn sanitize_default(html: &str) -> Result<String, Fallback> {
    canvas_a11y::sanitize::clean_default(html).map_err(gumbo_limit)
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
