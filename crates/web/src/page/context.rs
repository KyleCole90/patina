//! Course and account page shells: what `get_context` and the layout add
//! for a page whose `@context` is a course or an account. A handler loads
//! one with [`CourseShell::load`] or [`AccountShell::load`], checks its own
//! rights with `can`, and hands its [`Page`] to `page` for the tabs, crumbs
//! and context `ENV`. See rust/docs/page-shell.md.

use std::borrow::Cow;
use std::collections::HashMap;

use canvas_db::feature_flags::ContextRef;
use canvas_db::nav_tabs::{self as db, NavAccount, NavCourse, NavGroup, NavTool};
use canvas_flags::{Env, Target};
use canvas_policy::enrollment_facts::{GroupScope, load_groups};
use canvas_policy::facts::{EnrollmentType, Facts, Settings};
use canvas_policy::ids::{AccountId, CourseId, UserId};
use canvas_policy::load::{Scope, load};
use canvas_policy::{Model, Policy};
use serde_json::json;
use yaml_rust2::Yaml;

use super::env::{BlueprintUi, ContextEnv};
use super::nav::{self, AccountFacts, CourseFacts, Crumb, GroupFacts, Tab, TabId, ToolTab};
use super::{Owner, Page, Req, Shell};
use crate::api::Fallback;
use crate::policy_flags::PolicyFlags;

/// A course page's `@context`.
pub struct CourseShell {
    pub course: NavCourse,
    /// `feature_enabled?(:analytics_2)`: whether the admin analytics tool
    /// shows here (`ContextExternalTool#feature_flag_enabled?`).
    pub analytics_2: bool,
    rights: HashMap<&'static str, bool>,
    tabs: Vec<Tab>,
    crumb: Crumb,
    term_subtitle: Option<String>,
    env: ContextEnv,
    editor_buttons: Vec<serde_json::Value>,
    /// `ENV.top_navigation_tools`, under the root's `top_navigation_placement`.
    top_nav_tools: Option<super::rce::TopNavigation>,
    hidden_tabs: Vec<TabId>,
    reorder_tabs: Option<Vec<Tab>>,
    k5_enabled: bool,
    k5_subject: bool,
    k5_homeroom: bool,
    use_classic_font_in_k5: bool,
    k5_display_name: String,
    /// `course.horizon_course?`, with its `nickname_for(user)` for the header.
    horizon: Option<String>,
    course_facts: CourseFacts,
    config_opt: Vec<(TabId, Option<bool>)>,
}

/// Course kinds a [`CourseShell::load_opts`] caller has ported.
#[derive(Clone, Copy, Default)]
pub struct LoadOpts {
    /// A course under another root account (see [`CourseShell::load_any_root`]).
    pub any_root: bool,
    /// K-5 subject and homeroom courses (see [`CourseShell::load_k5`]).
    pub k5: bool,
    /// Horizon (`horizon_course?`) courses.
    pub horizon: bool,
    /// The page renders the `borderless_lti` layout, which shows no section
    /// tabs, so tab sources the port can't list don't matter.
    pub borderless: bool,
    /// Skip `set_badge_counts_for` until the caller calls
    /// [`CourseShell::set_badge`] (courses#show, which skips get_context).
    pub defer_badge: bool,
}

/// An account page's `@context`.
pub struct AccountShell {
    pub account: NavAccount,
    rights: HashMap<&'static str, bool>,
    tabs: Vec<Tab>,
    crumbs: Vec<Crumb>,
    crumb_ids: Vec<Option<String>>,
    env: ContextEnv,
    editor_buttons: Vec<serde_json::Value>,
    /// `ENV.top_navigation_tools`, under the root's `top_navigation_placement`.
    top_nav_tools: Option<super::rce::TopNavigation>,
}

impl CourseShell {
    pub(crate) fn smart_search_available(&self) -> bool {
        self.course_facts.content.smart_search
    }

    /// For a course page that still formats its times in UTC: refuses a
    /// non-UTC `Time.zone` or course zone (`datetime_string`'s course tooltip).
    pub fn utc_only(&self, shell: &Shell) -> Result<(), Fallback> {
        shell.utc_only()?;
        if self.env.time_zone == "Etc/UTC" { Ok(()) } else { Err(Fallback("course page formats times in UTC, the course zone isn't")) }
    }

    /// `badge_counts.submissions` the layout adds (`set_badge_counts_for`),
    /// for actions that call it before other `js_env` keys.
    pub fn badge(&self) -> Option<i32> {
        self.env.course.as_ref().and_then(|c| c.badge)
    }

    /// `course.grants_right?(user, right)`, for a right in
    /// `nav::rights::course()` or `extra` of [`CourseShell::load`].
    pub fn can(&self, right: &str) -> bool {
        *self.rights.get(right).unwrap_or_else(|| panic!("course right {right} was not loaded"))
    }

    /// Checked version of [`CourseShell::can`]: returns `None` if `right` was not loaded.
    pub fn try_can(&self, right: &str) -> Option<bool> {
        self.rights.get(right).copied()
    }

    /// The tabs `tab_enabled?` reads.
    pub fn tabs(&self) -> &[Tab] {
        &self.tabs
    }

    /// `tab_enabled?(id, no_render: true)` for a built-in `TAB_*` constant.
    pub fn tab_enabled(&self, id: i64) -> bool {
        self.tabs.iter().any(|t| t.id == TabId::Builtin(id))
    }

    /// `tabs_available(for_reordering: true)`, including hidden external
    /// tools for subject settings. Homeroom does not offer reordering.
    pub fn reorder_tabs(&self) -> Option<&[Tab]> {
        self.reorder_tabs.as_deref()
    }

    /// `course.tab_hidden?(id)` for a built-in `TAB_*` constant.
    pub fn tab_hidden(&self, id: i64) -> bool {
        self.hidden_tabs.iter().any(|t| *t == TabId::Builtin(id))
    }

    /// `course.elementary_enabled?`.
    pub fn elementary_enabled(&self) -> bool {
        self.k5_enabled
    }

    /// `course.elementary_subject_course?`.
    pub fn elementary_subject(&self) -> bool {
        self.k5_subject
    }

    /// `course.elementary_homeroom_course?`.
    pub fn elementary_homeroom(&self) -> bool {
        self.k5_homeroom
    }

    /// `course.horizon_course?` (only true for shells loaded with `horizon: true`).
    pub fn horizon_course(&self) -> bool {
        self.horizon.is_some()
    }

    /// `course.nickname_for(user)` for K-5 courses (friendly name -> user nickname -> course name).
    pub fn k5_display_name(&self) -> &str {
        &self.k5_display_name
    }

    /// `course.account.use_classic_font_in_k5?`.
    pub fn use_classic_font_in_k5(&self) -> bool {
        self.use_classic_font_in_k5
    }

    /// CSS bundles added by `K5Mode#set_k5_mode` for a course context.
    pub fn k5_css_bundles(&self, shell: &Shell) -> Vec<&'static str> {
        if !self.k5_enabled {
            return vec![];
        }
        let mut out = vec!["k5_theme"];
        if !shell.flag(Owner::User, "use_dyslexic_font") && !self.use_classic_font_in_k5 {
            out.push("k5_font");
        }
        out
    }

    /// `Course#tabs_available(user, course_subject_tabs: true)` for `ENV.TABS`.
    pub fn subject_tabs_json(&self, has_active_groups: bool) -> Vec<serde_json::Value> {
        let can = |r: &str| self.rights.get(r).copied().unwrap_or(false);
        nav::course_subject_tabs_json(&self.course_facts, &self.config_opt, has_active_groups, &can)
    }

    /// `INST.editorButtons` alone, for a page that sets `@context` and nothing else.
    pub fn into_editor_buttons(self) -> Vec<serde_json::Value> {
        self.editor_buttons
    }

    /// `page` with the course's tabs, its crumb first, its `INST.editorButtons`, and its `ENV`.
    pub fn page(self, mut page: Page) -> Page {
        if let Some(nick) = self.horizon {
            page.horizon_header = Some((self.course.id, nick));
        }
        page.context_crumbs += 1;
        page.crumbs.insert(0, self.crumb);
        if !page.crumb_ids.is_empty() {
            page.crumb_ids.insert(0, None);
        }
        page.tabs = Some(self.tabs);
        page.term_subtitle = self.term_subtitle;
        page.context_asset = Some(self.env.asset_string.clone());
        page.context = Some(self.env);
        if page.editor_buttons.is_empty() {
            page.editor_buttons = self.editor_buttons;
        }
        if let Some(t) = self.top_nav_tools {
            t.insert(&mut page.env);
        }
        page
    }

    /// Like [`CourseShell::page`] for a K-5 subject course's home page (`courses#show`):
    /// omits the course crumb and left-side section tabs (`@show_left_side = false`).
    pub fn page_k5_subject_home(self, mut page: Page) -> Page {
        page.tabs = None;
        page.term_subtitle = None;
        page.context_asset = Some(self.env.asset_string.clone());
        page.context = Some(self.env);
        if page.editor_buttons.is_empty() {
            page.editor_buttons = self.editor_buttons;
        }
        if let Some(t) = self.top_nav_tools {
            t.insert(&mut page.env);
        }
        page
    }

    /// Like [`CourseShell::page`] with `K5Mode#set_k5_mode` applied for K-5 subject
    /// and homeroom subpages: prepends K-5 CSS bundles, hides left nav for non-admins
    /// (`@k5_details_view`) on subject courses, and sets `#back_to_subject` /
    /// `.k5-heading-course-name`.
    pub fn page_with_k5_mode(self, shell: &Shell, mut page: Page, nickname: String) -> Page {
        let k5_css = self.k5_css_bundles(shell);
        if !k5_css.is_empty() {
            let mut css = k5_css;
            css.extend(page.css_bundles);
            page.css_bundles = css;
        }
        let k5_subject = self.k5_subject;
        let cid = self.course.id;
        let show_left = !k5_subject || self.can("read_as_admin");
        let mut page = self.page(page);
        if k5_subject {
            page.k5_subject_header = Some((cid, nickname));
            if !show_left {
                page.tabs = None;
            }
        }
        page
    }

    /// Convenience wrapper around [`CourseShell::page_with_k5_mode`] using the
    /// course's resolved K-5 display name (`friendly_name` -> user nickname -> course name).
    pub fn page_k5_mode(self, shell: &Shell, page: Page) -> Page {
        let nick = self.k5_display_name.clone();
        self.page_with_k5_mode(shell, page, nick)
    }

    pub async fn load(req: &Req, shell: &Shell, id: i64, extra: &[&'static str]) -> Result<CourseShell, Fallback> {
        Self::load_with(req, shell, id, extra, LoadOpts::default()).await
    }

    /// The badge a `defer_badge` load skipped.
    pub async fn set_badge(&mut self, req: &Req, shell: &Shell) -> Result<(), Fallback> {
        let (badge, badge_write) = badge_for(req, shell, self.course.id, self.course.root_account_id, self.env.is_student).await?;
        if let Some(c) = self.env.course.as_mut() {
            c.badge = badge;
            c.badge_write = badge_write;
        }
        Ok(())
    }

    /// A streamed layout can fail after set_badge_counts_for has run.
    pub(crate) async fn write_badge(&self, pool: &canvas_db::PgPool) -> Result<(), Fallback> {
        if let Some(write) = self.env.course.as_ref().and_then(|c| c.badge_write.as_ref()) {
            write.apply(pool).await.map_err(Fallback::after_write)?;
        }
        Ok(())
    }

    /// [`CourseShell::load`] with the course kinds a handler has ported opted in.
    /// A handler that sets `horizon` must apply its own `horizon_course?` branches.
    pub async fn load_opts(req: &Req, shell: &Shell, id: i64, extra: &[&'static str], opts: LoadOpts) -> Result<CourseShell, Fallback> {
        Self::load_with(req, shell, id, extra, opts).await
    }

    /// Like [`CourseShell::load`], allowing K-5 subject and homeroom courses.
    /// Callers must apply `K5Mode` (via `page_k5_subject_home`, `page_with_k5_mode`, or `page_k5_mode`).
    pub async fn load_k5(req: &Req, shell: &Shell, id: i64, extra: &[&'static str]) -> Result<CourseShell, Fallback> {
        Self::load_with(req, shell, id, extra, LoadOpts { k5: true, ..LoadOpts::default() }).await
    }

    /// [`CourseShell::load`] for a course under another root account, the way
    /// Rails' `get_context` finds it. Only for handlers that read the course's
    /// own root account (not `shell.root`) wherever Rails reads `@context.root_account`.
    pub async fn load_any_root(req: &Req, shell: &Shell, id: i64, extra: &[&'static str]) -> Result<CourseShell, Fallback> {
        Self::load_with(req, shell, id, extra, LoadOpts { any_root: true, ..LoadOpts::default() }).await
    }

    async fn load_with(
        req: &Req,
        shell: &Shell,
        id: i64,
        extra: &[&'static str],
        opts: LoadOpts,
    ) -> Result<CourseShell, Fallback> {
        Self::load_for_show(req, shell, id, extra, opts, false).await
    }

    /// Course#set_policy also grants read and membership for an invitation
    /// validated on this request, before the new session cookie is sent.
    pub(crate) async fn load_for_show(
        req: &Req,
        shell: &Shell,
        id: i64,
        extra: &[&'static str],
        opts: LoadOpts,
        invitation_preview: bool,
    ) -> Result<CourseShell, Fallback> {
        let LoadOpts { any_root, k5: allow_k5, horizon: allow_horizon, borderless, defer_badge } = opts;
        let pool = req.ctx.app.db.default_pool();
        let me = shell.user.id;
        let course = db::course(pool, id).await?.ok_or(Fallback::NOT_FOUND)?;
        // `get_context`: `Course.active` unless the request has an access token
        let token = matches!(req.ctx.login.as_ref().map(|l| &l.source), Some(crate::auth::Source::Token(_)));
        if course.workflow_state == "deleted" && !token {
            return Err(Fallback::NOT_FOUND);
        }
        // other root accounts only for handlers that opt in
        if course.workflow_state == "deleted" || (!any_root && course.root_account_id != shell.root.id) {
            return Err(Fallback("course state or root"));
        }
        if !allow_k5 && canvas_db::unported::k5_course(pool, id).await? {
            return Err(Fallback("k5 course"));
        }
        if course.homeroom_course && !allow_k5 {
            return Err(Fallback("horizon or homeroom course"));
        }
        let course_zone = course_time_zone(pool, shell, course.time_zone.as_deref(), course.root_account_id).await?;
        super::layout::preflight_zone(&course_zone)?;
        let facts = load(
            pool,
            &Scope {
                users: vec![UserId(me)],
                accounts: vec![AccountId(shell.root.id), AccountId(shell.site_admin), AccountId(course.root_account_id), AccountId(course.account_id)],
                courses: vec![CourseId(id)],
            },
        )
        .await?;
        let env = flag_env(req, shell);
        let mut flags = Flags::new(&env).await?;
        let account = ContextRef::Account(course.account_id);
        let ctx = ContextRef::Course(id);
        let root = ContextRef::Account(shell.root.id);
        // `horizon_course?`: the column and the account's `horizon_course_setting`
        let horizon = course.horizon_course && flags.get(account, "horizon_course_setting").await?;
        if horizon && !allow_horizon {
            return Err(Fallback("horizon or homeroom course"));
        }
        let k6_theme = flags.get(ctx, "canvas_k6_theme").await?;
        let config_opt = if k6_theme && course.tab_configuration.is_none() {
            nav::canvas_k6_tab_configuration()
        } else {
            tab_configuration_opt(course.tab_configuration.as_deref())?
        };
        let config: Vec<(TabId, bool)> = config_opt.iter().map(|(id, h)| (id.clone(), h.unwrap_or(false))).collect();
        let hidden_tabs: Vec<TabId> = config.iter().filter(|(_, h)| *h).map(|(id, _)| id.clone()).collect();

        let (horizon_account, _) = horizon_account(req, &facts, course.account_id).await?;
        let sa = ContextRef::Account(shell.site_admin);
        let a11y_checker = (flags.get(account, "a11y_checker").await?
            && flags.get(ctx, "a11y_checker_eap").await?)
            || flags.get(account, "a11y_checker_ga1").await?;

        let mut names = nav::rights::course();
        names.extend_from_slice(&["direct_share", "use_student_view", "manage"]);
        names.extend_from_slice(extra);
        let account_chain = chain(&facts, course.account_id);
        let in_chain = |t: &NavTool| {
            (t.context_type == "Course" && t.context_id == id)
                || (t.context_type == "Account" && account_chain.contains(&t.context_id))
        };
        names.extend(tool_permissions::<canvas_policy::facts::Course>(&shell.tools, "course_navigation", in_chain));
        if shell.lists_top_navigation_tools() {
            names.extend(["read_as_admin", "participate_as_student"]);
            names.extend(tool_permissions::<canvas_policy::facts::Course>(&shell.tools, "top_navigation", in_chain));
        }
        names.extend(shell.global_nav_rights::<canvas_policy::facts::Course>());
        let conference_lti = flags.get(ContextRef::Account(shell.site_admin), "conference_selection_lti_placement").await?;
        let c = &facts.courses[&CourseId(id)];
        let mut rights = flags.rights(&facts, c, me, &names, req.ctx.clock.now_naive()).await?;
        if invitation_preview {
            for right in ["read", "read_outcomes", "read_as_member", "read_files", "read_syllabus"] {
                rights.insert(right, true);
            }
        }
        let can = |r: &str| rights[r];

        let deployments = if flags.get(ContextRef::Account(course.root_account_id), "lti_registrations_next").await? {
            let mut chain_ids = account_chain.clone();
            chain_ids.reverse();
            Some(control_deployments(pool, &chain_ids, Some(id)).await?)
        } else {
            None
        };
        let gate = ToolGate {
            deployments: deployments.clone(),
            analytics: flags.get(ContextRef::Course(id), "analytics_2").await?,
        };
        let analytics_2 = gate.analytics;
        let granted = |p: &str| canvas_policy::facts::Course::right(p).is_some_and(|r| rights[r]);
        let mut tools = tool_tabs(&shell.tools, "course_navigation", gate.clone(), &shell.locale, false, granted, in_chain)
            .map_err(raised_in_layout)?;
        if !borderless {
            tools.extend(lti2_tabs(pool, "Course", id, &account_chain, "course_navigation").await?);
        }
        relabel_item_banks(&mut tools, &shell.locale);
        let quiz_tools = quiz_lti_tabs(&shell.tools, &tools);
        let settings = &c.settings;
        let mut content = db::course_content(pool, id).await?;
        let ams = flags.get(ContextRef::Account(course.root_account_id), "ams_root_account_integration").await?
            && flags.get(ctx, "ams_course_integration").await?;
        // Context#active_record_types counts AMS as quiz content.
        content.quizzes |= ams;
        // WebConference.config(context:) also accepts an enabled LTI tool.
        content.conference_lti = conference_lti && shell.tools.iter().any(|t| {
            in_chain(t) && t.placements.iter().any(|p| p == "conference_selection")
                && (t.lti_version == "1.1" || deployments.as_ref().is_none_or(|d| d.contains(&t.id)))
        });
        content.smart_search = flags.get(ctx, "smart_search").await? && bedrock_client_present(&req.ctx).await?;
        content.youtube_migration = flags.get(ctx, "youtube_migration").await? && shell.tools.iter().any(|t| {
            in_chain(t) && t.domain.as_deref() == Some("arc.instructure.com")
                && (t.lti_version == "1.1" || deployments.as_ref().is_none_or(|d| d.contains(&t.id)))
        });
        let cf = CourseFacts {
            id,
            config,
            course_paces: settings.truthy("enable_course_paces"),
            a11y_checker,
            ai_experiences: flags.get(ctx, "ai_experiences").await?,
            notebook: flags.get(account, "notebook").await?,
            new_collaborations: flags.get(ctx, "new_collaborations").await?,
            template: course.template,
            allow_student_discussion_topics: settings.not_false("allow_student_discussion_topics"),
            content,
            tools,
        };
        let (k5_enabled, use_classic_font_in_k5) = if allow_k5 {
            let k5_policy = Policy::new(&facts, &flags.policy, req.ctx.clock.now_naive());
            (
                k5_policy
                    .inherited_setting(AccountId(course.account_id), "enable_as_k5_account", false)
                    .0,
                k5_policy
                    .inherited_setting(AccountId(course.account_id), "use_classic_font_in_k5", false)
                    .0,
            )
        } else {
            (false, false)
        };
        let k5_homeroom = k5_enabled && course.homeroom_course;
        let k5_subject = k5_enabled && !course.homeroom_course;
        let links = if !k5_homeroom && flags.get(ContextRef::Account(course.root_account_id), "nav_menu_links").await? {
            canvas_db::courses_self_enroll::course_nav_menu_links(pool, id, &account_chain).await?
                .into_iter().map(|(id, label, url, _)| nav::Tab::menu_link(id, &label, url)).collect()
        } else {
            vec![]
        };
        let mut tabs = if k5_homeroom {
            nav::elementary_homeroom_nav_tabs(&cf, &can)
        } else if k5_subject {
            nav::elementary_course_nav_tabs_with_links(&cf, &can, links.clone(), false)
        } else {
            nav::course_tabs_full(&cf, &can, horizon, false, false, links.clone())
        };
        // Reordering shows hidden tabs, including disabled links.
        let mut reorder_tabs = (!k5_homeroom).then(|| nav::course_tabs_full(&cf, &can, horizon, false, true, links));
        if !quiz_tools.is_empty()
            && (!flags.get(sa, "new_quizzes_account_course_level_item_banks").await? || !flags.get(ctx, "quizzes_next").await?)
        {
            tabs.retain(|t| !matches!(t.id, TabId::Tool(i) if quiz_tools.contains(&i)));
            if let Some(r) = &mut reorder_tabs {
                r.retain(|t| !matches!(t.id, TabId::Tool(i) if quiz_tools.contains(&i)));
            }
        }

        let native = flags.get(ctx, "new_quizzes_native_experience").await?;
        let banks = crate::i18n::t(&shell.locale, "tabs.item_banks", "Item Banks", &[]);
        if !nav::rights::GRANULAR_MANAGE_COURSE_CONTENT.iter()
            .chain(nav::rights::GRANULAR_MANAGE_ASSIGNMENT)
            .any(|r| can(r))
            && let Some(index) = tabs.iter().position(|t| t.external && t.label == banks)
        {
            tabs.remove(index);
        }
        if native || ams {
            let href = format!("/courses/{id}/{}", if ams { "item_banks" } else { "banks" });
            nav::override_item_banks(&mut tabs, &banks, &href, ams);
            if let Some(reorder) = &mut reorder_tabs {
                nav::override_item_banks(reorder, &banks, &href, ams);
            }
        }

        let is_student = c.state == canvas_policy::facts::CourseState::Available
            && facts.enrollments.iter().any(|e| {
                e.user == UserId(me) && e.course == CourseId(id) && e.kind == EnrollmentType::Student && e.active_by_date()
            });
        let user_course_enrollments: Vec<_> = facts
            .enrollments
            .iter()
            .filter(|e| e.user == UserId(me) && e.course == CourseId(id) && e.workflow_state == "active")
            .collect();
        let is_observer = !user_course_enrollments.is_empty()
            && user_course_enrollments.iter().all(|e| e.kind == EnrollmentType::Observer);
        // `@set_badge_counts` comes from get_context; courses#show sets it
        // only once authorized (`defer_badge`, then `set_badge`)
        let (badge, badge_write) = if defer_badge { (None, None) } else { badge_for(req, shell, id, course.root_account_id, is_student).await? };
        let account_chain = chain(&facts, course.account_id);
        let is_admin = facts.account_users.iter().any(|au| {
            au.active && au.user == UserId(me) && (account_chain.contains(&au.account.0) || au.account.0 == shell.site_admin)
        });
        let account_a11y = flags.get(account, "a11y_checker").await?;
        let mut features = vec![
            ("youtube_overlay", json!(flags.get(account, "youtube_overlay").await?)),
            ("rce_studio_embed_improvements", json!(flags.get(ctx, "rce_studio_embed_improvements").await?)),
        ];
        let ignite = flags.get(root, "a11y_checker_ignite_ai").await?;
        for f in ["a11y_checker_ai_features", "a11y_checker_ga2_features", "a11y_checker_ai_table_caption_generation", "a11y_checker_ai_alt_text_generation", "a11y_checker_close_issues", "a11y_checker_additional_resources"] {
            flags.get(sa, f).await?;
        }
        let peer_review = flags.get(ctx, "peer_review_allocation_and_grading").await?;
        let sa_on: HashMap<&str, bool> = ["a11y_checker_ai_features", "a11y_checker_ga2_features", "a11y_checker_ai_table_caption_generation", "a11y_checker_ai_alt_text_generation", "a11y_checker_close_issues", "a11y_checker_additional_resources"]
            .into_iter()
            .map(|f| (f, flags.known(sa, f)))
            .collect();
        let ai = account_a11y || sa_on["a11y_checker_ai_features"];
        let ga2 = account_a11y || sa_on["a11y_checker_ga2_features"];
        features.push(("a11y_checker_ai_table_caption_generation", json!(sa_on["a11y_checker_ai_table_caption_generation"] && ignite && ai)));
        features.push(("a11y_checker_ai_alt_text_generation", json!(sa_on["a11y_checker_ai_alt_text_generation"] && ignite && ai)));
        features.push(("a11y_checker_close_issues", json!(sa_on["a11y_checker_close_issues"] && ga2)));
        features.push(("a11y_checker_additional_resources", json!(sa_on["a11y_checker_additional_resources"] && ga2)));
        features.push(("peer_review_allocation_and_grading", json!(peer_review)));
        let (is_master, is_child) = canvas_db::blueprint_ui::master_and_child(pool, id).await?;
        let blueprint = if can("manage") && (is_master || is_child) {
            blueprint_ui(pool, &facts, &mut flags, &course, is_master, is_child, me, req.ctx.clock.now_naive()).await.map_err(crate::api::Fallback::after_write)?
        } else {
            None
        };
        let name = course.name.clone().unwrap_or_default();
        let chain_rows = canvas_db::page_env_store::account_chain_settings(pool, course.account_id).await?;
        let large_roster = super::env_helpers::course_large_roster(course.settings.as_deref(), &chain_rows);
        // `global_navigation_granted_permissions` on this `@context`
        let global_nav_tools = shell.global_nav_for(|p| <canvas_policy::facts::Course as canvas_policy::Model>::right(p).is_some_and(|r| rights[r]));
        let csp_flag = if course.root_account_id == shell.root.id {
            shell.flag(Owner::Root, "javascript_csp")
        } else {
            flags.get(root, "javascript_csp").await?
        };
        let csp = if csp_flag {
            let mut root_first = account_chain.clone();
            root_first.reverse();
            super::csp::course_policy_with_flag(pool, shell, id, &root_first, true).await?
        } else {
            None
        };
        let (theme, brand_features) = context_theme(req, shell, &mut flags, course.account_id).await?;
        let env = ContextEnv {
            horizon_account,
            theme,
            brand_features,
            global_nav_tools: Some(global_nav_tools),
            asset_string: format!("course_{id}"),
            is_student,
            a11y_checker,
            direct_share: can("direct_share"),
            k6_theme: json!(k6_theme),
            asset_processor_course: json!(flags.get(ctx, "lti_asset_processor_course").await?),
            account_id: course.account_id,
            enhanced_rubrics: flags.get(ctx, "enhanced_rubrics").await?,
            time_zone: course_zone,
            course: Some(super::env::CourseEnv {
                paced: cf.course_paces,
                is_admin,
                ping_url: format!("{}/api/v1/courses/{id}/ping", shell.base_url),
                large_roster,
                features,
                badge,
                badge_write,
                observer_picker: is_observer,
                master_course: is_master,
                blueprint,
                k5_homeroom,
                k5_subject,
                use_classic_font_in_k5,
                horizon,
            }),
            account: None,
            group: None,
            current_context: (can("read") || can("read_as_admin")).then(|| {
                json!({ "id": id, "name": name, "type": "Course", "url": format!("{}/courses/{id}", shell.base_url) })
            }),
            csp,
        };
        let k5_nick = if k5_enabled {
            match settings.str("alt_name").filter(|s| !s.is_empty()) {
                Some(f) => Some(f.to_string()),
                None => canvas_db::courses_rows::course_nickname_for_user(pool, me, id).await?,
            }
        } else {
            None
        };
        let horizon_nick = if horizon {
            Some(match canvas_db::courses_rows::course_nickname_for_user(pool, me, id).await? {
                Some(n) => n,
                None => course.name.clone().unwrap_or_default(),
            })
        } else {
            None
        };
        let k5_display_name = k5_nick
            .clone()
            .unwrap_or_else(|| course.name.clone().unwrap_or_default());
        // `nickname_for(@current_user, :short_name)`
        let crumb_name = match k5_nick {
            Some(n) => n,
            None => match canvas_db::courses_rows::course_nickname_for_user(pool, me, id).await? {
                Some(n) => n,
                None => course.course_code.clone().unwrap_or_default(),
            },
        };
        let crumb = if can("read") {
            Crumb::link(crumb_name, format!("/courses/{id}"))
        } else {
            Crumb::text(crumb_name)
        };
        let term_subtitle = course.term_name.clone().filter(|n| n != "Default Term");
        let editor_buttons = if shell.tools.iter().any(|t| t.placements.iter().any(|p| p == "editor_button")) {
            let chain_rows = canvas_db::page_env_store::account_chain_settings(pool, course.account_id).await?;
            super::rce::editor_buttons(
                pool,
                &shell.base_url,
                shell.shard,
                super::rce::ToolContext::Course(id),
                &chain_rows,
                None,
                can,
                deployments.as_deref(),
            )
            .await
            .map_err(crate::api::Fallback::after_write)?
        } else {
            vec![]
        };
        let top_nav_tools = if shell.lists_top_navigation_tools() {
            let chain_rows = canvas_db::page_env_store::account_chain_settings(pool, course.account_id).await?;
            Some(
                super::rce::top_navigation_tools(
                    pool,
                    shell,
                    super::rce::ToolContext::Course(id),
                    &chain_rows,
                    &gate,
                    |r| rights.get(r).copied().unwrap_or(false),
                )
                .await
                .map_err(crate::api::Fallback::after_write)?,
            )
        } else {
            None
        };
        Ok(CourseShell {
            analytics_2,
            course,
            rights,
            tabs,
            crumb,
            term_subtitle,
            env,
            editor_buttons,
            top_nav_tools,
            hidden_tabs,
            reorder_tabs,
            k5_enabled,
            k5_subject,
            k5_homeroom,
            use_classic_font_in_k5,
            k5_display_name,
            horizon: horizon_nick,
            course_facts: cf,
            config_opt,
        })
    }
}

impl AccountShell {
    /// `account.grants_right?(user, right)`, for a right in
    /// `nav::rights::ACCOUNT` or `extra` of [`AccountShell::load`].
    pub fn can(&self, right: &str) -> bool {
        *self.rights.get(right).unwrap_or_else(|| panic!("account right {right} was not loaded"))
    }

    pub fn tabs(&self) -> &[Tab] {
        &self.tabs
    }

    /// `INST.editorButtons` alone, for a page that sets `@context` and nothing else.
    pub fn into_editor_buttons(self) -> Vec<serde_json::Value> {
        self.editor_buttons
    }

    /// `page` with the account's tabs, its crumbs first, its `INST.editorButtons`, and its `ENV`.
    pub fn page(self, mut page: Page) -> Page {
        let mut crumbs = self.crumbs;
        let mut crumb_ids = self.crumb_ids;
        crumb_ids.resize(crumbs.len(), None);
        crumbs.append(&mut page.crumbs);
        crumb_ids.append(&mut page.crumb_ids);
        page.crumbs = crumbs;
        page.crumb_ids = crumb_ids;
        page.tabs = Some(self.tabs);
        page.context_asset = Some(self.env.asset_string.clone());
        page.context = Some(self.env);
        if page.editor_buttons.is_empty() {
            page.editor_buttons = self.editor_buttons;
        }
        if let Some(t) = self.top_nav_tools {
            t.insert(&mut page.env);
        }
        page
    }

    pub async fn load(req: &Req, shell: &Shell, id: i64, extra: &[&'static str]) -> Result<AccountShell, Fallback> {
        // `AccountsController` runs `reject_student_view_student` first
        if shell.fake_student() {
            return Err(Fallback::unauthorized_at(super::error_pages::ErrorAt {
                reject_student_view: true, ..Default::default()
            }));
        }
        Self::load_with(req, shell, id, extra, false, false).await
    }

    /// [`AccountShell::load`] for the site admin account
    /// (`set_site_admin_context`), with its own tab list.
    pub async fn load_site_admin(req: &Req, shell: &Shell, extra: &[&'static str]) -> Result<AccountShell, Fallback> {
        Self::load_with(req, shell, shell.site_admin, extra, true, true).await
    }

    /// [`AccountShell::load`], or [`AccountShell::load_site_admin`] when `id`
    /// is the Site Admin account: an `AccountsController` page whose action
    /// and view treat Site Admin like any root account.
    pub async fn load_or_site_admin(req: &Req, shell: &Shell, id: i64, extra: &[&'static str]) -> Result<AccountShell, Fallback> {
        if id != shell.site_admin {
            return Self::load(req, shell, id, extra).await;
        }
        if shell.fake_student() {
            return Err(Fallback::unauthorized_at(super::error_pages::ErrorAt {
                reject_student_view: true, ..Default::default()
            }));
        }
        Self::load_site_admin(req, shell, extra).await
    }

    /// [`AccountShell::load`] for an account under another root account. Only
    /// for handlers that read the account's own root account (not `shell.root`).
    pub async fn load_any_root(req: &Req, shell: &Shell, id: i64, extra: &[&'static str]) -> Result<AccountShell, Fallback> {
        if shell.fake_student() {
            return Err(Fallback::unauthorized_at(super::error_pages::ErrorAt {
                reject_student_view: true, ..Default::default()
            }));
        }
        Self::load_with(req, shell, id, extra, true, false).await
    }

    async fn load_with(
        req: &Req,
        shell: &Shell,
        id: i64,
        extra: &[&'static str],
        any_root: bool,
        site_admin: bool,
    ) -> Result<AccountShell, Fallback> {
        Self::load_with_opts(req, shell, id, extra, any_root, site_admin, false).await
    }

    /// [`AccountShell::load`] for a `borderless_lti` page (see [`LoadOpts::borderless`]).
    pub async fn load_borderless(req: &Req, shell: &Shell, id: i64, extra: &[&'static str]) -> Result<AccountShell, Fallback> {
        if shell.fake_student() {
            return Err(Fallback::unauthorized_at(super::error_pages::ErrorAt {
                reject_student_view: true, ..Default::default()
            }));
        }
        Self::load_with_opts(req, shell, id, extra, false, false, true).await
    }

    async fn load_with_opts(
        req: &Req,
        shell: &Shell,
        id: i64,
        extra: &[&'static str],
        any_root: bool,
        site_admin: bool,
        borderless: bool,
    ) -> Result<AccountShell, Fallback> {
        let pool = req.ctx.app.db.default_pool();
        let me = shell.user.id;
        let account = db::account(pool, id).await?.ok_or(Fallback::NOT_FOUND)?;
        // `get_context`'s `Account.active` (a page never sends `account[event]=restore`)
        if account.workflow_state == "deleted" {
            return Err(Fallback::NOT_FOUND);
        }
        let root = account.root_account_id.filter(|&r| r != 0).unwrap_or(account.id);
        if (!any_root && root != shell.root.id) || (id == shell.site_admin) != site_admin {
            return Err(Fallback("account outside the domain root"));
        }
        let is_root = root == id;
        let time_zone = account_time_zone(pool, shell, account.default_time_zone.as_deref(), is_root, root).await?;
        super::layout::preflight_zone(&time_zone)?;
        let facts = load(
            pool,
            &Scope {
                users: vec![UserId(me)],
                accounts: vec![AccountId(shell.root.id), AccountId(shell.site_admin), AccountId(root), AccountId(id)],
                courses: vec![],
            },
        )
        .await?;
        let (horizon_account, horizon_locked) = horizon_account(req, &facts, id).await?;
        let env = flag_env(req, shell);
        let mut flags = Flags::new(&env).await?;
        let ctx = ContextRef::Account(id);
        let sa = ContextRef::Account(shell.site_admin);
        let rootc = ContextRef::Account(root);
        let mut names: Vec<&'static str> = nav::rights::ACCOUNT.to_vec();
        names.extend_from_slice(&["read", "read_as_admin", "participate_as_student"]);
        names.extend_from_slice(extra);
        let account_chain = chain(&facts, id);
        let in_chain = |t: &NavTool| t.context_type == "Account" && account_chain.contains(&t.context_id);
        names.extend(tool_permissions::<canvas_policy::facts::Account>(&shell.tools, "account_navigation", in_chain));
        if shell.lists_top_navigation_tools() {
            names.extend(tool_permissions::<canvas_policy::facts::Account>(&shell.tools, "top_navigation", in_chain));
        }
        names.extend(shell.global_nav_rights::<canvas_policy::facts::Account>());
        let a = &facts.accounts[&AccountId(id)];
        let rights = flags.rights(&facts, a, me, &names, req.ctx.clock.now_naive()).await?;
        let can = |r: &str| rights[r];

        let deployments = if flags.get(rootc, "lti_registrations_next").await? {
            let mut chain_ids = account_chain.clone();
            chain_ids.reverse();
            Some(control_deployments(pool, &chain_ids, None).await?)
        } else {
            None
        };
        let gate = ToolGate {
            deployments: deployments.clone(),
            analytics: flags.get(ctx, "admin_analytics").await?,
        };
        let granted = |p: &str| canvas_policy::facts::Account::right(p).is_some_and(|r| rights[r]);
        let mut tools = tool_tabs(&shell.tools, "account_navigation", gate.clone(), &shell.locale, !is_root, granted, in_chain)
            .map_err(raised_in_layout)?;
        if !borderless {
            tools.extend(lti2_tabs(pool, "Account", id, &account_chain, "account_navigation").await?);
        }
        relabel_item_banks(&mut tools, &shell.locale);
        let quiz_tools = quiz_lti_tabs(&shell.tools, &tools);
        let a11y = flags.get(ctx, "a11y_checker").await? || flags.get(sa, "a11y_checker_ga2_features").await?;
        let stats = flags.get(sa, "a11y_checker_account_statistics").await? && a11y;
        let eportfolios_deprecated = if root == shell.root.id {
            shell.root_settings.get("enable_eportfolios") == Some(&Yaml::Boolean(true))
                && shell.flag(Owner::Root, "eportfolio_deprecation_notice")
        } else {
            facts.accounts.get(&AccountId(root)).is_some_and(|ra| {
                ra.settings.get("enable_eportfolios") == Some(&Yaml::Boolean(true))
            }) && flags.get(rootc, "eportfolio_deprecation_notice").await?
        };
        let af = AccountFacts {
            id,
            root: is_root,
            site_admin,
            allow_sis_import: account.allow_sis_import,
            new_reports_ui: flags.get(ctx, "new_account_reports_ui").await?,
            grading_scheme_updates: flags.get(sa, "grading_scheme_updates").await?,
            a11y_statistics: stats,
            branding_allowed: branding_allowed(&facts, id, is_root),
            sub_account_apps: flags.get(rootc, "canvas_apps_sub_account_access").await?
                && flags.get(rootc, "lti_registrations_usage_data").await?,
            // `can_see_admin_tools_tab?` is false on site admin
            admin_tools: !site_admin && ["undelete_courses", "view_course_changes", "view_grade_changes", "view_notifications"]
                .iter()
                .any(|p| manageable(&facts, &flags, id, is_root, p) && can(p)),
            eportfolios_deprecated,
            release_notes: site_admin && crate::release_note::enabled(&req.ctx).await,
            tools,
        };
        let links = if flags.get(rootc, "nav_menu_links").await? {
            db::account_menu_links(pool, &account_chain, false).await?
                .into_iter().map(|(id, label, url)| nav::Tab::menu_link(id, &label, url)).collect()
        } else {
            vec![]
        };
        let mut tabs = nav::account_tabs_with_links(&af, &can, links);
        if !quiz_tools.is_empty()
            && (!flags.get(sa, "new_quizzes_account_course_level_item_banks").await? || !flags.get(ctx, "quizzes_next").await?)
        {
            tabs.retain(|t| !matches!(t.id, TabId::Tool(i) if quiz_tools.contains(&i)));
        }

        if flags.get(ctx, "new_quizzes_native_experience").await? {
            let banks = crate::i18n::t(&shell.locale, "tabs.item_banks", "Item Banks", &[]);
            nav::override_item_banks(&mut tabs, &banks, &format!("/accounts/{id}/banks"), false);
        }

        // get_context's crumbs: the readable ancestors, then the account
        let mut crumbs = vec![];
        let mut crumb_ids = vec![];
        if !is_root {
            let mut readable: Vec<(i64, String)> = vec![];
            // `load` adds every scope account's parent chain
            for (aid, acc) in account_chain.iter().filter_map(|&aid| Some((aid, facts.accounts.get(&AccountId(aid))?))) {
                let can_read = if aid == id {
                    can("read")
                } else {
                    flags.rights(&facts, acc, me, &["read"], req.ctx.clock.now_naive()).await?["read"]
                };
                if can_read {
                    let acc_name = if aid == id {
                        account.name.clone().unwrap_or_default()
                    } else {
                        db::account(pool, aid).await?.and_then(|a| a.name).unwrap_or_default()
                    };
                    readable.push((aid, acc_name));
                }
            }
            if !readable.is_empty() {
                readable.remove(0);
            }
            let (anc_crumbs, anc_ids) = ancestor_crumbs(readable, &shell.base_url);
            crumbs.extend(anc_crumbs);
            crumb_ids.extend(anc_ids);
        }
        let name = account.name.clone().unwrap_or_default();
        // `Account#to_param`
        let param = if site_admin { "site_admin".to_string() } else { id.to_string() };
        crumbs.push(if can("read") { Crumb::link(name.clone(), format!("/accounts/{param}")) } else { Crumb::text(name.clone()) });
        crumb_ids.push(None);
        // `global_navigation_granted_permissions` on this `@context`
        let global_nav_tools = shell.global_nav_for(|p| <canvas_policy::facts::Account as canvas_policy::Model>::right(p).is_some_and(|r| rights[r]));
        let csp_flag = if root == shell.root.id {
            shell.flag(Owner::Root, "javascript_csp")
        } else {
            flags.get(rootc, "javascript_csp").await?
        };
        let csp = if csp_flag {
            let mut root_first = account_chain.clone();
            root_first.reverse();
            super::csp::account_policy(pool, shell, &root_first, true).await?
        } else {
            None
        };
        let (theme, brand_features) = context_theme(req, shell, &mut flags, id).await?;
        let env = ContextEnv {
            horizon_account,
            theme,
            brand_features,
            global_nav_tools: Some(global_nav_tools),
            asset_string: format!("account_{id}"),
            is_student: false,
            a11y_checker: false,
            direct_share: false,
            k6_theme: json!(flags.get(ctx, "canvas_k6_theme").await?),
            asset_processor_course: json!(flags.get(ctx, "lti_asset_processor_course").await?),
            account_id: id,
            enhanced_rubrics: flags.get(ctx, "enhanced_rubrics").await?,
            time_zone,
            course: None,
            account: Some(super::env::AccountEnv {
                has_courses: db::account_has_courses(pool, id, is_root).await?,
                horizon_locked,
            }),
            group: None,
            current_context: (can("read") || can("read_as_admin")).then(|| {
                json!({ "id": id, "name": name, "type": "Account", "url": format!("{}/accounts/{param}", shell.base_url) })
            }),
            csp,
        };
        let editor_buttons = if shell.tools.iter().any(|t| t.placements.iter().any(|p| p == "editor_button")) {
            let chain_rows = canvas_db::page_env_store::account_chain_settings(pool, id).await?;
            super::rce::editor_buttons(
                pool,
                &shell.base_url,
                shell.shard,
                super::rce::ToolContext::Account(id),
                &chain_rows,
                None,
                can,
                deployments.as_deref(),
            )
            .await?
        } else {
            vec![]
        };
        let top_nav_tools = if shell.lists_top_navigation_tools() {
            let chain_rows = canvas_db::page_env_store::account_chain_settings(pool, id).await?;
            Some(
                super::rce::top_navigation_tools(
                    pool,
                    shell,
                    super::rce::ToolContext::Account(id),
                    &chain_rows,
                    &gate,
                    |r| rights.get(r).copied().unwrap_or(false),
                )
                .await?,
            )
        } else {
            None
        };
        Ok(AccountShell { account, rights, tabs, crumbs, crumb_ids, env, editor_buttons, top_nav_tools })
    }
}

/// A group page's `@context`.
pub struct GroupShell {
    pub group: NavGroup,
    pub parent_course: Option<NavCourse>,
    pub parent_account: Option<NavAccount>,
    /// Effective account id (`effective_account_attribute(@context, :id)`).
    pub account_id: i64,
    /// `Facts` loaded via `load_groups` for this group, its parent context, and the user.
    pub facts: Facts,
    /// Whether the user has a `group_memberships` row for this group (`@context_membership`).
    pub has_membership_row: bool,
    rights: HashMap<&'static str, bool>,
    tabs: Vec<Tab>,
    crumb: Crumb,
    parent_crumb: Option<Crumb>,
    env: ContextEnv,
    editor_buttons: Vec<serde_json::Value>,
}

impl GroupShell {
    /// `group.grants_right?(user, right)`, for a right in
    /// `nav::rights::GROUP` or `extra` of [`GroupShell::load`].
    pub fn can(&self, right: &str) -> bool {
        *self.rights.get(right).unwrap_or_else(|| panic!("group right {right} was not loaded"))
    }

    /// Checked version of [`GroupShell::can`]: returns `None` if `right` was not loaded.
    pub fn try_can(&self, right: &str) -> Option<bool> {
        self.rights.get(right).copied()
    }

    /// The tabs `tab_enabled?` reads.
    pub fn tabs(&self) -> &[Tab] {
        &self.tabs
    }

    /// `tab_enabled?(id, no_render: true)` for a built-in `GROUP_TAB_*` constant.
    pub fn tab_enabled(&self, id: i64) -> bool {
        self.tabs.iter().any(|t| t.id == TabId::Builtin(id))
    }

    /// `RceContext::Group` for handlers that call `rce_js_env`.
    pub fn rce_context(&self) -> super::rce::RceContext {
        super::rce::RceContext::Group {
            account_id: Some(self.account_id),
            can_upload_files: self.try_can("manage_files_add").unwrap_or(false),
            can_edit_files: self.try_can("manage_files_edit").unwrap_or(false),
        }
    }

    /// `page` with the group's tabs, its crumb first (matching `get_context`), and its `ENV`.
    pub fn page(self, mut page: Page) -> Page {
        page.crumbs.insert(0, self.crumb);
        if !page.crumb_ids.is_empty() {
            page.crumb_ids.insert(0, None);
        }
        page.tabs = Some(self.tabs);
        page.context_asset = Some(self.env.asset_string.clone());
        page.context = Some(self.env);
        if page.editor_buttons.is_empty() {
            page.editor_buttons = self.editor_buttons;
        }
        page
    }

    /// Like [`GroupShell::page`], prepending the parent course/account crumb
    /// before the group crumb (matching `GroupsController#show`).
    pub fn page_with_parent_crumb(self, mut page: Page) -> Page {
        let mut prefix = Vec::with_capacity(2);
        if let Some(pc) = self.parent_crumb {
            prefix.push(pc);
        }
        prefix.push(self.crumb);
        let n = prefix.len();
        prefix.append(&mut page.crumbs);
        page.crumbs = prefix;
        if !page.crumb_ids.is_empty() {
            let mut ids = vec![None; n];
            ids.append(&mut page.crumb_ids);
            page.crumb_ids = ids;
        }
        page.tabs = Some(self.tabs);
        page.context_asset = Some(self.env.asset_string.clone());
        page.context = Some(self.env);
        if page.editor_buttons.is_empty() {
            page.editor_buttons = self.editor_buttons;
        }
        page
    }

    pub async fn load(req: &Req, shell: &Shell, id: i64, extra: &[&'static str]) -> Result<GroupShell, Fallback> {
        Self::load_with(req, shell, id, extra, false).await
    }

    pub async fn load_any_root(req: &Req, shell: &Shell, id: i64, extra: &[&'static str]) -> Result<GroupShell, Fallback> {
        Self::load_with(req, shell, id, extra, true).await
    }

    async fn load_with(
        req: &Req,
        shell: &Shell,
        id: i64,
        extra: &[&'static str],
        any_root: bool,
    ) -> Result<GroupShell, Fallback> {
        // `Group#time_zone` (`delegate :time_zone, to: :context`) with no context row
        let context_nil = || {
            Fallback::raised("Module::DelegationError", "Group#time_zone delegated to context.time_zone, but context is nil".into())
        };
        let pool = req.ctx.app.db.default_pool();
        let me = shell.user.id;
        // `get_context`'s `Group.active`
        let group = db::group(pool, id).await?.filter(|g| g.workflow_state != "deleted").ok_or(Fallback::NOT_FOUND)?;
        if !any_root && group.root_account_id != shell.root.id {
            return Err(Fallback("group outside the domain root"));
        }
        // `Group#time_zone` delegates to the group's context
        let time_zone;
        let (parent_course, parent_account, account_id, parent_ctx_ref, parent_crumb) =
            match group.context_type.as_str() {
                "Course" => {
                    // a deleted course is still the group's context
                    let c = db::course(pool, group.context_id).await?.ok_or_else(context_nil)?;
                    time_zone = course_time_zone(pool, shell, c.time_zone.as_deref(), c.root_account_id).await?;
                    let crumb = Crumb::link(
                        c.course_code.clone().unwrap_or_default(),
                        format!("/courses/{}", c.id),
                    );
                    let aid = c.account_id;
                    let cref = ContextRef::Course(c.id);
                    (Some(c), None, aid, cref, Some(crumb))
                }
                "Account" => {
                    let a = db::account(pool, group.context_id).await?.ok_or_else(context_nil)?;
                    let a_root = a.root_account_id.filter(|&r| r != 0).unwrap_or(a.id);
                    time_zone = account_time_zone(pool, shell, a.default_time_zone.as_deref(), a_root == a.id, a_root).await?;
                    let crumb = Crumb::link(
                        a.name.clone().unwrap_or_default(),
                        format!("/accounts/{}", a.id),
                    );
                    let aid = a.id;
                    let cref = ContextRef::Account(a.id);
                    (None, Some(a), aid, cref, Some(crumb))
                }
                // `belongs_to :context` only allows a course or an account
                _ => return Err(context_nil()),
            };
        super::layout::preflight_zone(&time_zone)?;

        let mut accounts = vec![
            AccountId(shell.root.id),
            AccountId(shell.site_admin),
            AccountId(group.root_account_id),
            AccountId(account_id),
        ];
        let mut courses = vec![];
        if let Some(c) = &parent_course {
            accounts.push(AccountId(c.root_account_id));
            courses.push(CourseId(c.id));
        } else if let Some(a) = &parent_account {
            if let Some(r) = a.root_account_id.filter(|&r| r != 0) {
                accounts.push(AccountId(r));
            }
        }

        let facts = load_groups(
            pool,
            &GroupScope {
                users: vec![UserId(me)],
                accounts,
                courses,
                groups: vec![id],
                ..Default::default()
            },
        )
        .await?;
        let pg = facts.group_facts.groups.get(&id).ok_or(Fallback::NOT_FOUND)?;

        let env = flag_env(req, shell);
        let mut flags = Flags::new(&env).await?;
        let now = req.ctx.clock.now_naive();

        let mut names: Vec<&'static str> = nav::rights::GROUP.to_vec();
        names.extend_from_slice(extra);
        // `ContextExternalTool.visible?` for the editor buttons
        names.push("participate_as_student");
        names.extend(shell.global_nav_rights::<canvas_policy::enrollment_facts::Group>());
        let rights = flags.rights(&facts, pg, me, &names, now).await?;
        let can = |r: &str| rights[r];

        let account_chain = chain(&facts, account_id);
        let mut content = db::group_content(pool, id, &group.context_type, group.context_id, &account_chain).await?;
        // ContextToolFinder recurses to the parent. The group's context
        // control path is the parent course's or account's.
        let in_group = |t: &NavTool| {
            (t.context_type == "Group" && t.context_id == id)
                || (t.context_type == group.context_type && t.context_id == group.context_id)
                || (t.context_type == "Account" && account_chain.contains(&t.context_id))
        };
        let deployments = if shell.tools.iter().any(|t| in_group(t) && t.lti_version != "1.1"
            && t.placements.iter().any(|p| matches!(p.as_str(), "editor_button" | "conference_selection")))
            && flags.get(ContextRef::Account(group.root_account_id), "lti_registrations_next").await?
        {
            let root_first: Vec<_> = account_chain.iter().rev().copied().collect();
            let course = (group.context_type == "Course").then_some(group.context_id);
            Some(control_deployments(pool, &root_first, course).await?)
        } else {
            None
        };
        content.conference_lti = flags.get(ContextRef::Account(shell.site_admin), "conference_selection_lti_placement").await?
            && shell.tools.iter().any(|t| {
                in_group(t) && t.placements.iter().any(|p| p == "conference_selection")
                    && (t.lti_version == "1.1" || deployments.as_ref().is_none_or(|d| d.contains(&t.id)))
            });
        let new_collaborations = flags.get(parent_ctx_ref, "new_collaborations").await?;
        let gf = GroupFacts { id, new_collaborations, content };
        let tabs = nav::group_tabs(&gf, &can);

        let k6_theme = flags.get(parent_ctx_ref, "canvas_k6_theme").await?;
        let asset_processor_course = flags.get(parent_ctx_ref, "lti_asset_processor_course").await?;

        let group_information = if can("manage") {
            if let Some(cat_id) = group.group_category_id {
                let mut rows = db::group_category_active_groups(pool, cat_id).await?;
                rows.sort_by(|a, b| a.1.cmp(&b.1));
                Some(
                    rows.into_iter()
                        .map(|(gid, label)| json!({ "id": gid, "label": label }))
                        .collect(),
                )
            } else {
                None
            }
        } else {
            None
        };

        let has_membership_row = db::user_has_group_membership_row(pool, id, me).await?;

        // `editor_buttons`: the group's tools, then its course's or account's
        let editor_buttons = if shell.tools.iter().any(|t| t.placements.iter().any(|p| p == "editor_button")) {
            let tool_context = if group.context_type == "Course" {
                super::rce::ToolContext::Course(group.context_id)
            } else {
                super::rce::ToolContext::Account(group.context_id)
            };
            let chain_rows = canvas_db::page_env_store::account_chain_settings(pool, account_id).await?;
            super::rce::editor_buttons(
                pool,
                &shell.base_url,
                shell.shard,
                tool_context,
                &chain_rows,
                Some(id),
                can,
                deployments.as_deref(),
            )
            .await?
        } else {
            vec![]
        };

        let gname = group.name.clone().unwrap_or_default();
        let crumb = if can("read") {
            Crumb::link(gname.clone(), format!("/groups/{id}"))
        } else {
            Crumb::text(gname.clone())
        };

        // `global_navigation_granted_permissions` on this `@context`
        let global_nav_tools = shell.global_nav_for(|p| <canvas_policy::enrollment_facts::Group as canvas_policy::Model>::right(p).is_some_and(|r| rights[r]));
        let csp = if group.context_type == "Course" {
            let csp_flag = if group.root_account_id == shell.root.id {
                shell.flag(Owner::Root, "javascript_csp")
            } else {
                flags.get(ContextRef::Account(group.root_account_id), "javascript_csp").await?
            };
            if csp_flag {
                let mut root_first = account_chain.clone();
                root_first.reverse();
                super::csp::course_policy_with_flag(pool, shell, group.context_id, &root_first, true).await?
            } else {
                None
            }
        } else {
            shell.root_csp.clone()
        };
        let (theme, brand_features) = context_theme(req, shell, &mut flags, account_id).await?;
        let env = ContextEnv {
            horizon_account: false,
            theme,
            brand_features,
            global_nav_tools: Some(global_nav_tools),
            asset_string: format!("group_{id}"),
            is_student: false,
            a11y_checker: false,
            direct_share: false,
            k6_theme: json!(k6_theme),
            asset_processor_course: json!(asset_processor_course),
            account_id,
            enhanced_rubrics: false,
            time_zone,
            course: None,
            account: None,
            group: Some(super::env::GroupEnv { group_information }),
            current_context: (can("read") || can("read_as_admin")).then(|| {
                json!({
                    "id": id,
                    "name": gname,
                    "type": "Group",
                    "url": format!("{}/groups/{id}", shell.base_url),
                })
            }),
            csp,
        };

        Ok(GroupShell {
            group,
            parent_course,
            parent_account,
            account_id,
            facts,
            has_membership_row,
            rights,
            tabs,
            crumb,
            parent_crumb,
            env,
            editor_buttons,
        })
    }
}

fn flag_env<'a>(req: &'a Req, shell: &Shell) -> Env<'a> {
    Env {
        pool: req.ctx.app.db.default_pool(),
        registry: &req.ctx.app.flags,
        site_admin_id: Some(shell.site_admin),
        domain_root_account_id: Some(shell.root.id),
        local: req.ctx.app.test_mode,
    }
}

/// The account and its parents, as raw ids.
fn chain(facts: &Facts, id: i64) -> Vec<i64> {
    let mut out = vec![id];
    while let Some(p) = facts.accounts.get(&AccountId(*out.last().unwrap())).and_then(|a| a.parent) {
        out.push(p.0);
    }
    out
}

/// Account#horizon_account? and #horizon_account_locked?. A lock is
/// inherited only if an ancestor set it.
async fn horizon_account(req: &Req, facts: &Facts, id: i64) -> Result<(bool, Option<bool>), Fallback> {
    if !chain(facts, id).iter().any(|a| facts.accounts.get(&AccountId(*a)).is_some_and(|a| a.settings.get("horizon_account").is_some())) {
        return Ok((false, Some(false)));
    }
    let rows = canvas_db::page_env_store::account_chain_settings(req.ctx.app.db.default_pool(), id).await?;
    let (value, locked) = super::env_helpers::account_inherited_bool_locked(&rows, "horizon_account", false);
    let on = value && crate::policy_flags::enabled(&req.ctx, ContextRef::Account(id), "horizon_course_setting").await?;
    let parents = rows.split_last().map_or(&[][..], |(_, p)| p);
    let (_, inherited) = super::env_helpers::account_inherited_bool_locked(parents, "horizon_account", false);
    // Ruby's locked && inherited is nil for a lock on self.
    Ok((on, (!locked || inherited).then_some(inherited)))
}

/// `Account#branding_allowed?`: a root, or a sub-account whose root lets
/// sub-accounts brand.
fn branding_allowed(facts: &Facts, id: i64, root: bool) -> bool {
    root || {
        let r = facts.accounts[&AccountId(id)].root.expect("sub-account root");
        facts.accounts[&r].settings.truthy("sub_account_includes")
    }
}

/// `RoleOverride.manageable_permissions(account)` includes `name`.
fn manageable(facts: &Facts, flags: &Flags, id: i64, root: bool, name: &str) -> bool {
    use canvas_policy::registry::AccountOnly;
    let Some(p) = canvas_policy::registry::get(name) else { return false };
    match p.account_only {
        Some(AccountOnly::SiteAdmin) => return false,
        Some(AccountOnly::Root) if !root => return false,
        _ => {}
    }
    p.account_allows.is_none_or(|allows| {
        let policy = Policy::new(facts, &flags.policy, chrono::Utc::now().naive_utc());
        allows(&policy, AccountId(id))
    })
}

/// `tab_configuration`: each entry's id and `hidden`.
pub(crate) fn tab_configuration(text: Option<&str>) -> Result<Vec<(TabId, bool)>, Fallback> {
    Ok(tab_configuration_opt(text)?.into_iter().map(|(id, h)| (id, h.unwrap_or(false))).collect())
}

/// `tab_configuration`: each entry's id and optional `hidden` flag (preserving
/// absence of the `:hidden` key in the YAML hash for `ENV.TABS`).
pub(crate) fn tab_configuration_opt(text: Option<&str>) -> Result<Vec<(TabId, Option<bool>)>, Fallback> {
    let Some(text) = text.filter(|t| !t.trim().is_empty()) else { return Ok(vec![]) };
    use canvas_core::yaml::Value as Y;
    let doc = crate::api::raised::yaml(text)?;
    if matches!(doc, Y::Nil) {
        return Ok(vec![]);
    }
    let items = doc.as_array().ok_or(Fallback::TEMPLATE_ERROR)?;
    let mut out = vec![];
    for item in items {
        if matches!(item, Y::Nil) {
            continue;
        }
        // Course#tabs_available discards obsolete ids that no longer
        // match any of the built-in or external tabs.
        let id = match item.get("id") {
            Some(Y::Int(i)) => TabId::Builtin(*i),
            Some(Y::Str(s)) => {
                let Some(id) = [
                    ("context_external_tool_", TabId::Tool as fn(i64) -> TabId),
                    ("lti/message_handler_", TabId::MessageHandler),
                    ("nav_menu_link_", TabId::NavMenuLink),
                ].into_iter().find_map(|(prefix, make)| {
                    let n = s.strip_prefix(prefix)?;
                    let id: i64 = n.parse().ok()?;
                    (id.to_string() == n).then(|| make(id))
                }) else { continue };
                id
            }
            _ if item.as_hash().is_some() => continue,
            _ => return Err(Fallback::TEMPLATE_ERROR),
        };
        let hidden = match item.get("hidden") {
            None | Some(Y::Nil) => None,
            Some(Y::Bool(b)) => Some(*b),
            Some(_) => Some(true),
        };
        out.push((id, hidden));
    }
    Ok(out)
}

/// `Lti::ContextControl.self_and_all_parent_paths(context)` (`a1.a2.c3.`,
/// root first) and the deployments available there.
pub(crate) async fn control_deployments(pool: &canvas_db::PgPool, root_first: &[i64], course: Option<i64>) -> Result<Vec<i64>, Fallback> {
    let mut paths = vec![];
    let mut path = String::new();
    for a in root_first {
        path.push_str(&format!("a{a}."));
        paths.push(path.clone());
    }
    if let Some(c) = course {
        path.push_str(&format!("c{c}."));
        paths.push(path);
    }
    Ok(canvas_db::nav_tabs::available_deployment_ids(pool, &paths).await?)
}

/// `ContextExternalTool::ADMIN_ANALYTICS`.
const ADMIN_ANALYTICS: &str = "admin-analytics";

/// What [`tool_tabs`] reads besides the tools.
#[derive(Clone)]
pub(crate) struct ToolGate {
    /// With the root's `lti_registrations_next`, the 1.3 deployments an
    /// available `Lti::ContextControl` keeps
    /// (`ToolFinderUtils.filter_by_unavailable_context_controls`).
    pub deployments: Option<Vec<i64>>,
    /// `feature_flag_enabled?` for the admin analytics tool: `analytics_2`
    /// on a course, `admin_analytics` on an account.
    pub analytics: bool,
}

impl ToolGate {
    pub(super) fn allows(&self, tool: &NavTool) -> bool {
        (tool.lti_version == "1.1" || self.deployments.as_ref().is_none_or(|ids| ids.contains(&tool.id)))
            && (tool.tool_id.as_deref() != Some(ADMIN_ANALYTICS) || self.analytics)
    }
}

/// A User context lists the tools of User#account. Resolve the permissions
/// on that account, which may differ from the domain root.
pub(super) async fn user_top_navigation_tools(req: &Req, shell: &Shell) -> Result<super::rce::TopNavigation, Fallback> {
    let me = shell.me();
    let account = shell.facts.pseudonyms.iter()
        .find(|p| p.user == me && p.active)
        .map_or(shell.facts.default_account, |p| p.account);
    account_top_navigation_tools(req, shell, account).await
}

/// `ENV.top_navigation_tools` for an `@context` that is another user, whose
/// `User#account` is `account` (the default account when it is `None`), put
/// into `env` in place of the shell's empty list.
pub(crate) async fn insert_other_user_top_navigation_tools(
    req: &Req,
    shell: &Shell,
    account: Option<i64>,
    env: &mut serde_json::Map<String, serde_json::Value>,
) -> Result<(), Fallback> {
    let account = account.map_or(shell.facts.default_account, AccountId);
    account_top_navigation_tools(req, shell, account).await?.insert(env);
    Ok(())
}

async fn account_top_navigation_tools(req: &Req, shell: &Shell, account: AccountId) -> Result<super::rce::TopNavigation, Fallback> {
    let me = shell.me();
    let pool = req.ctx.app.db.default_pool();
    let chain = canvas_db::page_env_store::account_chain_settings(pool, account.0).await?;
    let ids: Vec<_> = chain.iter().map(|a| a.id).collect();
    let Some(&root) = ids.first() else { return Ok(Default::default()) };
    let in_chain = |t: &NavTool| t.context_type == "Account" && ids.contains(&t.context_id);
    let mut names = tool_permissions::<canvas_policy::facts::Account>(&shell.tools, "top_navigation", in_chain);
    names.extend(["read_as_admin", "participate_as_student"]);
    let env = flag_env(req, shell);
    let mut flags = Flags::new(&env).await?;
    let facts = load(pool, &Scope {
        users: vec![me],
        accounts: vec![account, AccountId(root), AccountId(shell.site_admin)],
        courses: vec![],
    }).await?;
    let Some(a) = facts.accounts.get(&account) else { return Ok(Default::default()) };
    let rights = flags.rights(&facts, a, me.0, &names, req.ctx.clock.now_naive()).await?;
    let deployments = if flags.get(ContextRef::Account(root), "lti_registrations_next").await? {
        Some(control_deployments(pool, &ids, None).await?)
    } else {
        None
    };
    let gate = ToolGate { deployments, analytics: flags.get(ContextRef::Account(account.0), "admin_analytics").await? };
    super::rce::top_navigation_tools(
        pool, shell, super::rce::ToolContext::Account(account.0), &chain, &gate,
        |r| rights.get(r).copied().unwrap_or(false),
    ).await
}

/// One tool's settings for a placement, read the way
/// `ContextExternalTool#extension_setting` and `#label_for` read them.
pub(super) struct ToolSettings<'a> {
    tool: &'a NavTool,
    pub(super) s: Settings,
    placement: &'a str,
}

impl<'a> ToolSettings<'a> {
    pub(super) fn new(tool: &'a NavTool, placement: &'a str) -> Self {
        ToolSettings { tool, s: Settings::parse(tool.settings.as_deref()), placement }
    }

    pub(super) fn placement_hash(&self) -> Option<&yaml_rust2::yaml::Hash> {
        match self.s.get(self.placement) {
            Some(Yaml::Hash(h)) => Some(h),
            _ => None,
        }
    }

    fn placement_value(&self, key: &str) -> Option<&Yaml> {
        let settings = self.placement_hash()?;
        settings.get(&Yaml::String(format!(":{key}"))).or_else(|| settings.get(&Yaml::String(key.into())))
    }

    /// `extension_setting(placement, k)`: the placement's value, else the
    /// top-level one (Ruby `||`, so `false` falls through too); nothing at
    /// all without a placement hash.
    pub(super) fn get(&self, k: &str) -> Option<&Yaml> {
        let truthy = |v: &&Yaml| !matches!(v, Yaml::Null | Yaml::Boolean(false));
        self.placement_hash()?;
        self.placement_value(k).filter(truthy).or_else(|| self.s.get(k).filter(truthy))
    }

    /// A string setting, for a key the caller only compares (`visibility`
    /// is validated to a string; others just don't match).
    pub(super) fn str(&self, k: &str) -> Option<&str> {
        self.get(k).and_then(Yaml::as_str)
    }

    /// `extension_setting(placement, :required_permissions)`, which callers
    /// `split(",")`.
    pub(super) fn required_permissions(&self) -> Result<Option<&str>, Fallback> {
        match self.get("required_permissions") {
            None => Ok(None),
            Some(Yaml::String(v)) => Ok(Some(v)),
            Some(v) => Err(Fallback::raised("NoMethodError", super::ruby_yaml::no_method("split", v))),
        }
    }

    /// `value[key]` for a Ruby value read from the settings: `None` for nil.
    fn index<'y>(v: &'y Yaml, key: &str, symbol: bool) -> Result<Option<Cow<'y, Yaml>>, Fallback> {
        match v {
            Yaml::Null | Yaml::BadValue => Ok(None),
            Yaml::Hash(h) => {
                let found = if symbol {
                    h.get(&Yaml::String(format!(":{key}"))).or_else(|| h.get(&Yaml::String(key.into())))
                } else {
                    h.get(&Yaml::String(key.into()))
                };
                Ok(found.map(Cow::Borrowed))
            }
            // `String#[](str)`: the substring when it occurs
            Yaml::String(s) if !symbol => Ok(s.contains(key).then(|| Cow::Owned(Yaml::String(key.into())))),
            Yaml::String(_) | Yaml::Integer(_) | Yaml::Array(_) => Err(Fallback::raised(
                "TypeError",
                format!("no implicit conversion of {} into Integer", if symbol { "Symbol" } else { "String" }),
            )),
            other => Err(Fallback::raised("NoMethodError", super::ruby_yaml::no_method("[]", other))),
        }
    }

    /// `(labels && labels[lang]) || (labels && labels[lang.split("-").first])`.
    fn label_in(labels: Option<&Yaml>, lang: &str) -> Result<Option<Yaml>, Fallback> {
        let Some(labels) = labels.filter(|v| !matches!(v, Yaml::Null | Yaml::Boolean(false))) else {
            return Ok(None);
        };
        for l in [lang, lang.split('-').next().unwrap_or(lang)] {
            match Self::index(labels, l, false)?.as_deref() {
                None | Some(Yaml::Null | Yaml::Boolean(false)) => {}
                Some(v) => return Ok(Some(v.clone())),
            }
        }
        Ok(None)
    }

    /// `ContextExternalTool#label_for(placement, lang)`: the settings'
    /// value, which need not be a String.
    pub(super) fn label(&self, lang: &str) -> Result<Yaml, Fallback> {
        let present = |v: Option<&Yaml>| v.and_then(super::ruby_yaml::presence).cloned();
        // `settings[key] && settings[key][:labels]`
        let placement = self.s.get(self.placement).filter(|v| !matches!(v, Yaml::Null | Yaml::Boolean(false)));
        let labels = match placement {
            Some(p) => Self::index(p, "labels", true)?,
            None => None,
        };
        if let Some(l) = Self::label_in(labels.as_deref(), lang)? {
            return Ok(l);
        }
        // `settings.dig(key, :text)`: `dig` raises on a value without `dig`
        let text = match placement {
            Some(Yaml::Hash(_)) => Self::index(placement.unwrap(), "text", true)?,
            Some(Yaml::Array(_)) => {
                return Err(Fallback::raised("TypeError", "no implicit conversion of Symbol into Integer".into()));
            }
            Some(_) => {
                let class = super::ruby_yaml::class_name(placement.unwrap());
                return Err(Fallback::raised("TypeError", format!("{class} does not have #dig method")));
            }
            None => None,
        };
        if let Some(t) = present(text.as_deref()) {
            return Ok(t);
        }
        // `default_label`
        if let Some(l) = Self::label_in(self.s.get("labels"), lang)? {
            return Ok(l);
        }
        if let Some(t) = present(self.s.get("text")) {
            return Ok(t);
        }
        Ok(Yaml::String(self.tool.name.clone()))
    }
}

/// `required_permissions` of every tool `scope` keeps with the placement,
/// as the rights `M` names: the ones [`tool_tabs`]'s `granted` reads.
pub(crate) fn tool_permissions<M: Model>(tools: &[NavTool], placement: &str, scope: impl Fn(&NavTool) -> bool) -> Vec<&'static str> {
    let mut out = vec![];
    for t in tools.iter().filter(|t| scope(t) && t.placements.iter().any(|p| p == placement)) {
        if let Ok(Some(perms)) = ToolSettings::new(t, placement).required_permissions() {
            out.extend(perms.split(',').filter_map(M::right));
        }
    }
    out
}

/// A course's or account's place for the tabs API: the course (if any) and
/// its account chain, leaf first.
pub(crate) struct ToolScope<'a> {
    pub course: Option<i64>,
    pub chain: &'a [i64],
}

impl ToolScope<'_> {
    pub(crate) fn has(&self, t: &NavTool) -> bool {
        (t.context_type == "Course" && Some(t.context_id) == self.course)
            || (t.context_type == "Account" && self.chain.contains(&t.context_id))
    }
}

/// A tool whose settings raise while its tab is listed. Rails lists the
/// tabs as the layout renders, after the action's writes; a page shell
/// lists them before the action runs, so Rails answers the request.
pub(super) fn raised_in_layout(f: Fallback) -> Fallback {
    if f.0 == Fallback::RAISED.0 { Fallback("tool tab settings that raise in the layout") } else { f }
}

/// The rights `required_permissions` names on the scope's `placement`
/// tools, for a caller outside the page shell (the tabs API).
pub(crate) fn scope_tool_rights<M: Model>(tools: &[NavTool], placement: &str, scope: &ToolScope) -> Vec<&'static str> {
    tool_permissions::<M>(tools, placement, |t| scope.has(t))
}

/// What `tabs_available` adds for the scope's `placement` tools
/// (`external_tool_tabs`, `lti_apps_tabs`, the Item Banks relabel), as
/// the page shell computes them, and which of them are quiz LTI tools.
/// `lti_next`: the root's `lti_registrations_next`; `analytics`:
/// `analytics_2` on a course, `admin_analytics` on an account.
#[allow(clippy::too_many_arguments)]
pub(crate) async fn scope_tool_tabs(
    pool: &canvas_db::PgPool,
    tools: &[NavTool],
    placement: &str,
    scope: &ToolScope<'_>,
    lti_next: bool,
    analytics: bool,
    sub_account: bool,
    locale: &str,
    granted: impl Fn(&str) -> bool,
) -> Result<(Vec<ToolTab>, Vec<i64>), Fallback> {
    let deployments = if lti_next {
        let mut root_first = scope.chain.to_vec();
        root_first.reverse();
        Some(control_deployments(pool, &root_first, scope.course).await?)
    } else {
        None
    };
    let gate = ToolGate { deployments, analytics };
    let mut tabs = tool_tabs(tools, placement, gate, locale, sub_account, granted, |t| scope.has(t))?;
    let (ctx_type, id) = scope.course.map_or(("Account", scope.chain[0]), |c| ("Course", c));
    tabs.extend(lti2_tabs(pool, ctx_type, id, scope.chain, placement).await?);
    relabel_item_banks(&mut tabs, locale);
    let quiz = quiz_lti_tabs(tools, &tabs);
    Ok((tabs, quiz))
}

/// `Lti::ExternalToolTab#tabs` for the tools `scope` keeps that have the
/// placement and pass `permission_given?` (`granted`, a right of the
/// context) and `feature_flag_enabled?`, sorted by id.
/// `sub_account`: `Account#external_tool_tabs` drops `root_account_only` tools.
#[allow(clippy::too_many_arguments)]
pub(crate) fn tool_tabs(
    tools: &[NavTool],
    placement: &str,
    gate: ToolGate,
    locale: &str,
    sub_account: bool,
    granted: impl Fn(&str) -> bool,
    scope: impl Fn(&NavTool) -> bool,
) -> Result<Vec<ToolTab>, Fallback> {
    let mut out = vec![];
    for t in tools.iter().filter(|t| scope(t) && t.placements.iter().any(|p| p == placement)) {
        if !gate.allows(t) {
            continue;
        }
        let ts = ToolSettings::new(t, placement);
        // `permission_given?`: every comma-separated right (no trimming)
        if let Some(perms) = ts.required_permissions()? {
            if !perms.split(',').all(&granted) {
                continue;
            }
        }
        if sub_account {
            // `account_navigation[:root_account_only].to_s.downcase == "true"`
            let only = ts.placement_hash().and_then(|p| p.get(&Yaml::String("root_account_only".into())));
            let only = match only {
                Some(Yaml::Boolean(b)) => *b,
                Some(Yaml::String(v)) => v.to_lowercase() == "true",
                _ => false,
            };
            if only {
                continue;
            }
        }
        let label = ts.label(locale)?;
        out.push(ToolTab {
            tool_id: t.id,
            label: super::ruby_yaml::to_s(&label),
            raw_label: (!matches!(label, Yaml::String(_))).then(|| super::ruby_yaml::as_json(&label)),
            visibility: ts.str("visibility").map(str::to_string),
            hidden: ts.str("default") == Some("disabled"),
            blank: ts.str("windowTarget") == Some("_blank"),
            lti2: false,
        });
    }
    out.sort_by_key(|t| t.tool_id);
    Ok(out)
}

/// The tabs whose tool is `quiz_lti?`: `AvailableSectionTabs` drops them
/// from the section nav unless `new_quizzes_navigation_placements_enabled?`.
fn quiz_lti_tabs(all: &[NavTool], tabs: &[ToolTab]) -> Vec<i64> {
    tabs.iter()
        .filter(|t| all.iter().any(|x| x.id == t.tool_id && x.tool_id.as_deref() == Some(QUIZ_LTI)))
        .map(|t| t.tool_id)
        .collect()
}

/// `ContextExternalTool::QUIZ_LTI`.
const QUIZ_LTI: &str = "Quizzes 2";

/// `Assignment.sis_grade_export_enabled?(context)` for a course, or the
/// account `account_id` when `course_id` is `None`: the context's `post_grades`
/// flag, or `Lti::AppLaunchCollator.any?(context, [:post_grades])` (a tool in
/// the context's chain with the placement, 1.3 ones kept by an available
/// context control under `lti_registrations_next`, or an LTI 2 handler).
pub async fn sis_grade_export_enabled(req: &Req, shell: &Shell, course_id: Option<i64>, account_id: i64) -> Result<bool, Fallback> {
    let env = flag_env(req, shell);
    let mut flags = Flags::new(&env).await?;
    let ctx = course_id.map_or(ContextRef::Account(account_id), ContextRef::Course);
    if flags.get(ctx, "post_grades").await? {
        return Ok(true);
    }
    let pool = req.ctx.app.db.default_pool();
    let root_first: Vec<i64> =
        canvas_db::page_env_store::account_chain_settings(pool, account_id).await?.iter().map(|a| a.id).collect();
    let root = *root_first.first().ok_or_else(|| Fallback::nil_method("account_chain"))?;
    let tools: Vec<&NavTool> = shell
        .tools
        .iter()
        .filter(|t| {
            t.placements.iter().any(|p| p == "post_grades")
                && ((t.context_type == "Course" && Some(t.context_id) == course_id)
                    || (t.context_type == "Account" && root_first.contains(&t.context_id)))
        })
        .collect();
    if tools.iter().any(|t| t.lti_version == "1.1") {
        return Ok(true);
    }
    if !tools.is_empty() {
        if !flags.get(ContextRef::Account(root), "lti_registrations_next").await? {
            return Ok(true);
        }
        let available = control_deployments(pool, &root_first, course_id).await?;
        if tools.iter().any(|t| available.contains(&t.id)) {
            return Ok(true);
        }
    }
    let mut leaf_first = root_first.clone();
    leaf_first.reverse();
    let (ctx_type, ctx_id) = course_id.map_or(("Account", account_id), |c| ("Course", c));
    let exclude_migrated = flags.get(ContextRef::Account(root), "lti_asset_processor_tii_migration").await?;
    Ok(!db::lti2_nav_apps(pool, ctx_type, ctx_id, &leaf_first, "post_grades", exclude_migrated).await?.is_empty())
}

/// `Lti::MessageHandler.lti_apps_tabs(context, [placement])`.
async fn lti2_tabs(
    pool: &canvas_db::PgPool,
    context_type: &str,
    id: i64,
    account_chain: &[i64],
    placement: &str,
) -> Result<Vec<ToolTab>, Fallback> {
    let apps = db::lti2_nav_apps(pool, context_type, id, account_chain, placement, false).await?;
    Ok(apps
        .into_iter()
        .map(|(mh, label)| ToolTab { tool_id: mh, label, raw_label: None, visibility: None, hidden: false, blank: false, lti2: true })
        .collect())
}

/// `Lti::ResourcePlacement.update_tabs_and_return_item_banks_tab`.
fn relabel_item_banks(tabs: &mut [ToolTab], locale: &str) {
    if let Some(t) = tabs.iter_mut().find(|t| t.label == "Item Banks") {
        t.label = crate::i18n::t(locale, "tabs.item_banks", "Item Banks", &[]);
    }
}

/// Context pages use their own account, including a group's parent course's account.
async fn context_theme(
    req: &Req,
    shell: &Shell,
    flags: &mut Flags<'_>,
    account_id: i64,
) -> Result<(Option<super::brand::Theme>, HashMap<&'static str, bool>), Fallback> {
    let mut features = HashMap::new();
    if account_id == shell.brand_account {
        return Ok((None, features));
    }
    for &name in super::shell::BRAND_ACCOUNT_FEATURES {
        features.insert(name, flags.get(ContextRef::Account(account_id), name).await?);
    }
    let theme = super::brand::resolve(
        &req.ctx, account_id, shell.site_admin, shell.flag(super::Owner::User, "high_contrast"), shell.k12(),
    ).await?;
    Ok((Some(theme), features))
}

/// Flag answers for a page, loaded on demand, plus the ones policy's
/// rules ask for through [`PolicyFlags`].
struct Flags<'a> {
    env: &'a Env<'a>,
    targets: HashMap<ContextRef, Target>,
    known: HashMap<(ContextRef, String), (bool, bool)>,
    /// What policy's rules have asked for, for [`manageable`] to reuse.
    policy: PolicyFlags<'a>,
}

impl<'a> Flags<'a> {
    async fn new(env: &'a Env<'a>) -> Result<Flags<'a>, Fallback> {
        Ok(Flags { env, targets: HashMap::new(), known: HashMap::new(), policy: PolicyFlags::new(env.registry) })
    }

    async fn load(&mut self, ctx: ContextRef, flag: &str) -> Result<(bool, bool), Fallback> {
        if let Some(&v) = self.known.get(&(ctx, flag.to_string())) {
            return Ok(v);
        }
        if !self.targets.contains_key(&ctx) {
            let t = Target::existing(self.env, ctx).await?;
            self.targets.insert(ctx, t);
        }
        let t = &self.targets[&ctx];
        let v = (self.env.feature_enabled(t, flag).await?, self.env.feature_allowed(t, flag).await?);
        self.known.insert((ctx, flag.to_string()), v);
        Ok(v)
    }

    /// `context.feature_enabled?(flag)`.
    async fn get(&mut self, ctx: ContextRef, flag: &str) -> Result<bool, Fallback> {
        Ok(self.load(ctx, flag).await?.0)
    }

    /// An answer [`Flags::get`] already loaded.
    fn known(&self, ctx: ContextRef, flag: &str) -> bool {
        self.known[&(ctx, flag.to_string())].0
    }

    /// `obj.grants_right?(user, right)` for each of `names`; `me` 0 is
    /// [`Shell::load_anonymous`]'s placeholder, a nil user.
    async fn rights<M: Model>(
        &mut self,
        facts: &Facts,
        obj: &M,
        me: i64,
        names: &[&'static str],
        now: chrono::NaiveDateTime,
    ) -> Result<HashMap<&'static str, bool>, Fallback> {
        let answers = self
            .policy
            .settle(self.env, |flags| {
                let p = Policy::new(facts, flags, now);
                names.iter().map(|&r| (r, M::right(r).is_some() && p.grants(obj, (me != 0).then_some(UserId(me)), r))).collect()
            })
            .await?;
        Ok(answers)
    }
}

/// `ApplicationController#load_blueprint_courses_ui` after its `:manage` and
/// master-or-child checks.
#[allow(clippy::too_many_arguments)]
async fn blueprint_ui(
    pool: &canvas_db::PgPool,
    facts: &Facts,
    flags: &mut Flags<'_>,
    course: &NavCourse,
    is_master: bool,
    is_child: bool,
    me: i64,
    now: chrono::NaiveDateTime,
) -> Result<Option<BlueprintUi>, Fallback> {
    use canvas_db::blueprint_ui as bdb;
    let slice = |c: bdb::CourseSlice| json!({ "id": c.id, "name": c.name, "enrollment_term_id": c.enrollment_term_id });
    let this = slice(bdb::course_slice(pool, course.id).await?.ok_or(Fallback::NOT_FOUND)?);
    let master = if is_master {
        this.clone()
    } else {
        // Rails clears a stale is_child_course? cache entry and renders nothing
        let Some(m) = bdb::master_course_for_child(pool, course.id).await? else { return Ok(None) };
        slice(m)
    };
    let mut data = json!({
        "isMasterCourse": is_master,
        "isChildCourse": is_child,
        "accountId": course.account_id,
        "masterCourse": master,
        "course": this,
    });
    if is_master {
        // the course load's scope has the course's account
        let account = &facts.accounts[&AccountId(course.account_id)];
        let can_manage = flags.rights(facts, account, me, &["manage_master_courses"], now).await?["manage_master_courses"];
        let pairs = |rows: Vec<(i64, Option<String>)>| -> Vec<serde_json::Value> {
            rows.into_iter().map(|(id, name)| json!({ "id": id, "name": name })).collect()
        };
        let extra = json!({
            "subAccounts": pairs(bdb::sub_accounts(pool, course.account_id).await?),
            "terms": pairs(bdb::active_terms(pool, course.root_account_id).await?),
            "canManageCourse": can_manage,
            "canAutoPublishCourses": can_manage,
            "itemNotificationFeatureEnabled": flags.get(ContextRef::Account(course.account_id), "blueprint_item_notifications").await?,
        });
        for (k, v) in extra.as_object().expect("object") {
            data[k] = v.clone();
        }
    }
    Ok(Some(BlueprintUi { is_master, data }))
}

/// `ApplicationController#get_context` sub-account ancestor crumbs (after
/// `slice!(0)` removed the first readable element), implementing
/// `MAX_ACCOUNT_LINEAGE_TO_SHOW_IN_CRUMBS = 3`.
fn ancestor_crumbs(mut readable: Vec<(i64, String)>, base_url: &str) -> (Vec<Crumb>, Vec<Option<String>>) {
    let mut crumbs = vec![];
    let mut ids = vec![];
    let count = readable.len();
    readable.reverse();
    for (idx, (aid, acc_name)) in readable.into_iter().enumerate() {
        if idx == 1 && count >= 3 {
            crumbs.push(Crumb::text("..."));
            ids.push(None);
        } else if count >= 3 && idx > 0 && idx <= count - 3 {
            continue;
        } else {
            crumbs.push(Crumb::link(acc_name, format!("{base_url}/accounts/{aid}")));
            ids.push(Some(format!("crumb_account_{aid}")));
        }
    }
    (crumbs, ids)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn nav_tool(id: i64, settings: &str, placements: &[&str]) -> NavTool {
        NavTool {
            id,
            context_type: "Account".into(),
            context_id: 1,
            name: format!("Tool {id}"),
            settings: Some(settings.into()),
            lti_version: "1.1".into(),
            developer_key_id: None,
            tool_id: None,
            domain: None,
            placements: placements.iter().map(|s| s.to_string()).collect(),
        }
    }

    #[test]
    fn tool_label_follows_label_for() {
        let symbol = nav_tool(3, "---\n:course_navigation:\n  :text: Label\n", &["course_navigation"]);
        assert_eq!(ToolSettings::new(&symbol, "course_navigation").label("en").unwrap().as_str(), Some("Label"));
        let t = nav_tool(1, "--- !ruby/hash:ActiveSupport::HashWithIndifferentAccess\ntext: Top\nlabels:\n  es: Arriba\ncourse_navigation: !ruby/hash:ActiveSupport::HashWithIndifferentAccess\n  text: ' '\n  labels:\n    en: Course EN\n", &["course_navigation"]);
        let ts = ToolSettings::new(&t, "course_navigation");
        assert_eq!(ts.label("en").unwrap().as_str(), Some("Course EN"));
        assert_eq!(ts.label("en-GB").unwrap().as_str(), Some("Course EN"));
        // a blank placement text falls through to the tool's labels, then text
        assert_eq!(ts.label("es").unwrap().as_str(), Some("Arriba"));
        assert_eq!(ts.label("fr").unwrap().as_str(), Some("Top"));
        let bare = nav_tool(2, "--- {}\n", &["course_navigation"]);
        assert_eq!(ToolSettings::new(&bare, "course_navigation").label("en").unwrap().as_str(), Some("Tool 2"));
    }

    #[test]
    fn tool_tabs_permissions_root_only_and_settings_fallback() {
        let yaml = |p: &str| format!("---\nvisibility: admins\n{p}:\n  url: http://x\n  required_permissions: manage_grades,read\n  root_account_only: 'TRUE'\n");
        let tools = [nav_tool(2, &yaml("account_navigation"), &["account_navigation"]), nav_tool(1, "---\naccount_navigation:\n  windowTarget: _blank\n", &["account_navigation"])];
        let gate = || ToolGate { deployments: None, analytics: false };
        let all = tool_tabs(&tools, "account_navigation", gate(), "en", false, |_| true, |_| true).unwrap();
        assert_eq!(all.iter().map(|t| t.tool_id).collect::<Vec<_>>(), vec![1, 2]);
        // top-level visibility applies once the placement hash exists
        assert_eq!(all[1].visibility.as_deref(), Some("admins"));
        assert!(all[0].blank && all[0].visibility.is_none());
        let some = tool_tabs(&tools, "account_navigation", gate(), "en", false, |p| p == "read", |_| true).unwrap();
        assert_eq!(some.len(), 1);
        let sub = tool_tabs(&tools, "account_navigation", gate(), "en", true, |_| true, |_| true).unwrap();
        assert_eq!(sub.len(), 1);
    }

    #[test]
    fn sub_account_ancestor_crumbs_ellipsis_matches_rails() {
        let base = "http://127.0.0.1:3000";
        // depth 1: [root]
        let (c, ids) = ancestor_crumbs(vec![(1, "Root".into())], base);
        assert_eq!(c.len(), 1);
        assert_eq!(c[0].name, "Root");
        assert_eq!(c[0].url.as_deref(), Some("http://127.0.0.1:3000/accounts/1"));
        assert_eq!(ids, vec![Some("crumb_account_1".into())]);

        // depth 3: [s2, s1, root] -> Root, ..., s2
        let (c, ids) = ancestor_crumbs(
            vec![(3, "S2".into()), (2, "S1".into()), (1, "Root".into())],
            base,
        );
        assert_eq!(c.iter().map(|x| x.name.as_str()).collect::<Vec<_>>(), vec!["Root", "...", "S2"]);
        assert_eq!(ids, vec![Some("crumb_account_1".into()), None, Some("crumb_account_3".into())]);

        // depth 5: [s4, s3, s2, s1, root] -> Root, ..., s3, s4
        let (c, ids) = ancestor_crumbs(
            vec![
                (5, "S4".into()),
                (4, "S3".into()),
                (3, "S2".into()),
                (2, "S1".into()),
                (1, "Root".into()),
            ],
            base,
        );
        assert_eq!(c.iter().map(|x| x.name.as_str()).collect::<Vec<_>>(), vec!["Root", "...", "S3", "S4"]);
        assert_eq!(
            ids,
            vec![Some("crumb_account_1".into()), None, Some("crumb_account_4".into()), Some("crumb_account_5".into())]
        );
    }

}

/// `SmartSearch.bedrock_client.present?`: `Canvas::AwsCredentialProvider`
/// over `bedrock.yml`'s vault path, else the `bedrock_creds` credential.
pub(crate) async fn bedrock_client_present(ctx: &crate::ctx::Ctx) -> Result<bool, Fallback> {
    let test = ctx.app.test_mode;
    let raw = crate::dynamic_settings::find(None)
        .tree("private")
        .get_failsafe(Some(ctx.app.db.default_pool()), test, "bedrock.yml")
        .await;
    let settings = raw
        .as_deref()
        .and_then(|r| yaml_rust2::YamlLoader::load_from_str(r).ok())
        .and_then(|d| d.into_iter().next())
        .unwrap_or(Yaml::Null);
    let path = &settings["vault_credential_path"];
    if !path.is_badvalue() && !path.is_null() {
        // `Aws::Credentials#set?`
        let (key, secret, _) = crate::vault::aws_credentials(&super::ruby_yaml::to_s(path), test)?;
        return Ok(key.is_some_and(|k| !k.is_empty()) && secret.is_some_and(|s| !s.is_empty()));
    }
    let creds = crate::vault::credential("bedrock_creds", test)?;
    let has = |k: &str| creds.as_ref().and_then(Yaml::as_hash).is_some_and(|h| h.contains_key(&Yaml::String(k.into())));
    Ok(has("aws_access_key_id") && has("aws_secret_access_key"))
}

/// `set_badge_counts_for`, for a user: Rails creates the row on a first visit
/// and refreshes it after the 30-minute TTL. `@set_badge_counts`
/// is set only for an HTML request. The row's root account is the
/// course's (`set_root_account_id`). Reads only: the row is written by
/// [`BadgeWrite::apply`] once the layout renders, as Rails does.
async fn badge_for(
    req: &Req,
    shell: &Shell,
    id: i64,
    course_root: i64,
    is_student: bool,
) -> Result<(Option<i32>, Option<BadgeWrite>), Fallback> {
    if shell.anonymous || !req.html_format {
        return Ok((None, None));
    }
    let pool = req.ctx.app.db.default_pool();
    let me = shell.user.id;
    let now = req.ctx.clock.now_naive();
    let write = |count, insert| BadgeWrite { course: id, user: me, count, root_account: course_root, now, insert };
    Ok(match db::badge_count(pool, id, me).await? {
        Some(b) if (now - b.updated_at).num_seconds() < 1800 => (Some(b.unread_count), None),
        Some(b) => {
            let count = if is_student { db::unread_submission_count(pool, id, me).await? } else { 0 };
            (Some(count), (count != b.unread_count).then(|| write(count, false)))
        }
        None => {
            let count = if is_student { db::unread_submission_count(pool, id, me).await? } else { 0 };
            (Some(count), Some(write(count, true)))
        }
    })
}

/// A `Submission` `ContentParticipationCount` row to create or refresh.
pub struct BadgeWrite {
    course: i64,
    user: i64,
    count: i32,
    root_account: i64,
    now: chrono::NaiveDateTime,
    insert: bool,
}

impl BadgeWrite {
    pub async fn apply(&self, pool: &canvas_db::PgPool) -> Result<(), canvas_db::Error> {
        if self.insert {
            db::upsert_badge_count(pool, self.course, self.user, self.count, self.root_account, self.now).await
        } else {
            db::update_badge_count(pool, self.course, self.user, self.count, self.now).await
        }
    }
}

/// `Course#time_zone` as `ENV.CONTEXT_TIMEZONE` names it: the course's
/// zone, else its root account's `default_time_zone`.
async fn course_time_zone(pool: &canvas_db::PgPool, shell: &Shell, stored: Option<&str>, root_id: i64) -> Result<String, Fallback> {
    if let Some(z) = stored.and_then(crate::time_parse::known_zone) {
        return Ok(z.iana);
    }
    account_time_zone(pool, shell, None, false, root_id).await
}

/// `Account#default_time_zone`: its own, a root's default, else its root's.
async fn account_time_zone(
    pool: &canvas_db::PgPool,
    shell: &Shell,
    stored: Option<&str>,
    is_root: bool,
    root_id: i64,
) -> Result<String, Fallback> {
    if stored.is_some() || is_root {
        return Ok(crate::time_parse::account_zone(stored).iana);
    }
    let root_tz = if root_id == shell.root.id {
        shell.root.default_time_zone.clone()
    } else {
        canvas_db::accounts::layout(pool, root_id).await?.ok_or_else(|| Fallback::nil_method("default_time_zone"))?.default_time_zone
    };
    Ok(crate::time_parse::account_zone(root_tz.as_deref()).iana)
}
