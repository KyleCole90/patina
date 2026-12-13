//! What the layout knows about a request before any action runs: the user,
//! the domain root account, their flags and roles, and the request's host.
//! [`Shell::load`] refuses (`Fallback`) any request whose layout depends on
//! state the port doesn't model, so a page Rust renders is a page Rails
//! would render the same way.

use std::collections::HashMap;

use canvas_db::accounts::{self, Layout};
use canvas_db::feature_flags::ContextRef;
use canvas_db::unported;
use canvas_db::users::{self, Profile};
use canvas_flags::{Env, Lookup, Target};
use canvas_policy::facts::{EnrollmentType, Facts, Settings};
use canvas_policy::ids::{AccountId, UserId};
use canvas_policy::load::{Scope, load};

use super::Req;
use crate::api::Fallback;

pub struct Shell {
    pub user: Profile,
    pub email: Option<String>,
    pub prefs: Settings,
    pub root: Layout,
    pub root_settings: Settings,
    pub site_admin: i64,
    /// The default shard's id: global ids are `shard * 10^13 + id`.
    pub shard: i64,
    pub facts: Facts,
    /// `request.host_with_port` and `request.base_url`.
    pub host: String,
    pub base_url: String,
    /// `request.fullpath`.
    pub fullpath: String,
    /// `HostUrl.default_host` (also `file_host` and `context_host`):
    /// `X-Canvas-Test-Host`, else `config/domain.yml`'s test domain.
    pub default_host: String,
    /// `AvatarHelper#avatar_url_for_user` (or `User.avatar_fallback_url` when avatars are off).
    pub avatar_url: String,
    /// `AvatarHelper.avatars_enabled_for_user?` (`root.service_enabled?(:avatars)`).
    pub avatars_enabled: bool,
    /// `user.avatar_image_url.nil?`, emitted in `ENV.current_user` when `avatars_enabled`.
    pub avatar_is_fallback: bool,
    flags: HashMap<(Owner, &'static str), bool>,
    /// `JS_ENV_BRAND_ACCOUNT_FEATURES` on `BrandAccountChainResolver`'s account,
    /// set when an account below the root overrides one of them. Pages with a
    /// course, account or group context read their own account instead.
    pub brand_flags: Option<HashMap<&'static str, bool>>,
    /// `active_brand_config`: the root account's compiled brand config or a
    /// theme editor preview; `None` for the default theme.
    pub brand: Option<super::brand::ActiveBrand>,
    /// `session.has_key?(:brand_config)`: the theme editor preview notice.
    pub brand_preview: bool,
    /// `!service_enabled?(:google_docs_previews)`: `INST.disableGooglePreviews`.
    pub google_previews_disabled: bool,
    /// `JS_ENV_ROOT_ACCOUNT_SERVICES`: `service_enabled?(:account_survey_notifications)`.
    pub survey_notifications: bool,
    /// `Account.site_admin.lookup_feature_flag("use_dyslexic_font")` on the
    /// user, as `can_see_dyslexic_font_feature_flag?` reads it.
    pub can_see_dyslexic: bool,
    /// `User#current_active_groups?`: shows the Groups link in global nav.
    pub has_groups: bool,
    /// `Account#open_registration?`: `settings[:open_registration] && canvas_authentication?`.
    pub open_registration: bool,
    /// `ApplicationHelper#help_link_name`.
    pub help_link_name: String,
    /// `I18n.locale` once the localizer ran ([`super::locale::infer`]):
    /// `en` unless the handler set [`crate::ctx::Ctx::localized`].
    pub locale: String,
    /// The home crumb's locale: the localizer's pass before `get_context`.
    pub crumb_locale: String,
    /// `ApplicationHelper#help_link_icon`, one of [`HELP_ICONS`].
    pub help_link_icon: &'static str,
    /// Every active LTI tool; [`super::context`] reads their tabs.
    pub tools: Vec<canvas_db::nav_tabs::NavTool>,
    /// `k5_user?` and `use_classic_font?` (`K5::UserService`). Only
    /// [`Shell::load_k5`] returns a shell where `k5_user` is true.
    pub k5_user: bool,
    pub k5_classic_font: bool,
    /// `k5_disabled? && k5_user?(check_disabled: false)`.
    pub k5_disabled_user: bool,
    /// Resolved IANA timezone name for `Time.zone` (`ENV.TIMEZONE`), e.g. `"Etc/UTC"`.
    pub time_zone: String,
    /// `@real_current_user` when it isn't `@current_user`.
    pub masquerade: Option<Masquerade>,
    /// Nobody is logged in ([`Shell::load_anonymous`]): `user` is a
    /// placeholder, and the layout and `ENV` leave out the user.
    pub anonymous: bool,
    /// `external_tools/_global_nav_menu_items`: the root account's
    /// `global_navigation` tools this user sees.
    pub global_nav_tools: Vec<GlobalNavTool>,
    /// A `global_navigation` tool has `required_permissions`, checked on the
    /// domain root account: a page with another `@context` checks them there
    /// ([`Shell::global_nav_for`]).
    pub global_nav_needs_root_context: bool,
    /// The tools the visibility check kept, each with its
    /// `required_permissions`, for [`Shell::global_nav_for`].
    pub global_nav_candidates: Vec<(GlobalNavTool, Option<Vec<String>>)>,
    /// The tools for a page whose `@context` is the viewer (`user_current_context`),
    /// when [`Shell::global_nav_needs_root_context`].
    pub global_nav_user_tools: Option<Vec<GlobalNavTool>>,
    /// `UserProfile#insert_lti_tool_tabs`: the root's `user_navigation`
    /// tools this user sees on the profile's tabs.
    pub user_nav_tools: Vec<super::nav::ToolTab>,
    pub user_nav_links: Vec<super::nav::Tab>,
    /// `User#get_preference(:visited_tabs)` (`ENV.current_user_visited_tabs`).
    pub visited_tabs: Option<Vec<String>>,
    /// Effect of `use_classic_font?` calling `observed_users(@current_user, session)`
    /// on a non-course page for an observer whose action didn't already run it.
    pub outside_course_observer: Option<OutsideCourseObserver>,
    /// `csp_enforced?` on `brand_config_account` (used when the page has no context).
    pub root_csp: Option<super::csp::Policy>,
}

/// What `use_classic_font?` computes outside a course for an observer.
pub struct OutsideCourseObserver {
    /// `k5_user?` after `@selected_observed_user` is set (for `_new_nav_header`).
    pub k5_user: bool,
    /// `use_classic_font?` (`ENV.USE_CLASSIC_FONT`).
    pub k5_classic_font: bool,
    /// `k5_observed_user_for_<me>` cookie to delete if `selected == users.first`
    /// and the cookie was sent by the client.
    pub clear_cookie_name: Option<String>,
}

/// One entry of `external_tools/_global_nav_menu_items`, its strings
/// already HTML-escaped the way ERB escapes them.
#[derive(Clone, Debug, serde::Serialize)]
pub struct GlobalNavTool {
    pub id: i64,
    pub tool_id: String,
    pub path: String,
    pub label: String,
    pub name: String,
    pub svg_path: Option<String>,
    pub icon_url: String,
    pub new_tab: bool,
    /// `current_page?(tool_path)`.
    pub active: bool,
}

/// What the layout shows while `@real_current_user` acts as `@current_user`.
pub struct Masquerade {
    pub real_user_id: i64,
    /// `@real_current_user != @current_user`: the bar and body classes.
    pub acting: bool,
    /// `@current_user.fake_student?`, with `@current_user.all_courses.first`.
    pub student_view_course: Option<i64>,
}

/// Whose flag: `Account.site_admin`, `@domain_root_account`, or `@current_user`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Owner {
    SiteAdmin,
    Root,
    User,
}

/// `JS_ENV_SITE_ADMIN_FEATURES`, in order.
pub const SITE_ADMIN_FEATURES: &[&str] = &[
    "account_level_blackout_dates", "assignment_edit_placement_not_on_announcements",
    "a11y_checker_ga2_features", "block_content_editor_toolbar_reorder", "commons_new_quizzes",
    "courses_popout_sisid", "create_external_apps_side_tray_overrides",
    "dashboard_graphql_integration", "developer_key_user_agent_alert",
    "disallow_threaded_replies_fix_alert", "disallow_threaded_replies_manage",
    "discussion_ai_survey_link", "discussion_checkpoints", "discussion_permalink",
    "enhanced_course_creation_account_fetching", "explicit_latex_typesetting",
    "feature_flag_ui_sorting", "files_a11y_rewrite", "files_a11y_rewrite_toggle",
    "files_a11y_folder_duplicates", "horizon_course_setting", "instui_for_import_page",
    "instui_header", "media_links_use_attachment_id", "multiselect_gradebook_filters",
    "new_quizzes_media_type", "new_quizzes_navigation_updates", "permanent_page_links",
    "rce_a11y_resize", "rce_find_replace", "render_both_to_do_lists",
    "scheduled_feedback_releases", "speedgrader_studio_media_capture", "validate_call_to_action",
    "block_content_editor_ai_alt_text", "ux_list_concluded_courses_in_bp",
];

/// `JS_ENV_ROOT_ACCOUNT_FEATURES`, in order.
pub const ROOT_ACCOUNT_FEATURES: &[&str] = &[
    "accessibility_automatic_scanning", "account_level_mastery_scales",
    "ams_root_account_integration", "ams_advanced_content_organization",
    "buttons_and_icons_root_account", "canvas_apps_sub_account_access", "cookie_consent_necessary",
    "course_pace_allow_bulk_pace_assign", "course_pace_download_document",
    "course_pace_draft_state", "course_pace_pacing_status_labels",
    "course_pace_pacing_with_mastery_paths", "course_pace_time_selection",
    "course_pace_weighted_assignments", "course_paces_skip_selected_days",
    "create_course_subaccount_picker", "disable_iframe_sandbox_file_show",
    "extended_submission_state", "file_verifiers_for_quiz_links", "grading_rubrics_pagination",
    "institutional_tags", "instui_nav", "login_registration_ui_identity", "lock_lti_registrations",
    "lti_apps_page_instructors", "lti_asset_processor", "lti_asset_processor_discussions",
    "lti_deactivate_registrations", "lti_link_to_apps_from_developer_keys",
    "lti_registrations_next", "lti_registrations_templates", "lti_registrations_usage_data",
    "lti_registrations_usage_data_dev", "lti_registrations_usage_data_low_usage",
    "lti_registrations_usage_tab", "lti_toggle_placements", "substitution_variable_display",
    "mobile_offline_mode", "modules_requirements_allow_percentage", "nav_menu_links",
    "non_scoring_rubrics", "pendo_extended", "product_tours", "rce_asr_captioning_improvements",
    "rce_lite_enabled_speedgrader_comments", "rce_transform_loaded_content",
    "react_discussions_post", "restrict_student_access", "rubric_criterion_range",
    "scheduled_page_publication", "send_usage_metrics", "send_usage_metrics_after_consent",
    "top_navigation_placement", "youtube_migration", "educator_dashboard", "widget_dashboard",
    "default_discussion_options", "course_navigation_and_feature_options_permissions",
];

/// `JS_ENV_BRAND_ACCOUNT_FEATURES`, read on the brand account (the root here).
pub const BRAND_ACCOUNT_FEATURES: &[&str] = &["discussion_checkpoints", "embedded_release_notes"];

/// Flags the layout reads outside `FEATURES`.
const OTHER_SITE_ADMIN_FLAGS: &[&str] = &["confetti_branding"];
const OTHER_ROOT_FLAGS: &[&str] = &[
    "k12", "ada_chatbot", "discussions_reporting", "new_user_tutorial", "full_width_everywhere",
    "responsive_student_grades_page", "eportfolio_deprecation_notice", "javascript_csp",
    "immersive_reader_wiki_pages",
];
const USER_FLAGS: &[&str] = &[
    "high_contrast", "use_dyslexic_font", "auto_show_cc", "disable_celebrations",
    "disable_keyboard_shortcuts", "disable_alert_timeouts", "underline_all_links",
    "user_immersive_reader_wiki_pages",
];

/// `users.preferences` keys whose every value the port renders (or that do not
/// affect the shared page layout shell).
const KNOWN_PREFERENCES: &[&str] = &[
    "send_scores_in_emails", "fake_student", "read_notification_privacy_info", "accepted_terms", "disable_inbox",
    "dashboard_view", "hide_dashcard_color_overlays", "recent_activity_dashboard",
    "course_nicknames", "dashboard_positions", "custom_colors",
    "selected_calendar_contexts", "viewed_auto_subscribed_account_calendars",
    "account_calendar_events_seen", "enabled_account_calendars",
    "widget_dashboard_user_preference", "widget_dashboard_config",
    "gradebook_version", "gradebook_settings", "gradebook_column_order",
    "gradebook_column_size", "course_grades_assignment_order",
    "files_ui_version", "enable_speedgrader_grade_by_question",
    "discussions_splitscreen_view", "inbox_labels",
    "learning_mastery_gradebook_settings", "learner_dashboard_tab_selection",
    "create_announcements_unlocked", "show_bouncing_channel_message", "educator_dashboard_config",
    "elementary_dashboard_disabled", "collapse_global_nav", "collapse_course_nav",
    "split_screen_view_deeply_nested_alert", "send_scores_in_emails_override",
    // read only by the wiki pages under the block editor
    "text_editor_preference",
    "unread_submission_annotations", "unread_rubric_comments", "manual_mark_as_read",
    // read only by the modules dialog and the tutorial API, which resolve them
    "module_links_default_new_tab", "new_user_tutorial_statuses", "visited_tabs",
];

/// `params` that switch layout modes the port doesn't render.
const UNPORTED_PARAMS: &[&str] = &[
    "content_only", "hide_global_nav", "session_timezone", "global_includes",
    "no_avatar_fallback", "embed",
];

/// The icons `_new_nav_header` renders from `shared/svg` partials.
pub const HELP_ICONS: &[&str] = &["help", "information", "folder", "cog", "lifepreserver"];

/// The root account settings every layout reads: `help_link_name` and
/// `help_link_icon` (a setting or the default; the nav header renders a
/// partial for these icons, `svg_icon` otherwise). `horizon_account_ids`
/// (the career redirects) isn't modeled here.
fn layout_root_settings(
    root_settings: &Settings,
    locale: &str,
    career_checked: bool,
) -> Result<(String, &'static str), Fallback> {
    const UNMODELED: Fallback = Fallback("root account setting");
    if !career_checked && root_settings.truthy("horizon_account_ids") {
        return Err(UNMODELED);
    }
    let name = match root_settings.get("help_link_name") {
        None => crate::i18n::t_inferred(locale, "Help", &[]),
        Some(v) => v.as_str().ok_or(UNMODELED)?.to_string(),
    };
    let icon = match root_settings.get("help_link_icon") {
        None => "help",
        Some(v) => HELP_ICONS.iter().copied().find(|&i| v.as_str() == Some(i)).ok_or(UNMODELED)?,
    };
    Ok((name, icon))
}

impl Shell {
    /// `AvatarHelper#avatar_url_for_user` for the viewer or the owner of a displayed profile.
    pub(crate) async fn avatar_url_for(
        req: &Req,
        root: &Layout,
        root_settings: &Settings,
        avatars_enabled: bool,
        user: &Profile,
        email: Option<&str>,
    ) -> Result<String, Fallback> {
        let pool = req.ctx.app.db.default_pool();
        let me = user.id;
        let default_avatar = match &req.cdn_host {
            Some(cdn) => format!("{}://{cdn}/images/messages/avatar-50.png", req.scheme),
            None => format!("{}/images/messages/avatar-50.png", req.base_url()),
        };
        Ok(if !avatars_enabled {
            default_avatar
        } else {
            let avatar_setting = match root_settings.get("avatars") {
                None => "enabled",
                Some(v) => v
                    .as_str()
                    .filter(|s| matches!(*s, "enabled" | "enabled_pending" | "sis_only" | "disabled"))
                    .ok_or(Fallback("root account setting"))?,
            };
            if avatar_setting == "disabled" {
                default_avatar
            } else {
                let info = users::avatar_info(pool, me).await?.ok_or(Fallback::NOT_FOUND)?;
                let approved = info.avatar_state.as_deref() == Some("approved");
                let use_stored = avatar_setting == "enabled"
                    || (avatar_setting == "enabled_pending" && approved)
                    || avatar_setting == "sis_only";
                let stored = use_stored
                    .then(|| user.avatar_image_url.as_deref().filter(|s| !s.is_empty()))
                    .flatten();
                if let Some(img) = stored {
                    // `avatar_location`
                    let img = if matches!(info.avatar_image_source.as_deref(), Some("attachment" | "external"))
                        && crate::routes::users::profile_api::file_association_access_any_ctx(&req.ctx, me).await?
                    {
                        canvas_serializers::avatar::avatar_location(me, img).unwrap_or_else(|| img.to_string())
                    } else {
                        img.to_string()
                    };
                    // `avatar_url_for_user`: a thumbnail on the root account's own
                    // domain (`Account.find_by_domain`: `Account.default` for
                    // `HostUrl.default_host`) loads from the request's
                    let default_host = req.test_host.as_deref().unwrap_or("localhost");
                    let same_domain_path = match img.strip_prefix("http://").or_else(|| img.strip_prefix("https://")) {
                        Some(rest) => match rest.split_once('/') {
                            Some((host, p)) if !host.is_empty() && host == default_host && p.len() > "images/thumbnails/".len() && p.starts_with("images/thumbnails/") && !p.contains('\n') => {
                                let default_id = canvas_db::accounts::special(pool, "default").await?.map(|a| a.id);
                                (default_id == Some(root.id)).then(|| format!("/{p}"))
                            }
                            _ => None,
                        },
                        None => None,
                    };
                    match same_domain_path {
                        Some(p) => format!("{}{p}", req.base_url()),
                        None if img.starts_with("http://") || img.starts_with("https://") => img,
                        None => format!("{}{img}", req.base_url()),
                    }
                } else if avatar_setting == "enabled"
                    && info.avatar_image_source.as_deref() == Some("gravatar")
                {
                    canvas_serializers::avatar::gravatar_url(email, 50, Some(&default_avatar), &req.base_url())
                } else {
                    default_avatar
                }
            }
        })
    }

    /// `ApplicationHelper#dashboard_url`: the root account's `dashboard_url`
    /// setting when present (`custom_dashboard_url`, with the current user's
    /// id), else the root path.
    pub fn dashboard_url(&self) -> Result<String, Fallback> {
        let custom = match self.root_settings.get("dashboard_url") {
            None => None,
            Some(v) => match v.as_str() {
                Some(s) if s.trim().is_empty() => None,
                Some(s) => Some(s),
                // `url += "..."` on a non-string raises
                None => return Err(Fallback("dashboard_url setting not a string")),
            },
        };
        Ok(match custom {
            None => format!("{}/", self.base_url),
            Some(url) if self.anonymous => url.to_string(),
            Some(url) => format!("{url}?current_user_id={}", self.user.id),
        })
    }

    fn global_nav_perms_of(candidates: &[(GlobalNavTool, Option<Vec<String>>)]) -> Vec<&str> {
        let mut perms: Vec<&str> = vec![];
        for p in candidates.iter().flat_map(|x| x.1.iter().flatten()) {
            if !perms.contains(&p.as_str()) {
                perms.push(p);
            }
        }
        perms
    }

    /// The permissions `global_navigation` tools require on `@context`
    /// (`global_navigation_permissions_to_check`), as rights of model `M`.
    pub fn global_nav_rights<M: canvas_policy::Model>(&self) -> Vec<&'static str> {
        Self::global_nav_perms_of(&self.global_nav_candidates).into_iter().filter_map(M::right).collect()
    }

    /// `filtered_global_navigation_tools` with `granted` answering
    /// `@context.grants_right?` for a permission name.
    pub fn global_nav_for(&self, granted: impl Fn(&str) -> bool) -> Vec<GlobalNavTool> {
        self.global_nav_candidates
            .iter()
            .filter(|(_, required)| required.as_ref().is_none_or(|r| r.iter().all(|p| granted(p))))
            .map(|(t, _)| t.clone())
            .collect()
    }

    /// `Time.zone` for this request.
    pub fn zone(&self) -> Result<crate::routes::calendar::tz::CalTz, Fallback> {
        crate::routes::calendar::tz::CalTz::resolve(Some(&self.time_zone))
    }

    /// For a page that still formats its times in UTC: refuses any other
    /// `Time.zone`.
    pub fn utc_only(&self) -> Result<(), Fallback> {
        if self.time_zone == "Etc/UTC" {
            Ok(())
        } else {
            Err(Fallback("page formats times in UTC, Time.zone isn't"))
        }
    }

    /// Refuses K-5 users: their layout differs from the classic one.
    pub async fn load(req: &Req) -> Result<Shell, Fallback> {
        let shell = Self::load_k5(req).await?;
        if shell.k5_user {
            return Err(Fallback("k5 user"));
        }
        Ok(shell)
    }

    /// After the controller has handled the Canvas Career redirect.
    pub(crate) async fn load_after_career(req: &Req) -> Result<Shell, Fallback> {
        let allow = Allow { career_checked: true, ..Allow::default() };
        let shell = Self::load_inner(req, false, None, None, false, allow).await?;
        if shell.k5_user {
            return Err(Fallback("k5 user"));
        }
        Ok(shell)
    }

    /// Like [`Shell::load`] for actions that handle `?embed=true` (`mobile_embed` layout).
    pub async fn load_allow_embed(req: &Req) -> Result<Shell, Fallback> {
        let shell = Self::load_inner(req, false, None, None, true, Allow::default()).await?;
        if shell.k5_user {
            return Err(Fallback("k5 user"));
        }
        Ok(shell)
    }

    /// Like [`Shell::load`] but also for K-5 users; the page must render
    /// what `k5_user?` changes.
    pub async fn load_k5(req: &Req) -> Result<Shell, Fallback> {
        Self::load_inner(req, false, None, None, false, Allow::default()).await
    }

    /// Like [`Shell::load_k5`] for pages that handle observers with
    /// `UserObservationLink`s (`GET /` and K-5 subject `GET /courses/:id`).
    pub async fn load_k5_observed(
        req: &Req,
        course_id: Option<i64>,
        cookie_hdr: Option<&str>,
    ) -> Result<Shell, Fallback> {
        Self::load_inner(req, true, course_id, cookie_hdr, false, Allow::default()).await
    }

    /// [`Shell::load_k5_observed`] that also allows `course_nicknames` rows,
    /// for `courses#show`, which shows the nickname.
    pub async fn load_k5_observed_nicknames(
        req: &Req,
        course_id: Option<i64>,
        cookie_hdr: Option<&str>,
    ) -> Result<Shell, Fallback> {
        Self::load_inner(req, true, course_id, cookie_hdr, false, Allow { course_nicknames: true, ..Allow::default() }).await
    }

    /// [`Shell::load_k5_observed_nicknames`] that also ignores `?embed=`, for
    /// an action that renders its usual layout with it (`courses#show`;
    /// `in_mobile_webview?` has no callers).
    pub async fn load_k5_observed_nicknames_embed(
        req: &Req,
        course_id: Option<i64>,
        cookie_hdr: Option<&str>,
    ) -> Result<Shell, Fallback> {
        Self::load_inner(req, true, course_id, cookie_hdr, true, Allow { course_nicknames: true, ..Allow::default() }).await
    }

    /// Like [`Shell::load_k5`] for pages that read the root's
    /// `allowed_services` themselves (the account settings page).
    pub async fn load_k5_any_services(req: &Req) -> Result<Shell, Fallback> {
        Self::load_inner(req, false, None, None, false, Allow { root_services: true, ..Allow::default() }).await
    }

    /// Like [`Shell::load_k5`] for pages that read `course_nicknames`
    /// preference rows themselves (`courses#index`).
    pub async fn load_k5_nicknames(req: &Req) -> Result<Shell, Fallback> {
        Self::load_inner(req, false, None, None, false, Allow { course_nicknames: true, ..Allow::default() }).await
    }

    /// Like [`Shell::load_k5`] for course pages that add `ENV.csp`
    /// themselves ([`super::csp::course_policy`]).
    pub async fn load_k5_csp(req: &Req) -> Result<Shell, Fallback> {
        Self::load_k5(req).await
    }

    /// Like [`Shell::load`] for a `borderless_lti` page.
    pub async fn load_borderless(req: &Req) -> Result<Shell, Fallback> {
        let shell = Self::load_inner(req, false, None, None, false, Allow::default()).await?;
        if shell.k5_user {
            return Err(Fallback("k5 user"));
        }
        Ok(shell)
    }

    async fn load_inner(
        req: &Req,
        allow_observer_links: bool,
        observed_course_id: Option<i64>,
        cookie_hdr: Option<&str>,
        allow_embed: bool,
        allow: Allow,
    ) -> Result<Shell, Fallback> {
        let ctx = &req.ctx;
        let login = ctx.login.as_ref().ok_or(Fallback("page without a login"))?;
        // a flash is rendered by `layout::render` and swept by `serve`
        if ctx.session.as_ref().is_some_and(|s| s.page_state_besides_flash_and_brand || s.require_terms) {
            return Err(Fallback("session state"));
        }
        if UNPORTED_PARAMS
            .iter()
            .any(|p| !(allow_embed && *p == "embed") && req.params.get(p).is_some())
        {
            return Err(Fallback("layout param"));
        }
        let pool = ctx.app.db.default_pool();
        let me = login.user.id;

        let mut masquerade = None;
        if let Some(real) = login.real.as_ref() {
            let (prefs, has_student_view) = canvas_db::chrome_counts::fake_student_facts(pool, me).await?;
            let student_view_course = if has_student_view && Settings::parse(prefs.as_deref()).truthy("fake_student") {
                match canvas_db::auth_rows::all_course_ids(pool, me).await?.as_slice() {
                    [c] => Some(*c),
                    _ => return Err(Fallback("student view user course")),
                }
            } else {
                None
            };
            masquerade = Some(Masquerade { real_user_id: real.user.id, acting: real.user.id != me, student_view_course });
        }
        // `not_fake_student_user` picks the locale and time zone
        let locale_user = match &masquerade {
            Some(Masquerade { real_user_id, student_view_course: Some(_), .. }) => *real_user_id,
            _ => me,
        };
        let mut user = users::profile(pool, me).await?.ok_or(Fallback::NOT_FOUND)?;
        let tz_user = if locale_user == me {
            None
        } else {
            Some(users::profile(pool, locale_user).await?.ok_or(Fallback::NOT_FOUND)?)
        };
        let tz_user = tz_user.as_ref().unwrap_or(&user);
        if user.uuid.is_none() {
            return Err(Fallback("user without a uuid"));
        }
        let root = accounts::layout(pool, ctx.domain_root_account.id)
            .await?
            .ok_or(Fallback::NOT_FOUND)?;
        let root_settings = Settings::parse(root.settings.as_deref());
        // `set_time_zone`: the user's zone, else the root's
        let time_zone = match tz_user.time_zone.as_deref().and_then(crate::time_parse::known_zone) {
            Some(z) => z.iana,
            None => crate::time_parse::account_zone(root.default_time_zone.as_deref()).iana,
        };
        if !allow.root_services && !root_services_supported(root.allowed_services.as_deref()) {
            return Err(Fallback("root locale or services"));
        }
        let inferred = super::locale::infer(
            req,
            Some((locale_user, tz_user.locale.as_deref(), tz_user.browser_locale.as_deref())),
            root.default_locale.as_deref(),
        )
        .await?;
        let locale = page_locale(req, inferred.locale)?;
        let crumb_locale = page_locale(req, inferred.crumb_locale)?;
        if let Some(l) = inferred.save_browser_locale {
            // write-safety: Rails' rerun finds browser_locale already set
            if !users::set_browser_locale(pool, locale_user, &l, ctx.clock.now_naive()).await? {
                return Err(Fallback("browser_locale save with callbacks"));
            }
            // the save may have renamed the user
            user = users::profile(pool, me).await?.ok_or(Fallback::NOT_FOUND)?;
        }
        let mut prefs = Settings::parse(user.preferences.as_deref());
        if let Some(k) = prefs.keys().into_iter().find(|k| !KNOWN_PREFERENCES.contains(&k.as_str())) {
            tracing::info!(preference = k, "unported user preference");
            return Err(Fallback("user preferences"));
        }
        if prefs.str("files_ui_version") == Some(":external") {
            let ext = unported::preference_value(pool, me, "files_ui_version").await?;
            prefs = replace_external_pref(user.preferences.as_deref(), "files_ui_version", ext.as_deref())
                .ok_or(Fallback("external files_ui_version yaml"))?;
        }
        let visited_tabs = resolve_visited_tabs(pool, me, user.preferences.as_deref()).await?;
        let (help_link_name, help_link_icon) = layout_root_settings(&root_settings, &locale, allow.career_checked)?;
        let open_registration = root_settings.truthy("open_registration")
            && canvas_db::nav_tabs::has_canvas_auth_provider(pool, root.id).await?;
        let k5_association = unported::k5_user_association(pool, me).await?;
        if unported::user_preference_values_besides(pool, me, allow.course_nicknames).await? {
            return Err(Fallback("user_preference_values"));
        }
        let has_groups = unported::has_current_active_groups(pool, me, ctx.clock.now_naive()).await?;
        // every active tool; each place that renders a placement reads the
        // ones its context chain sees
        let tools = canvas_db::nav_tabs::active_tools(pool).await?;
        let site_admin = site_admin_id(req).await?;
        let shard = canvas_db::default_shard_id(pool).await?;

        let facts = load(
            pool,
            &Scope {
                users: vec![UserId(me)],
                accounts: vec![AccountId(root.id), AccountId(site_admin)],
                courses: vec![],
            },
        )
        .await?;

        let env = Env {
            pool,
            registry: &ctx.app.flags,
            site_admin_id: Some(site_admin),
            domain_root_account_id: Some(root.id),
            local: ctx.app.test_mode,
        };
        let mut flags = HashMap::new();
        let targets = [
            (Owner::SiteAdmin, ContextRef::Account(site_admin), [SITE_ADMIN_FEATURES, OTHER_SITE_ADMIN_FLAGS].concat()),
            (Owner::Root, ContextRef::Account(root.id), [ROOT_ACCOUNT_FEATURES, BRAND_ACCOUNT_FEATURES, OTHER_ROOT_FLAGS].concat()),
            (Owner::User, ContextRef::User(me), USER_FLAGS.to_vec()),
        ];
        let mut user_target = None;
        for (owner, context, names) in targets {
            let target = Target::existing(&env, context).await?;
            for name in names {
                flags.insert((owner, name), env.feature_enabled(&target, name).await?);
            }
            if owner == Owner::User {
                user_target = Some(target);
            }
        }
        let session_brand = ctx.session.as_ref().and_then(|s| s.brand_config.clone());
        let brand_preview = session_brand.is_some();
        let mut brand = super::brand::resolve(
            pool,
            root.id,
            session_brand.as_ref().map(|m| m.as_deref()),
            flags[&(Owner::User, "high_contrast")],
        )
        .await?;
        if brand.is_none() && !flags[&(Owner::User, "high_contrast")] && flags[&(Owner::Root, "k12")] {
            brand = Some(super::brand::k12(pool).await?);
        }
        // `brand_config_account`: `any_brand_config` and `javascript_csp` are
        // false, so a subaccount of `root` differs from `root` only if one of
        // `BRAND_ACCOUNT_FEATURES` differs on it. Accounts outside `root` are
        // ignored by `BrandAccountChainResolver`.
        let mut brand_varies = false;
        for &(u, a, _) in &facts.user_accounts {
            if u != UserId(me) || a == AccountId(root.id) || brand_varies {
                continue;
            }
            let acc_root = match facts.accounts.get(&a) {
                Some(acc) => acc.root.map(|r| r.0),
                None => canvas_db::nav_tabs::account(pool, a.0).await?.and_then(|acc| acc.root_account_id),
            };
            if acc_root != Some(root.id) {
                continue;
            }
            let Some(target) = Target::load(&env, ContextRef::Account(a.0)).await? else {
                return Err(Fallback("brand account below the root"));
            };
            for &name in BRAND_ACCOUNT_FEATURES {
                if env.feature_enabled(&target, name).await? != flags[&(Owner::Root, name)] {
                    brand_varies = true;
                }
            }
        }
        let brand_flags = if brand_varies {
            let brand = resolve_brand_account(pool, me, root.id).await?;
            let target = Target::load(&env, ContextRef::Account(brand))
                .await?
                .ok_or(Fallback("brand account below the root"))?;
            let mut m = HashMap::new();
            for &name in BRAND_ACCOUNT_FEATURES {
                m.insert(name, env.feature_enabled(&target, name).await?);
            }
            Some(m)
        } else {
            None
        };
        let user_target = user_target.expect("loaded above");
        let site_admin_reader = env.site_admin_reader(Some(me)).await?;
        let dyslexic = env
            .lookup(
                &user_target,
                "use_dyslexic_font",
                Lookup { override_hidden: site_admin_reader, hide_shadowed: !site_admin_reader, ..Default::default() },
            )
            .await?;
        // `js_env`'s `use_dyslexic_font` also needs `!mobile_device?`
        let can_see_dyslexic =
            dyslexic.is_some_and(|f| !(f.enabled() && f.locked(ContextRef::User(me)))) && !super::mobile_device(req);

        let email = users::email(pool, me).await?;
        let avatars_enabled = root_service_enabled(root.allowed_services.as_deref(), "avatars");
        let avatar_is_fallback = user.avatar_image_url.is_none();
        let avatar_url = Self::avatar_url_for(req, &root, &root_settings, avatars_enabled, &user, email.as_deref()).await?;
        let google_previews_disabled = !root_service_enabled(root.allowed_services.as_deref(), "google_docs_previews");
        let survey_notifications = root_service_enabled(root.allowed_services.as_deref(), "account_survey_notifications");
        let mut shell = Shell {
            user,
            email,
            prefs,
            root_settings,
            site_admin,
            shard,
            facts,
            base_url: req.base_url(),
            fullpath: req.fullpath.clone(),
            default_host: req.test_host.clone().unwrap_or_else(|| "localhost".into()),
            avatar_url,
            avatars_enabled,
            avatar_is_fallback,
            host: req.host.clone(),
            root,
            flags,
            brand_flags,
            brand,
            brand_preview,
            google_previews_disabled,
            survey_notifications,
            can_see_dyslexic,
            has_groups,
            open_registration,
            help_link_name,
            help_link_icon,
            locale,
            crumb_locale,
            tools,
            k5_user: false,
            k5_classic_font: false,
            k5_disabled_user: false,
            time_zone,
            masquerade,
            anonymous: false,
            global_nav_tools: vec![],
            global_nav_needs_root_context: false,
            global_nav_candidates: vec![],
            global_nav_user_tools: None,
            user_nav_tools: vec![],
            user_nav_links: vec![],
            visited_tabs,
            outside_course_observer: None,
            root_csp: None,
        };
        if shell.flag(Owner::Root, "javascript_csp") {
            let brand_acc = resolve_brand_account(pool, me, shell.root.id).await?;
            let chain = super::csp::chain_ids(pool, brand_acc).await?;
            shell.root_csp = super::csp::account_policy(pool, &shell, &chain, true).await?;
        }
        let candidates = global_nav_tools(req, &shell).await?;
        shell.global_nav_needs_root_context = candidates.iter().any(|(_, r)| r.is_some());
        let (granted, user_granted) = if shell.global_nav_needs_root_context {
            global_nav_grants(req, &shell, &candidates).await?
        } else {
            (HashMap::new(), HashMap::new())
        };
        shell.global_nav_candidates = candidates;
        shell.global_nav_tools = shell.global_nav_for(|p| granted.get(p).copied().unwrap_or(false));
        if shell.global_nav_needs_root_context {
            shell.global_nav_user_tools = Some(shell.global_nav_for(|p| user_granted.get(p).copied().unwrap_or(false)));
        }
        shell.user_nav_tools = user_nav_tools(req, &shell).await?;
        if shell.flag(Owner::Root, "nav_menu_links") {
            shell.user_nav_links = canvas_db::nav_tabs::account_menu_links(pool, &[shell.root.id], true).await?
                .into_iter().map(|(id, label, url)| super::nav::Tab::menu_link(id, &label, url)).collect();
        }
        let roles = shell.roles();
        let selected_observed_id = if allow_observer_links && roles.contains(&"observer") {
            shell
                .selected_observed_user_and_clear(pool, observed_course_id, cookie_hdr)
                .await?
                .0
        } else {
            None
        };
        let currently_observing = selected_observed_id.is_some_and(|oid| oid != me);
        if k5_association || currently_observing {
            let (k5, classic) = if currently_observing {
                shell
                    .k5_state_observed(pool, selected_observed_id.unwrap())
                    .await?
            } else {
                shell.k5_state(pool).await?
            };
            let can_disable =
                !currently_observing && roles.iter().any(|r| ["admin", "teacher"].contains(r));
            if can_disable && shell.prefs.truthy("elementary_dashboard_disabled") {
                shell.k5_disabled_user = k5;
            } else {
                (shell.k5_user, shell.k5_classic_font) = (k5, classic);
            }
        }
        // `use_classic_font?` (`ENV.USE_CLASSIC_FONT` outside a course) runs
        // `observed_users(@current_user, session)` for an observer: it sets
        // `@selected_observed_user` (read by `use_classic_font?` and later
        // `k5_user?` in `_new_nav_header`) and deletes the picker cookie when
        // `@selected_observed_user == users.first`. Compute it here before any
        // handler writes so `layout::render` can apply it only outside a course.
        if !allow_observer_links && roles.contains(&"observer") {
            let cookie_name = format!("k5_observed_user_for_{me}");
            let obs_hdr = req.ctx.observed_user_cookie_header.as_deref();
            let has_cookie = obs_hdr.is_some_and(|hdr| {
                hdr.split(';').any(|p| p.trim().split_once('=').is_some_and(|(k, _)| k.trim() == cookie_name))
            });
            let k5_lists = Self::load_k5_account_lists(pool).await?;
            if has_cookie || !k5_lists.0.is_empty() {
                let (sel_id, clear_cookie_name) = shell
                    .selected_observed_user_and_clear(pool, None, obs_hdr)
                    .await?;
                let (obs_k5, obs_classic) = if let Some(oid) = sel_id.filter(|&oid| oid != me) {
                    if k5_lists.0.is_empty() {
                        (false, false)
                    } else {
                        shell.k5_state_observed(pool, oid).await?
                    }
                } else {
                    (shell.k5_user, shell.k5_classic_font)
                };
                shell.outside_course_observer = Some(OutsideCourseObserver {
                    k5_user: obs_k5,
                    k5_classic_font: obs_classic,
                    clear_cookie_name,
                });
            }
        }
        super::layout::preflight(req, &shell).await?;
        Ok(shell)
    }

    /// The layout for nobody logged in, for an action that skips
    /// `require_user`: the domain root account's half of [`Shell::load`].
    pub async fn load_anonymous(req: &Req) -> Result<Shell, Fallback> {
        let ctx = &req.ctx;
        if ctx.login.is_some() {
            return Err(Fallback("anonymous layout with a login"));
        }
        if ctx.session.as_ref().is_some_and(|s| s.page_state_besides_flash_and_brand || s.require_terms) {
            return Err(Fallback("session state"));
        }
        if UNPORTED_PARAMS.iter().any(|p| req.params.get(p).is_some()) {
            return Err(Fallback("layout param"));
        }
        let pool = ctx.app.db.default_pool();
        let root = accounts::layout(pool, ctx.domain_root_account.id)
            .await?
            .ok_or(Fallback::NOT_FOUND)?;
        let root_settings = Settings::parse(root.settings.as_deref());
        if !root_services_supported(root.allowed_services.as_deref()) {
            return Err(Fallback("root locale or services"));
        }
        let time_zone = crate::time_parse::account_zone(root.default_time_zone.as_deref()).iana;
        // `infer_locale` without a user; nothing is saved
        let inferred = super::locale::infer(req, None, root.default_locale.as_deref()).await?;
        let locale = page_locale(req, inferred.locale)?;
        let crumb_locale = page_locale(req, inferred.crumb_locale)?;
        let (help_link_name, help_link_icon) = layout_root_settings(&root_settings, &locale, false)?;
        let open_registration = root_settings.truthy("open_registration")
            && canvas_db::nav_tabs::has_canvas_auth_provider(pool, root.id).await?;
        let tools = canvas_db::nav_tabs::active_tools(pool).await?;
        let site_admin = site_admin_id(req).await?;
        let shard = canvas_db::default_shard_id(pool).await?;
        let facts = load(
            pool,
            &Scope { users: vec![], accounts: vec![AccountId(root.id), AccountId(site_admin)], courses: vec![] },
        )
        .await?;
        let env = Env {
            pool,
            registry: &ctx.app.flags,
            site_admin_id: Some(site_admin),
            domain_root_account_id: Some(root.id),
            local: ctx.app.test_mode,
        };
        let mut flags = HashMap::new();
        let targets = [
            (Owner::SiteAdmin, ContextRef::Account(site_admin), [SITE_ADMIN_FEATURES, OTHER_SITE_ADMIN_FLAGS].concat()),
            (Owner::Root, ContextRef::Account(root.id), [ROOT_ACCOUNT_FEATURES, BRAND_ACCOUNT_FEATURES, OTHER_ROOT_FLAGS].concat()),
        ];
        for (owner, context, names) in targets {
            let target = Target::existing(&env, context).await?;
            for name in names {
                flags.insert((owner, name), env.feature_enabled(&target, name).await?);
            }
        }
        // `@current_user&.feature_enabled?` is nil
        for &name in USER_FLAGS {
            flags.insert((Owner::User, name), false);
        }
        let default_avatar = match &req.cdn_host {
            Some(cdn) => format!("{}://{cdn}/images/messages/avatar-50.png", req.scheme),
            None => format!("{}/images/messages/avatar-50.png", req.base_url()),
        };
        let user = Profile {
            id: 0,
            name: None,
            short_name: None,
            uuid: None,
            preferences: None,
            avatar_image_url: None,
            pronouns: None,
            locale: None,
            browser_locale: None,
            time_zone: None,
            features_used: None,
            created_at: chrono::DateTime::UNIX_EPOCH.naive_utc(),
        };
        let session_brand = ctx.session.as_ref().and_then(|s| s.brand_config.clone());
        let brand_preview = session_brand.is_some();
        let mut brand = super::brand::resolve(pool, root.id, session_brand.as_ref().map(|m| m.as_deref()), false).await?;
        if brand.is_none() && flags[&(Owner::Root, "k12")] {
            brand = Some(super::brand::k12(pool).await?);
        }
        let mut shell = Shell {
            user,
            email: None,
            prefs: Settings::parse(None),
            root_settings,
            site_admin,
            shard,
            facts,
            base_url: req.base_url(),
            fullpath: req.fullpath.clone(),
            default_host: req.test_host.clone().unwrap_or_else(|| "localhost".into()),
            avatar_url: default_avatar,
            avatars_enabled: root_service_enabled(root.allowed_services.as_deref(), "avatars"),
            avatar_is_fallback: true,
            host: req.host.clone(),
            google_previews_disabled: !root_service_enabled(root.allowed_services.as_deref(), "google_docs_previews"),
            survey_notifications: root_service_enabled(root.allowed_services.as_deref(), "account_survey_notifications"),
            root,
            flags,
            brand_flags: None,
            brand,
            brand_preview,
            can_see_dyslexic: false,
            has_groups: false,
            open_registration,
            help_link_name,
            help_link_icon,
            locale,
            crumb_locale,
            tools,
            k5_user: false,
            k5_classic_font: false,
            k5_disabled_user: false,
            time_zone,
            masquerade: None,
            anonymous: true,
            global_nav_tools: vec![],
            global_nav_needs_root_context: false,
            global_nav_candidates: vec![],
            global_nav_user_tools: None,
            user_nav_tools: vec![],
            user_nav_links: vec![],
            visited_tabs: None,
            outside_course_observer: None,
            root_csp: None,
        };
        if shell.flag(Owner::Root, "javascript_csp") {
            let root_id = shell.root.id;
            shell.root_csp = super::csp::account_policy(pool, &shell, &[root_id], true).await?;
        }
        super::layout::preflight(req, &shell).await?;
        Ok(shell)
    }

    async fn load_k5_account_lists(
        pool: &canvas_db::PgPool,
    ) -> Result<(Vec<i64>, Vec<i64>), Fallback> {
        let mut k5 = Vec::new();
        let mut classic = Vec::new();
        for raw in canvas_db::dashboard_rows::k5_root_account_settings(pool).await? {
            let settings = Settings::parse(Some(&raw));
            for (key, out) in [("k5_accounts", &mut k5), ("k5_classic_font_accounts", &mut classic)] {
                if let Some(list) = settings.get(key) {
                    let list = list.as_vec().ok_or(Fallback("k5 account list"))?;
                    for v in list {
                        out.push(v.as_i64().ok_or(Fallback("k5 account list"))?);
                    }
                }
            }
        }
        Ok((k5, classic))
    }

    /// `K5::UserService#k5_user?(check_disabled: false)` and
    /// `#use_classic_font?` when not observing another student.
    async fn k5_state(&self, pool: &canvas_db::PgPool) -> Result<(bool, bool), Fallback> {
        let (k5, classic) = Self::load_k5_account_lists(pool).await?;
        if k5.is_empty() {
            return Ok((false, false));
        }
        let assoc = canvas_db::dashboard_rows::user_k5_associated_account_ids(pool, self.user.id).await?;
        let k5_user = assoc.iter().any(|a| k5.contains(a));
        let classic = k5_user && assoc.iter().any(|a| classic.contains(a) && k5.contains(a));
        Ok((k5_user, classic))
    }

    /// `K5::UserService` when `currently_observing?` is true.
    async fn k5_state_observed(
        &self,
        pool: &canvas_db::PgPool,
        observed_uid: i64,
    ) -> Result<(bool, bool), Fallback> {
        let (k5, classic) = Self::load_k5_account_lists(pool).await?;
        if k5.is_empty() {
            return Ok((false, false));
        }
        let assoc = match canvas_db::dashboard_rows::observer_k5_course_account_ids(
            pool,
            self.user.id,
            observed_uid,
        )
        .await?
        {
            Some(ids) => ids,
            None => {
                canvas_db::dashboard_rows::user_k5_associated_account_ids(pool, observed_uid).await?
            }
        };
        let k5_user = assoc.iter().any(|a| k5.contains(a));
        let classic = k5_user && assoc.iter().any(|a| classic.contains(a) && k5.contains(a));
        Ok((k5_user, classic))
    }

    async fn selected_observed_user_and_clear(
        &self,
        pool: &canvas_db::PgPool,
        course_id: Option<i64>,
        cookie_hdr: Option<&str>,
    ) -> Result<(Option<i64>, Option<String>), Fallback> {
        let me = self.user.id;
        let (has_own, mut obs_rows) = match course_id {
            Some(cid) => canvas_db::k5_rows::observed_users_for_course(pool, me, cid).await?,
            None => canvas_db::dashboard_rows::observer_k5_users(pool, me).await?,
        };
        if obs_rows.len() > 1 {
            let mut keyed = Vec::with_capacity(obs_rows.len());
            for (uid, sname) in obs_rows.drain(..) {
                let k = crate::routes::calendar::collation_key(sname.as_deref().unwrap_or(""))
                    .ok_or(Fallback("observed user ICU sort key"))?;
                keyed.push((k, uid, sname));
            }
            keyed.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.cmp(&b.1)));
            obs_rows = keyed.into_iter().map(|(_, uid, sname)| (uid, sname)).collect();
        }
        let mut uids: Vec<i64> = Vec::with_capacity(obs_rows.len() + usize::from(has_own));
        if has_own {
            uids.push(me);
        }
        for (uid, _) in &obs_rows {
            if !uids.contains(uid) {
                uids.push(*uid);
            }
        }
        let cookie_name = format!("k5_observed_user_for_{me}");
        let cookie_val = cookie_hdr.and_then(|hdr| {
            hdr.split(';').find_map(|part| {
                let (k, v) = part.trim().split_once('=')?;
                (k.trim() == cookie_name).then_some(v.trim())
            })
        });
        let selected = cookie_val
            .and_then(|v| v.parse::<i64>().ok())
            .filter(|id| uids.contains(id))
            .or_else(|| uids.first().copied());
        let clear = (cookie_val.is_some() && selected == uids.first().copied()).then_some(cookie_name);
        Ok((selected, clear))
    }

    /// Whether a page with a course or account context lists
    /// `ENV.top_navigation_tools`: the root's flag and any such tool.
    pub fn lists_top_navigation_tools(&self) -> bool {
        self.flag(Owner::Root, "top_navigation_placement")
            && self.tools.iter().any(|t| t.placements.iter().any(|p| p == "top_navigation"))
    }

    pub fn flag(&self, owner: Owner, name: &str) -> bool {
        *self
            .flags
            .get(&(owner, name))
            .unwrap_or_else(|| panic!("flag {name} on {owner:?} was not loaded"))
    }

    pub fn me(&self) -> UserId {
        UserId(self.user.id)
    }

    pub fn acting_as(&self) -> Option<&Masquerade> {
        self.masquerade.as_ref().filter(|m| m.acting)
    }

    pub fn global_id(&self, id: i64) -> i64 {
        self.shard * 10_000_000_000_000 + id
    }

    /// `User#roles(@domain_root_account)`.
    pub fn roles(&self) -> Vec<&'static str> {
        let types: Vec<EnrollmentType> = self
            .facts
            .enrollments
            .iter()
            .filter(|e| {
                e.user == self.me() && e.root_account.0 == self.root.id && e.workflow_state == "active"
            })
            .map(|e| e.kind)
            .collect();
        let has = |k: &[EnrollmentType]| types.iter().any(|t| k.contains(t));
        let mut roles = vec!["user"];
        if has(&[EnrollmentType::Student, EnrollmentType::StudentView]) {
            roles.push("student");
        }
        if self.fake_student() {
            roles.push("fake_student");
        }
        if has(&[EnrollmentType::Observer]) {
            roles.push("observer");
        }
        if has(&[EnrollmentType::Teacher, EnrollmentType::Ta, EnrollmentType::Designer]) {
            roles.push("teacher");
        }
        let admins = self.all_account_users();
        if !admins.is_empty() {
            roles.push("admin");
            let roots = [self.root.id, self.site_admin];
            if admins.iter().any(|au| roots.contains(&au.account.0)) {
                roles.push("root_admin");
            }
        }
        roles
    }

    /// `@domain_root_account.cached_all_account_users_for(user)`.
    fn all_account_users(&self) -> Vec<&canvas_policy::facts::AccountUser> {
        let chain = [AccountId(self.root.id), AccountId(self.site_admin)];
        self.facts
            .account_users
            .iter()
            .filter(|au| {
                au.active && au.user == self.me() && {
                    let a = &self.facts.accounts[&au.account];
                    chain.contains(&au.account) || a.root.is_some_and(|r| chain.contains(&r))
                }
            })
            .collect()
    }

    /// `current_user_types`: role names of the user's active admin rows, anywhere.
    pub fn account_user_types(&self) -> Vec<String> {
        self.facts
            .account_users
            .iter()
            .filter(|au| au.active && au.user == self.me())
            .map(|au| self.facts.roles[&au.role].name.clone())
            .collect()
    }

    /// `User#account_membership?`
    pub fn account_membership(&self) -> bool {
        self.facts.account_users.iter().any(|au| au.active && au.user == self.me())
    }

    /// `adminable_accounts.present?`: an active admin row on an active account.
    pub fn adminable(&self) -> bool {
        self.facts.account_users.iter().any(|au| {
            au.active
                && au.user == self.me()
                && self.facts.accounts.get(&au.account).is_some_and(|a| a.active)
        })
    }

    /// `User#non_student_enrollment?`
    pub fn non_student_enrollment(&self) -> bool {
        self.facts.enrollments.iter().any(|e| {
            e.user == self.me()
                && !matches!(
                    e.kind,
                    EnrollmentType::Student | EnrollmentType::StudentView | EnrollmentType::Observer
                )
                && !matches!(e.workflow_state.as_str(), "rejected" | "inactive" | "deleted")
        })
    }

    /// `User#fake_student?`
    pub fn fake_student(&self) -> bool {
        self.facts.users.get(&self.me()).is_some_and(|u| u.fake_student_pref)
            && self
                .facts
                .enrollments
                .iter()
                .any(|e| e.user == self.me() && e.kind == EnrollmentType::StudentView)
    }

    /// `User#eportfolios_enabled?`
    pub fn eportfolios_enabled(&self) -> bool {
        let roots: Vec<AccountId> = self
            .facts
            .user_accounts
            .iter()
            .filter(|&&(u, a, _)| u == self.me() && self.facts.accounts.get(&a).is_some_and(|a| a.root.is_none()))
            .map(|&(_, a, _)| a)
            .collect();
        roots.is_empty()
            || (roots.contains(&AccountId(self.root.id))
                && self.root_settings.not_false("enable_eportfolios"))
    }

    /// `css_variant`.
    /// `active_brand_config_url(kind, force_high_contrast:)`.
    pub fn brand_url(&self, a: &super::assets::Assets, kind: &str, force_high_contrast: bool) -> String {
        match &self.brand {
            Some(b) if !force_high_contrast => b.url(kind, &a.default_brand_md5),
            _ => a.default_brand_url(kind, force_high_contrast || self.flag(Owner::User, "high_contrast")),
        }
    }

    pub fn css_variant(&self, force_high_contrast: bool) -> String {
        let hc = self.flag(Owner::User, "high_contrast") || force_high_contrast;
        format!(
            "new_styles{}{}{}",
            if hc { "_high_contrast" } else { "_normal_contrast" },
            if self.flag(Owner::User, "use_dyslexic_font") { "_dyslexic" } else { "" },
            if crate::i18n::rtl(&self.locale) { "_rtl" } else { "" },
        )
    }

    /// `k12?`
    pub fn k12(&self) -> bool {
        self.flag(Owner::Root, "k12")
    }

    /// `potentially_underage_user?`
    pub fn potentially_underage(&self) -> bool {
        self.prefs.truthy("underage")
            || self.k12()
            || self.root_settings.truthy("has_underage_users")
            || self.k5_user
    }

    /// `User#collapse_global_nav?`
    pub fn collapse_global_nav(&self) -> bool {
        self.prefs.truthy("collapse_global_nav")
    }

    /// `User#collapse_course_nav?`
    pub fn collapse_course_nav(&self) -> bool {
        self.prefs.truthy("collapse_course_nav")
    }
}

/// `Account.site_admin`, which outside production creates the account the
/// first time anything asks for it.
/// `UserProfile#insert_lti_tool_tabs`: the root's `user_navigation` tools
/// that pass `permission_given?` on the root, as user tabs, keeping
/// `visibility: admins` ones only for an LTI Administrator (`:view_lti_tool`,
/// the `"admin"` role in `User#roles(root, true)`).
async fn user_nav_tools(req: &Req, shell: &Shell) -> Result<Vec<super::nav::ToolTab>, Fallback> {
    use canvas_policy::Model;
    let root = shell.root.id;
    let in_root = |t: &canvas_db::nav_tabs::NavTool| t.context_type == "Account" && t.context_id == root;
    if !shell.tools.iter().any(|t| in_root(t) && t.placements.iter().any(|p| p == "user_navigation")) {
        return Ok(vec![]);
    }
    let pool = req.ctx.app.db.default_pool();
    let gate = super::context::ToolGate {
        deployments: if shell.flag(super::Owner::Root, "lti_registrations_next") {
            Some(canvas_db::nav_tabs::available_deployment_ids(pool, &[format!("a{root}.")]).await?)
        } else {
            None
        },
        // not read for `user_navigation`
        analytics: true,
    };
    let names = super::context::tool_permissions::<canvas_policy::facts::Account>(&shell.tools, "user_navigation", in_root);
    let granted: HashMap<&'static str, bool> = if names.is_empty() {
        HashMap::new()
    } else {
        let env = Env {
            pool,
            registry: &req.ctx.app.flags,
            site_admin_id: Some(shell.site_admin),
            domain_root_account_id: Some(root),
            local: req.ctx.app.test_mode,
        };
        let now = req.ctx.clock.now_naive();
        let me = shell.me();
        let facts = &shell.facts;
        crate::policy_flags::PolicyFlags::new(&req.ctx.app.flags)
            .settle(&env, |flags| {
                let pol = canvas_policy::Policy::new(facts, flags, now);
                let a = facts.accounts.get(&AccountId(root));
                names.iter().map(|&r| (r, a.is_some_and(|a| pol.grants(a, Some(me), r)))).collect()
            })
            .await?
    };
    let can = |p: &str| canvas_policy::facts::Account::right(p).is_some_and(|r| granted.get(r).copied().unwrap_or(false));
    let mut tabs = super::context::tool_tabs(&shell.tools, "user_navigation", gate, &shell.locale, false, can, in_root)?;
    if tabs.iter().any(|t| t.visibility.as_deref() == Some("admins"))
        && !canvas_db::nav_tabs::admin_role(pool, shell.user.id, root, shell.site_admin).await?
    {
        tabs.retain(|t| t.visibility.as_deref() != Some("admins"));
    }
    Ok(tabs)
}

/// `ContextExternalTool.filtered_global_navigation_tools` for the domain root
/// account, rendered as `external_tools/_global_nav_menu_items` renders them.
/// `filtered_global_navigation_tools` up to its `required_permissions`
/// check: the root's `global_navigation` tools this user's visibility shows,
/// each with the permissions it requires on `@context`.
async fn global_nav_tools(req: &Req, shell: &Shell) -> Result<Vec<(GlobalNavTool, Option<Vec<String>>)>, Fallback> {
    use super::nav::esc;
    use yaml_rust2::Yaml;
    let root = shell.root.id;
    if !shell.tools.iter().any(|t| t.context_type == "Account" && t.context_id == root && t.placements.iter().any(|p| p == "global_navigation")) {
        return Ok(vec![]);
    }
    let pool = req.ctx.app.db.default_pool();
    let deployments = if shell.flag(super::Owner::Root, "lti_registrations_next") {
        Some(canvas_db::nav_tabs::available_deployment_ids(pool, &[format!("a{root}.")]).await?)
    } else {
        None
    };
    // `all_global_navigation_tools`: the root's own tools, as an unsorted array
    let tools = canvas_db::nav_tabs::global_navigation_tools(pool, root, deployments.as_deref()).await?;
    let mut parsed = vec![];
    for t in &tools {
        let ts = super::context::ToolSettings::new(t, "global_navigation");
        // `global_navigation_permissions_to_check`: `required_permissions.split(",")`
        let required: Option<Vec<String>> = match ts.get("required_permissions") {
            None => None,
            Some(v) => Some(v.as_str().ok_or(Fallback("global_navigation required_permissions not a string"))?.split(',').map(str::to_string).collect()),
        };
        // `url_with_environment_overrides` on a test cluster
        if t.lti_version == "1.1" && ts.s.get("environments").is_some() {
            return Err(Fallback("global_navigation tool environments"));
        }
        let p = ts.placement_hash().cloned().unwrap_or_default();
        let get = |k: &str| p.get(&Yaml::String(k.into())).filter(|v| !v.is_null()).cloned();
        let label = ts.label(&shell.locale)?;
        parsed.push((t, get("visibility"), label, ts.get("windowTarget").cloned(), ts.get("icon_svg_path_64").cloned(), ts.get("icon_url").cloned(), required));
    }
    // `global_navigation_granted_permissions`: admin-only tools need a granular
    // manage-course-content right on the root or a course the user manages
    let needs_admin = parsed.iter().any(|x| x.1.as_ref().and_then(Yaml::as_str) == Some("admins"));
    let admin = if needs_admin {
        let pool = req.ctx.app.db.default_pool();
        let env = Env {
            pool,
            registry: &req.ctx.app.flags,
            site_admin_id: Some(shell.site_admin),
            domain_root_account_id: Some(root),
            local: req.ctx.app.test_mode,
        };
        let now = req.ctx.clock.now_naive();
        let me = shell.me();
        let facts = &shell.facts;
        let granted = crate::policy_flags::PolicyFlags::new(&req.ctx.app.flags)
            .settle(&env, |flags| {
                let pol = canvas_policy::Policy::new(facts, flags, now);
                facts.accounts.get(&AccountId(root)).is_some_and(|a| {
                    ["manage_course_content_add", "manage_course_content_edit", "manage_course_content_delete"]
                        .iter()
                        .any(|r| pol.grants(a, Some(me), r))
                })
            })
            .await?;
        granted || canvas_db::page_env_store::has_manageable_course(pool, me.0, root, now).await?
    } else {
        false
    };
    let mut out = vec![];
    for (t, visibility, label, window_target, svg, icon, required) in parsed {
        if !admin && visibility.as_ref().and_then(Yaml::as_str) == Some("admins") {
            continue;
        }
        let str_of = |v: Option<&Yaml>| v.and_then(Yaml::as_str).map(str::to_string);
        let new_tab = str_of(window_target.as_ref()).as_deref() == Some("_blank");
        let svg_path = match svg {
            None => None,
            Some(v) => Some(v.as_str().ok_or(Fallback("global_navigation icon"))?.to_string()),
        };
        let icon_url = match icon {
            None => String::new(),
            Some(v) => v.as_str().ok_or(Fallback("global_navigation icon"))?.to_string(),
        };
        let tool_id = format!("{}-{}", label.replace(' ', "-").to_lowercase(), t.id);
        let base = format!("/accounts/{root}/external_tools/{}", t.id);
        let mut query = vec![];
        if new_tab {
            query.push("display=borderless".to_string());
        }
        query.push("launch_type=global_navigation".to_string());
        query.push(format!("toolId={}", crate::api::params::cgi_escape(&tool_id)));
        let path = format!("{base}?{}", query.join("&"));
        let active = current_page(req, &path);
        out.push((
            GlobalNavTool {
                id: t.id,
                tool_id: esc(&tool_id),
                path: esc(&path),
                label: esc(&label),
                name: esc(&t.name),
                svg_path: svg_path.map(|x| esc(&x)),
                icon_url: esc(&icon_url),
                new_tab,
                active,
            },
            required,
        ));
    }
    Ok(out)
}

/// `current_page?(path)` for a GET (or HEAD) with a query in `path`: the
/// unescaped `request.fullpath` against the unescaped `path`, trailing
/// slashes removed.
fn current_page(req: &Req, path: &str) -> bool {
    // `URI::RFC2396_PARSER.unescape`: `%XX` to its byte, `+` kept
    let unescape = |s: &str| {
        let b = s.as_bytes();
        let mut out = Vec::with_capacity(b.len());
        let mut i = 0;
        while i < b.len() {
            let hex = |c: u8| (c as char).to_digit(16);
            match (b[i], b.get(i + 1).copied().and_then(hex), b.get(i + 2).copied().and_then(hex)) {
                (b'%', Some(h), Some(l)) => {
                    out.push((h * 16 + l) as u8);
                    i += 3;
                }
                (c, _, _) => {
                    out.push(c);
                    i += 1;
                }
            }
        }
        out
    };
    let trim = |mut v: Vec<u8>| {
        if v.len() > 1 && v.last() == Some(&b'/') {
            v.pop();
        }
        v
    };
    trim(unescape(path)) == trim(unescape(&req.fullpath))
}

/// `global_navigation_granted_permissions` on the domain root account (no
/// `@context`): `context.grants_right?(user, session, permission)` for each
/// permission a candidate requires.
/// `global_navigation_granted_permissions` on the domain root account and
/// on the viewer (a page whose `@context` is `@current_user`).
async fn global_nav_grants(
    req: &Req,
    shell: &Shell,
    candidates: &[(GlobalNavTool, Option<Vec<String>>)],
) -> Result<(HashMap<String, bool>, HashMap<String, bool>), Fallback> {
    let perms = Shell::global_nav_perms_of(candidates);
    let root = shell.root.id;
    let env = Env {
        pool: req.ctx.app.db.default_pool(),
        registry: &req.ctx.app.flags,
        site_admin_id: Some(shell.site_admin),
        domain_root_account_id: Some(root),
        local: req.ctx.app.test_mode,
    };
    let now = req.ctx.clock.now_naive();
    let me = shell.me();
    let facts = &shell.facts;
    Ok(crate::policy_flags::PolicyFlags::new(&req.ctx.app.flags)
        .settle(&env, |flags| {
            let pol = canvas_policy::Policy::new(facts, flags, now);
            let a = facts.accounts.get(&AccountId(root));
            let u = facts.users.get(&me);
            let on_root = perms
                .iter()
                .map(|p| {
                    let r = <canvas_policy::facts::Account as canvas_policy::Model>::right(p);
                    (p.to_string(), r.is_some_and(|r| a.is_some_and(|a| pol.grants(a, Some(me), r))))
                })
                .collect();
            let on_user = perms
                .iter()
                .map(|p| {
                    let r = <canvas_policy::facts::User as canvas_policy::Model>::right(p);
                    (p.to_string(), r.is_some_and(|r| u.is_some_and(|u| pol.grants(u, Some(me), r))))
                })
                .collect();
            (on_root, on_user)
        })
        .await?)
}

async fn site_admin_id(req: &Req) -> Result<i64, Fallback> {
    crate::site_admin::id(&req.ctx).await
}

/// A page renders a locale other than English only when its handler put
/// its strings through the catalogue ([`crate::ctx::Ctx::localized`]).
fn page_locale(req: &Req, locale: String) -> Result<String, Fallback> {
    if locale == "en" {
        return Ok(locale);
    }
    if !req.ctx.localized {
        return Err(Fallback("page in a locale"));
    }
    Ok(locale)
}

/// `infer_locale` for a user and root with no locale of their own: the
/// browser's `Accept-Language`, then `browser_locale`, then `en`. The port
/// renders English only. `Ok(true)` means Rails would save
/// `browser_locale = "en"` on this request.
pub(crate) fn english_only(accept_language: Option<&str>, browser_locale: Option<&str>) -> Result<bool, Fallback> {
    let mut inferred = None;
    if let Some(header) = accept_language.filter(|h| !h.trim().is_empty()) {
        for range in header.split(',') {
            let mut parts = range.trim().split(';');
            let tag = parts.next().unwrap_or_default().trim().to_ascii_lowercase();
            let q = parts
                .find_map(|p| p.trim().strip_prefix("q="))
                .map_or(Some(1.0), |q| q.parse::<f64>().ok())
                .ok_or(Fallback("Accept-Language"))?;
            match tag.as_str() {
                "en" if q > 0.0 => inferred = Some("en"),
                "en" | "en-us" => {}
                _ => return Err(Fallback("Accept-Language")),
            }
        }
    }
    match (inferred, browser_locale) {
        (Some(_), Some("en")) | (None, None | Some("en")) => Ok(false),
        (Some(_), _) => Ok(true),
        (None, Some(_)) => Err(Fallback("browser locale")),
    }
}

/// Replaces an `:external` preference entry in a user's Psych YAML hash with
/// the resolved value from `user_preference_values`, so callers reading
/// `shell.prefs` (e.g. `routes/files.rs`) see the actual value.
fn replace_external_pref(raw_prefs: Option<&str>, key: &str, ext_yaml: Option<&str>) -> Option<Settings> {
    use yaml_rust2::{Yaml, YamlEmitter, YamlLoader};
    let mut doc = raw_prefs.and_then(|t| YamlLoader::load_from_str(t).ok())?.pop()?;
    let Yaml::Hash(ref mut h) = doc else { return None };
    let val = match ext_yaml.and_then(|t| YamlLoader::load_from_str(t).ok()).and_then(|mut d| d.pop()) {
        Some(v) => v,
        None => Yaml::Null,
    };
    let sym = Yaml::String(format!(":{key}"));
    let plain = Yaml::String(key.to_string());
    if h.contains_key(&sym) {
        h.insert(sym, val);
    } else {
        h.insert(plain, val);
    }
    let mut out = String::new();
    YamlEmitter::new(&mut out).dump(&doc).ok()?;
    Some(Settings::parse(Some(&out)))
}

/// `Account#service_enabled?` for the built-in services in `AccountServices`.
pub(crate) fn root_service_enabled(allowed_services: Option<&str>, service: &str) -> bool {
    let mut enabled = matches!(service, "google_drive" | "google_docs_previews" | "diigo");
    let Some(raw) = allowed_services else {
        return enabled;
    };
    let names: Vec<&str> = raw.split(',').collect();
    if names.is_empty() || (names.len() == 1 && names[0].is_empty()) {
        return enabled;
    }
    if !names[0].starts_with('+') && !names[0].starts_with('-') {
        enabled = false;
    }
    for entry in names {
        if let Some(name) = entry.strip_prefix('-') {
            if name == service {
                enabled = false;
            }
        } else {
            let name = entry.strip_prefix('+').unwrap_or(entry);
            if name == service {
                enabled = true;
            }
        }
    }
    enabled
}

/// Whether `allowed_services` leaves every built-in Canvas service that affects
/// the page shell (other than `avatars`, which the shell renders) at its default.
/// Shell checks a page opts out of because it handles the state itself.
#[derive(Clone, Copy, Default)]
struct Allow {
    career_checked: bool,
    /// Non-default root `allowed_services`.
    root_services: bool,
    /// `course_nicknames` rows in `user_preference_values`.
    course_nicknames: bool,
}

/// `BrandAccountChainResolver#resolve`, or the root when it finds nothing.
pub(crate) async fn resolve_brand_account(pool: &canvas_db::PgPool, user: i64, root: i64) -> Result<i64, Fallback> {
    let assoc = canvas_db::nav_tabs::brand_associated_accounts(pool, user, root).await?;
    if assoc.is_empty() {
        return Ok(root);
    }
    let enrolled = canvas_db::nav_tabs::brand_enrollment_account_ids(pool, user, root).await?;
    Ok(brand_chain(&assoc, &enrolled, root))
}

fn brand_chain(assoc: &[(i64, Option<i64>)], enrolled: &[i64], root: i64) -> i64 {
    let actives: Vec<i64> = enrolled.iter().copied().filter(|e| assoc.iter().any(|&(a, _)| a == *e)).collect();
    if actives.len() == 1 {
        return actives[0];
    }
    let mut last = root;
    loop {
        if enrolled.contains(&last) {
            break;
        }
        let children: Vec<i64> = assoc.iter().filter(|&&(_, p)| p == Some(last)).map(|&(a, _)| a).collect();
        if children.len() != 1 {
            break;
        }
        last = children[0];
    }
    last
}

fn root_services_supported(allowed_services: Option<&str>) -> bool {
    root_service_enabled(allowed_services, "google_drive")
        && root_service_enabled(allowed_services, "google_docs_previews")
        && root_service_enabled(allowed_services, "diigo")
        && !root_service_enabled(allowed_services, "account_survey_notifications")
}

async fn resolve_visited_tabs(
    pool: &canvas_db::PgPool,
    user_id: i64,
    raw_prefs: Option<&str>,
) -> Result<Option<Vec<String>>, Fallback> {
    let Some(raw) = raw_prefs else {
        return Ok(None);
    };
    let Ok(val) = canvas_core::yaml::decode(raw) else {
        return Ok(None);
    };
    let Some(entry) = val.get("visited_tabs") else {
        return Ok(None);
    };
    let extract = |v: &canvas_core::yaml::Value| -> Option<Vec<String>> {
        match v {
            canvas_core::yaml::Value::Array(items) => {
                let mut out = Vec::with_capacity(items.len());
                for it in items {
                    match it {
                        canvas_core::yaml::Value::Str(s) | canvas_core::yaml::Value::Symbol(s) => {
                            out.push(s.clone());
                        }
                        _ => return None,
                    }
                }
                Some(out)
            }
            _ => None,
        }
    };
    match entry {
        canvas_core::yaml::Value::Symbol(s) if s == "external" => {
            let Some(ext) = unported::preference_value(pool, user_id, "visited_tabs").await? else {
                return Ok(None);
            };
            let Ok(ev) = canvas_core::yaml::decode(&ext) else {
                return Ok(None);
            };
            Ok(extract(&ev))
        }
        other => Ok(extract(other)),
    }
}

#[cfg(test)]
mod tests {
    use super::{brand_chain, english_only, replace_external_pref, root_service_enabled, root_services_supported};

    #[test]
    fn brand_chain_matches_brand_account_chain_resolver() {
        // root 1 > sub 2 > nested 3; enrolled in courses of 2 and 3
        let assoc = [(1, None), (2, Some(1)), (3, Some(2))];
        assert_eq!(brand_chain(&assoc, &[2, 3], 1), 2);
        assert_eq!(brand_chain(&assoc, &[3], 1), 3);
        assert_eq!(brand_chain(&assoc, &[], 1), 3);
        assert_eq!(brand_chain(&[(1, None), (2, Some(1)), (4, Some(1))], &[], 1), 1);
    }

    #[test]
    fn root_services_match_rails_allowed_services_hash() {
        assert!(root_services_supported(None));
        assert!(root_services_supported(Some("")));
        assert!(root_services_supported(Some("+analytics")));
        assert!(root_services_supported(Some("-avatars")));
        assert!(root_services_supported(Some("+avatars")));
        assert!(!root_services_supported(Some("+account_survey_notifications")));
        assert!(!root_services_supported(Some("-google_docs_previews")));
        assert!(!root_services_supported(Some("avatars")));
        assert!(root_service_enabled(Some("+avatars"), "avatars"));
        assert!(root_service_enabled(Some("+avatars"), "google_docs_previews"));
        assert!(!root_service_enabled(Some("avatars"), "google_docs_previews"));
    }

    #[test]
    fn resolves_external_pref_into_settings() {
        let raw = "---\n:files_ui_version: :external\n:collapse_global_nav: true\n";
        let s = replace_external_pref(Some(raw), "files_ui_version", Some("--- v1\n")).unwrap();
        assert_eq!(s.str("files_ui_version"), Some("v1"));
        assert!(s.truthy("collapse_global_nav"));
        let s_none = replace_external_pref(Some(raw), "files_ui_version", None).unwrap();
        assert_eq!(s_none.str("files_ui_version"), None);
    }

    #[test]
    fn english_browsers_only() {
        assert_eq!(english_only(Some("en-US,en;q=0.9"), Some("en")).ok(), Some(false));
        assert_eq!(english_only(None, None).ok(), Some(false));
        assert_eq!(english_only(Some("en-US"), None).ok(), Some(false));
        // Rails would save browser_locale = "en"
        assert_eq!(english_only(Some("en-US,en;q=0.9"), None).ok(), Some(true));
        assert_eq!(english_only(Some("en"), Some("fr")).ok(), Some(true));
        assert!(english_only(Some("es"), Some("en")).is_err());
        assert!(english_only(None, Some("fr")).is_err());
    }
}
