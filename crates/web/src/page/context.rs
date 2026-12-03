//! Course and account page shells: what `get_context` and the layout add
//! for a page whose `@context` is a course or an account. A handler loads
//! one with [`CourseShell::load`] or [`AccountShell::load`], checks its own
//! rights with `can`, and hands its [`Page`] to `page` for the tabs, crumbs
//! and context `ENV`. See rust/docs/page-shell.md.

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
    /// `ENV.top_navigation_tools`, when a tool has that placement (only
    /// a `borderless_lti` page lets one through [`tools_supported`]).
    top_nav_tools: Option<Vec<serde_json::Value>>,
    hidden_tabs: Vec<TabId>,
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
    /// A course `time_zone` other than UTC: the shell sets
    /// `ENV.CONTEXT_TIMEZONE`; the page must format any course-zone times.
    pub time_zone: bool,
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
    /// `ENV.top_navigation_tools`, when a tool has that placement (only
    /// a `borderless_lti` page lets one through [`tools_supported`]).
    top_nav_tools: Option<Vec<serde_json::Value>>,
}

impl CourseShell {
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
            page.env.entry("top_navigation_tools").or_insert(serde_json::json!(t));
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
            page.env.entry("top_navigation_tools").or_insert(serde_json::json!(t));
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
        let LoadOpts { any_root, k5: allow_k5, horizon: allow_horizon, borderless, time_zone: allow_tz } = opts;
        let pool = req.ctx.app.db.default_pool();
        let me = shell.user.id;
        let course = db::course(pool, id).await?.ok_or(Fallback("course row"))?;
        // `Course.active`; other root accounts only for handlers that opt in
        if course.workflow_state == "deleted" || (!any_root && course.root_account_id != shell.root.id) {
            return Err(Fallback("course state or root"));
        }
        if !allow_k5 && canvas_db::unported::k5_course(pool, id).await? {
            return Err(Fallback("k5 course"));
        }
        if course.homeroom_course && !allow_k5 {
            return Err(Fallback("horizon or homeroom course"));
        }
        let course_zone = crate::routes::calendar::tz::CalTz::resolve(course.time_zone.as_deref())?;
        if !allow_tz && !course_zone.is_utc() {
            return Err(Fallback("course time zone"));
        }
        if !borderless && db::unported_tab_sources(pool).await? {
            return Err(Fallback("LTI 2 apps or plugin settings"));
        }
        let config_opt = tab_configuration_opt(course.tab_configuration.as_deref())?;
        let config: Vec<(TabId, bool)> = config_opt.iter().map(|(id, h)| (id.clone(), h.unwrap_or(false))).collect();
        let hidden_tabs: Vec<TabId> = config.iter().filter(|(_, h)| *h).map(|(id, _)| id.clone()).collect();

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
        for (c, f) in [(ctx, "smart_search"), (ctx, "youtube_migration"), (ctx, "new_quizzes_native_experience"), (ctx, "canvas_k6_theme"), (root, "ams_root_account_integration"), (root, "allow_limited_access_for_students")] {
            // `smart_search_available?` also needs `SmartSearch.bedrock_client`,
            // and the YouTube Migration tab `has_studio_integration?`.
            let pool = req.ctx.app.db.default_pool();
            if flags.get(c, f).await?
                && (f != "smart_search" || bedrock_client_present()?)
                && (f != "youtube_migration" || canvas_db::courses_rows::any_studio_tool(pool).await?)
            {
                return Err(Fallback("course navigation flag"));
            }
        }
        if chain_has(&facts, course.account_id, "horizon_account") {
            return Err(Fallback("horizon account"));
        }
        let sa = ContextRef::Account(shell.site_admin);
        let a11y_checker = (flags.get(account, "a11y_checker").await?
            && flags.get(ctx, "a11y_checker_eap").await?)
            || flags.get(account, "a11y_checker_ga1").await?;

        let mut names = nav::rights::course();
        names.extend_from_slice(&["direct_share", "use_student_view", "manage"]);
        names.extend_from_slice(extra);
        let c = &facts.courses[&CourseId(id)];
        let rights = flags.rights(&facts, c, me, &names, req.ctx.clock.now_naive()).await?;
        let can = |r: &str| rights[r];

        let gate = ToolGate {
            deployments: if flags.get(ContextRef::Account(course.root_account_id), "lti_registrations_next").await? {
                let mut chain_ids = chain(&facts, course.account_id);
                chain_ids.reverse();
                Some(control_deployments(pool, &chain_ids, Some(id)).await?)
            } else {
                None
            },
            analytics: flags.get(ContextRef::Course(id), "analytics_2").await?,
        };
        let analytics_2 = gate.analytics;
        let tools = tool_tabs(&shell.tools, "course_navigation", gate, |t| {
            (t.context_type == "Course" && t.context_id == id)
                || (t.context_type == "Account" && chain(&facts, course.account_id).contains(&t.context_id))
        })?;
        let settings = &c.settings;
        let content = db::course_content(pool, id).await?;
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
        let tabs = if k5_homeroom {
            nav::elementary_homeroom_nav_tabs(&cf, &can)
        } else if k5_subject {
            nav::elementary_course_nav_tabs(&cf, &can)
        } else if horizon {
            nav::horizon_course_nav_tabs(&cf, &can)
        } else {
            nav::course_tabs(&cf, &can)
        };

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
        // set_badge_counts_for, for a user: Rails creates the row on a first visit and
        // refreshes stale non-zero rows after the 30-minute TTL.
        let now = req.ctx.clock.now_naive();
        // `@set_badge_counts` is set only for an HTML request
        let badge = if shell.anonymous || !req.html_format {
            None
        } else {
            Some(match db::badge_count(pool, id, me).await? {
            Some(b) if b.unread_count == 0 || (now - b.updated_at).num_seconds() < 1800 => b.unread_count,
            Some(b) => {
                let count = if is_student {
                    db::unread_submission_count(pool, id, me).await?
                } else {
                    0
                };
                if count != b.unread_count {
                    db::update_badge_count(pool, id, me, count, now).await?;
                }
                count
            }
            None => {
                let count = if is_student {
                    db::unread_submission_count(pool, id, me).await?
                } else {
                    0
                };
                db::upsert_badge_count(pool, id, me, count, shell.root.id, now).await?;
                count
            }
        })
        };
        let account_chain = chain(&facts, course.account_id);
        let is_admin = facts.account_users.iter().any(|au| {
            au.active && au.user == UserId(me) && account_chain.contains(&au.account.0)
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
            blueprint_ui(pool, &facts, &mut flags, &course, is_master, is_child, me, req.ctx.clock.now_naive()).await?
        } else {
            None
        };
        let name = course.name.clone().unwrap_or_default();
        let env = ContextEnv {
            asset_string: format!("course_{id}"),
            is_student,
            a11y_checker,
            direct_share: can("direct_share"),
            k6_theme: json!(false),
            asset_processor_course: json!(flags.get(ctx, "lti_asset_processor_course").await?),
            account_id: course.account_id,
            enhanced_rubrics: flags.get(ctx, "enhanced_rubrics").await?,
            course: Some(super::env::CourseEnv {
                paced: cf.course_paces,
                is_admin,
                ping_url: format!("{}/api/v1/courses/{id}/ping", shell.base_url),
                features,
                badge,
                observer_picker: is_observer,
                master_course: is_master,
                blueprint,
                k5_homeroom,
                k5_subject,
                use_classic_font_in_k5,
                horizon,
                time_zone: course_zone.iana,
            }),
            account: None,
            group: None,
            current_context: (can("read") || can("read_as_admin")).then(|| {
                json!({ "id": id, "name": name, "type": "Course", "url": format!("{}/courses/{id}", shell.base_url) })
            }),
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
                |r| rights.get(r).copied(),
            )
            .await?
        } else {
            vec![]
        };
        let top_nav_tools = if shell.flag(super::Owner::Root, "top_navigation_placement")
            && shell.tools.iter().any(|t| t.placements.iter().any(|p| p == "top_navigation"))
        {
            let chain_rows = canvas_db::page_env_store::account_chain_settings(pool, course.account_id).await?;
            Some(
                super::rce::top_navigation_tools(
                    pool,
                    &shell.base_url,
                    shell.shard,
                    super::rce::ToolContext::Course(id),
                    &chain_rows,
                    |r| rights.get(r).copied(),
                )
                .await?,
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
            page.env.entry("top_navigation_tools").or_insert(serde_json::json!(t));
        }
        page
    }

    pub async fn load(req: &Req, shell: &Shell, id: i64, extra: &[&'static str]) -> Result<AccountShell, Fallback> {
        // `AccountsController` runs `reject_student_view_student` first
        if shell.fake_student() {
            return Err(Fallback("student view user"));
        }
        Self::load_with(req, shell, id, extra, false, false).await
    }

    /// [`AccountShell::load`] for the site admin account
    /// (`set_site_admin_context`), with its own tab list.
    pub async fn load_site_admin(req: &Req, shell: &Shell, extra: &[&'static str]) -> Result<AccountShell, Fallback> {
        Self::load_with(req, shell, shell.site_admin, extra, true, true).await
    }

    /// [`AccountShell::load`] for an account under another root account. Only
    /// for handlers that read the account's own root account (not `shell.root`).
    pub async fn load_any_root(req: &Req, shell: &Shell, id: i64, extra: &[&'static str]) -> Result<AccountShell, Fallback> {
        if shell.fake_student() {
            return Err(Fallback("student view user"));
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
        Self::load_with_tz(req, shell, id, extra, any_root, site_admin, false, false).await
    }

    /// [`AccountShell::load`] for a `borderless_lti` page (see [`LoadOpts::borderless`]).
    pub async fn load_borderless(req: &Req, shell: &Shell, id: i64, extra: &[&'static str]) -> Result<AccountShell, Fallback> {
        if shell.fake_student() {
            return Err(Fallback("student view user"));
        }
        Self::load_with_tz(req, shell, id, extra, false, false, false, true).await
    }

    /// [`AccountShell::load`] for a page that sets `ENV.CONTEXT_TIMEZONE` and
    /// formats its times itself, so the account may have a time zone.
    pub async fn load_tz(req: &Req, shell: &Shell, id: i64, extra: &[&'static str]) -> Result<AccountShell, Fallback> {
        if shell.fake_student() {
            return Err(Fallback("student view user"));
        }
        Self::load_with_tz(req, shell, id, extra, false, false, true, false).await
    }

    #[allow(clippy::too_many_arguments)]
    async fn load_with_tz(
        req: &Req,
        shell: &Shell,
        id: i64,
        extra: &[&'static str],
        any_root: bool,
        site_admin: bool,
        allow_tz: bool,
        borderless: bool,
    ) -> Result<AccountShell, Fallback> {
        let pool = req.ctx.app.db.default_pool();
        let me = shell.user.id;
        let account = db::account(pool, id).await?.ok_or(Fallback("account row"))?;
        if account.workflow_state != "active" {
            return Err(Fallback("account state"));
        }
        let root = account.root_account_id.filter(|&r| r != 0).unwrap_or(account.id);
        if (!any_root && root != shell.root.id) || (id == shell.site_admin) != site_admin {
            return Err(Fallback("account outside the domain root"));
        }
        if !allow_tz && account.default_time_zone.as_deref().is_some_and(|z| z != "UTC" && z != "Etc/UTC") {
            return Err(Fallback("account time zone"));
        }
        if !borderless && db::unported_tab_sources(pool).await? {
            return Err(Fallback("LTI 2 apps or plugin settings"));
        }
        let is_root = root == id;
        let facts = load(
            pool,
            &Scope {
                users: vec![UserId(me)],
                accounts: vec![AccountId(shell.root.id), AccountId(shell.site_admin), AccountId(root), AccountId(id)],
                courses: vec![],
            },
        )
        .await?;
        if chain_has(&facts, id, "horizon_account") {
            return Err(Fallback("horizon account"));
        }
        let env = flag_env(req, shell);
        let mut flags = Flags::new(&env).await?;
        let ctx = ContextRef::Account(id);
        let sa = ContextRef::Account(shell.site_admin);
        let rootc = ContextRef::Account(root);
        if flags.get(ctx, "new_quizzes_native_experience").await? {
            return Err(Fallback("account navigation flag"));
        }
        let mut names: Vec<&'static str> = nav::rights::ACCOUNT.to_vec();
        names.extend_from_slice(&["read", "read_as_admin"]);
        names.extend_from_slice(extra);
        let a = &facts.accounts[&AccountId(id)];
        let rights = flags.rights(&facts, a, me, &names, req.ctx.clock.now_naive()).await?;
        let can = |r: &str| rights[r];

        let account_chain = chain(&facts, id);
        let gate = ToolGate {
            deployments: if flags.get(rootc, "lti_registrations_next").await? {
                let mut chain_ids = account_chain.clone();
                chain_ids.reverse();
                Some(control_deployments(pool, &chain_ids, None).await?)
            } else {
                None
            },
            analytics: flags.get(ctx, "admin_analytics").await?,
        };
        let tools = tool_tabs(&shell.tools, "account_navigation", gate, |t| {
            t.context_type == "Account" && account_chain.contains(&t.context_id)
        })?;
        if !is_root && !tools.is_empty() {
            return Err(Fallback("tools on a sub-account page"));
        }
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
            tools,
        };
        let tabs = nav::account_tabs(&af, &can);

        // get_context's crumbs: the readable ancestors, then the account
        let mut crumbs = vec![];
        let mut crumb_ids = vec![];
        if !is_root {
            let mut readable: Vec<(i64, String)> = vec![];
            for &aid in &account_chain {
                let Some(acc) = facts.accounts.get(&AccountId(aid)) else {
                    return Err(Fallback("sub-account ancestor facts"));
                };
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
        let env = ContextEnv {
            asset_string: format!("account_{id}"),
            is_student: false,
            a11y_checker: false,
            direct_share: false,
            k6_theme: json!(flags.get(ctx, "canvas_k6_theme").await?),
            asset_processor_course: json!(flags.get(ctx, "lti_asset_processor_course").await?),
            account_id: id,
            enhanced_rubrics: flags.get(ctx, "enhanced_rubrics").await?,
            course: None,
            account: Some(super::env::AccountEnv {
                has_courses: db::account_has_courses(pool, id, is_root).await?,
                horizon_locked: false,
            }),
            group: None,
            current_context: (can("read") || can("read_as_admin")).then(|| {
                json!({ "id": id, "name": name, "type": "Account", "url": format!("{}/accounts/{param}", shell.base_url) })
            }),
        };
        let editor_buttons = if shell.tools.iter().any(|t| t.placements.iter().any(|p| p == "editor_button")) {
            let chain_rows = canvas_db::page_env_store::account_chain_settings(pool, id).await?;
            super::rce::editor_buttons(
                pool,
                &shell.base_url,
                shell.shard,
                super::rce::ToolContext::Account(id),
                &chain_rows,
                |r| rights.get(r).copied(),
            )
            .await?
        } else {
            vec![]
        };
        let top_nav_tools = if shell.flag(super::Owner::Root, "top_navigation_placement")
            && shell.tools.iter().any(|t| t.placements.iter().any(|p| p == "top_navigation"))
        {
            let chain_rows = canvas_db::page_env_store::account_chain_settings(pool, id).await?;
            Some(
                super::rce::top_navigation_tools(
                    pool,
                    &shell.base_url,
                    shell.shard,
                    super::rce::ToolContext::Account(id),
                    &chain_rows,
                    |r| rights.get(r).copied(),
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
        let pool = req.ctx.app.db.default_pool();
        let me = shell.user.id;
        let group = db::group(pool, id).await?.ok_or(Fallback("group row"))?;
        if group.workflow_state == "deleted" || (!any_root && group.root_account_id != shell.root.id) {
            return Err(Fallback("group state or root"));
        }
        if db::unported_tab_sources(pool).await? {
            return Err(Fallback("LTI 2 apps or plugin settings"));
        }

        let (parent_course, parent_account, account_id, parent_ctx_ref, parent_crumb) =
            match group.context_type.as_str() {
                "Course" => {
                    let c = db::course(pool, group.context_id)
                        .await?
                        .ok_or(Fallback("group parent course"))?;
                    if c.workflow_state == "deleted" {
                        return Err(Fallback("group parent course state"));
                    }
                    if c.time_zone.as_deref().is_some_and(|z| z != "UTC" && z != "Etc/UTC") {
                        return Err(Fallback("group time zone"));
                    }
                    let crumb = Crumb::link(
                        c.course_code.clone().unwrap_or_default(),
                        format!("/courses/{}", c.id),
                    );
                    let aid = c.account_id;
                    let cref = ContextRef::Course(c.id);
                    (Some(c), None, aid, cref, Some(crumb))
                }
                "Account" => {
                    let a = db::account(pool, group.context_id)
                        .await?
                        .ok_or(Fallback("group parent account"))?;
                    if a.workflow_state != "active" {
                        return Err(Fallback("group parent account state"));
                    }
                    if a.default_time_zone.as_deref().is_some_and(|z| z != "UTC" && z != "Etc/UTC") {
                        return Err(Fallback("group time zone"));
                    }
                    let crumb = Crumb::link(
                        a.name.clone().unwrap_or_default(),
                        format!("/accounts/{}", a.id),
                    );
                    let aid = a.id;
                    let cref = ContextRef::Account(a.id);
                    (None, Some(a), aid, cref, Some(crumb))
                }
                _ => return Err(Fallback("group parent context")),
            };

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
        let pg = facts.group_facts.groups.get(&id).ok_or(Fallback("group facts"))?;

        let env = flag_env(req, shell);
        let mut flags = Flags::new(&env).await?;
        let now = req.ctx.clock.now_naive();

        let mut names: Vec<&'static str> = nav::rights::GROUP.to_vec();
        names.extend_from_slice(extra);
        let rights = flags.rights(&facts, pg, me, &names, now).await?;
        let can = |r: &str| rights[r];

        let account_chain = chain(&facts, account_id);
        let content =
            db::group_content(pool, id, &group.context_type, group.context_id, &account_chain).await?;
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

        let gname = group.name.clone().unwrap_or_default();
        let crumb = if can("read") {
            Crumb::link(gname.clone(), format!("/groups/{id}"))
        } else {
            Crumb::text(gname.clone())
        };

        let env = ContextEnv {
            asset_string: format!("group_{id}"),
            is_student: false,
            a11y_checker: false,
            direct_share: false,
            k6_theme: json!(k6_theme),
            asset_processor_course: json!(asset_processor_course),
            account_id,
            enhanced_rubrics: false,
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

fn chain_has(facts: &Facts, id: i64, setting: &str) -> bool {
    chain(facts, id).iter().any(|a| facts.accounts.get(&AccountId(*a)).is_some_and(|a| a.settings.get(setting).is_some()))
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
    let doc = yaml_rust2::YamlLoader::load_from_str(text).map_err(|_| Fallback("tab_configuration yaml"))?;
    let Some(Yaml::Array(items)) = doc.into_iter().next() else {
        return Err(Fallback("tab_configuration shape"));
    };
    let key = |h: &yaml_rust2::yaml::Hash, k: &str| {
        h.get(&Yaml::String(format!(":{k}"))).or_else(|| h.get(&Yaml::String(k.into()))).cloned()
    };
    let mut out = vec![];
    for item in items {
        // `compact`
        let Yaml::Hash(h) = item else {
            if item.is_null() {
                continue;
            }
            return Err(Fallback("tab_configuration entry"));
        };
        let id = match key(&h, "id") {
            Some(Yaml::Integer(i)) => TabId::Builtin(i),
            Some(Yaml::String(s)) => match s.strip_prefix("context_external_tool_").and_then(|n| n.parse().ok()) {
                Some(n) => TabId::Tool(n),
                None => return Err(Fallback("tab_configuration id")),
            },
            _ => return Err(Fallback("tab_configuration id")),
        };
        let hidden = match key(&h, "hidden") {
            None | Some(Yaml::Null) => None,
            Some(Yaml::Boolean(b)) => Some(b),
            Some(_) => Some(true),
        };
        out.push((id, hidden));
    }
    Ok(out)
}

/// Whether the layout can render with these tools: LTI 1.1 with supported
/// placements (plus `Quizzes 2`, which adds no chrome/tab placements unless it
/// has `course_navigation`/`account_navigation`, guarded in [`tool_tabs`]).
pub(super) fn tools_supported(tools: &[NavTool]) -> bool {
    tools.iter().all(|t| {
        if t.placements.is_empty() && t.tool_id.as_deref() == Some("Quizzes 2") {
            return true;
        }
        // only LTI 1.1 tools get default placements, so a 1.3 tool with none
        // appears in no placement list
        if t.placements.is_empty() && t.lti_version == "1.3" {
            return true;
        }
        // a 1.3 tool on placements only [`tool_tabs`] and display hashes read,
        // which render them the way they render 1.1 tools
        if (t.lti_version == "1.3" || t.developer_key_id.is_some())
            && !matches!(t.tool_id.as_deref(), Some(QUIZ_LTI | ADMIN_ANALYTICS))
            && t.placements.iter().all(|p| LTI13_PLACEMENTS.contains(&p.as_str()))
        {
            return true;
        }
        t.lti_version == "1.1"
            && t.developer_key_id.is_none()
            && (t.tool_id.is_none() || matches!(t.tool_id.as_deref(), Some(QUIZ_LTI | ADMIN_ANALYTICS)))
            && t.placements.iter().all(|p| {
                // the header renders these (`Shell::global_nav_tools`)
                // and course home its sub-navigation links (`courses::home_html`)
                matches!(p.as_str(), "global_navigation" | "course_home_sub_navigation")
                    || super::rce::SUPPORTED_TOOL_PLACEMENTS.contains(&p.as_str())
            })
    })
}

/// `Lti::ContextControl.self_and_all_parent_paths(context)` (`a1.a2.c3.`,
/// root first) and the deployments available there.
async fn control_deployments(pool: &canvas_db::PgPool, root_first: &[i64], course: Option<i64>) -> Result<Vec<i64>, Fallback> {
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

const LTI13_PLACEMENTS: &[&str] = &[
    "course_navigation",
    "account_navigation",
    "submission_type_selection",
    "assignment_selection",
    // read only by deep linking and the security API, never a page
    "ActivityAssetProcessor",
    "ActivityAssetProcessorContribution",
];
/// `ContextExternalTool::QUIZ_LTI`.
const QUIZ_LTI: &str = "Quizzes 2";
/// `ContextExternalTool::ADMIN_ANALYTICS`.
const ADMIN_ANALYTICS: &str = "admin-analytics";

/// What [`tool_tabs`] reads besides the tools.
pub(super) struct ToolGate {
    /// With the root's `lti_registrations_next`, the 1.3 deployments an
    /// available `Lti::ContextControl` keeps
    /// (`ToolFinderUtils.filter_by_unavailable_context_controls`).
    pub deployments: Option<Vec<i64>>,
    /// `feature_flag_enabled?` for the admin analytics tool: `analytics_2`
    /// on a course, `admin_analytics` on an account.
    pub analytics: bool,
}

/// `Lti::ExternalToolTab#tabs` for the tools `scope` keeps that have the
/// placement, sorted by id.
fn tool_tabs(tools: &[NavTool], placement: &str, gate: ToolGate, scope: impl Fn(&NavTool) -> bool) -> Result<Vec<ToolTab>, Fallback> {
    let mut out = vec![];
    for t in tools.iter().filter(|t| scope(t) && t.placements.iter().any(|p| p == placement)) {
        let lti13 = t.lti_version != "1.1" || t.developer_key_id.is_some();
        if t.lti_version != "1.1" && gate.deployments.as_ref().is_some_and(|d| !d.contains(&t.id)) {
            continue;
        }
        match t.tool_id.as_deref() {
            Some(ADMIN_ANALYTICS) if !gate.analytics => continue,
            Some(ADMIN_ANALYTICS) => {}
            Some(_) if !lti13 => return Err(Fallback("LTI tool nav tab")),
            Some(QUIZ_LTI) => return Err(Fallback("LTI tool nav tab")),
            _ => {}
        }
        let s = Settings::parse(t.settings.as_deref());
        let Some(Yaml::Hash(p)) = s.get(placement) else { return Err(Fallback("tool placement settings")) };
        let get = |k: &str| p.get(&Yaml::String(k.into())).filter(|v| !v.is_null());
        if get("labels").is_some() || s.get("labels").is_some() || get("required_permissions").is_some() || s.get("required_permissions").is_some() {
            return Err(Fallback("tool labels or permissions"));
        }
        if get("root_account_only").is_some() {
            return Err(Fallback("tool root_account_only"));
        }
        let str_of = |v: Option<&Yaml>| v.and_then(Yaml::as_str).map(str::to_string);
        let prop = |k: &str| str_of(get(k)).or_else(|| str_of(s.get(k)));
        let label = str_of(get("text"))
            .filter(|t| !t.is_empty())
            .or_else(|| str_of(s.get("text")).filter(|t| !t.is_empty()))
            .unwrap_or_else(|| t.name.clone());
        if label == "Item Banks" {
            return Err(Fallback("item banks tool"));
        }
        out.push(ToolTab {
            tool_id: t.id,
            label,
            visibility: prop("visibility"),
            hidden: prop("default").as_deref() == Some("disabled"),
            blank: prop("windowTarget").as_deref() == Some("_blank"),
        });
    }
    out.sort_by_key(|t| t.tool_id);
    Ok(out)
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
            let t = Target::load(self.env, ctx).await?.ok_or(Fallback("flag target"))?;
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
    let this = slice(bdb::course_slice(pool, course.id).await?.ok_or(Fallback("course row"))?);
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
        let account = facts.accounts.get(&AccountId(course.account_id)).ok_or(Fallback("course account facts"))?;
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

    #[test]
    fn tools_supported_allows_quizzes2_and_post_grades_blocks_nav_and_chat() {
        let mk = |tool_id: Option<&str>, placements: &[&str]| NavTool {
            id: 1,
            context_type: "Course".into(),
            context_id: 1,
            name: "T".into(),
            settings: None,
            lti_version: "1.1".into(),
            developer_key_id: None,
            tool_id: tool_id.map(str::to_string),
            placements: placements.iter().map(|s| s.to_string()).collect(),
        };
        assert!(tools_supported(&[mk(Some("Quizzes 2"), &[])]));
        let lti13 = |placements: &[&str]| NavTool { lti_version: "1.3".into(), developer_key_id: Some(1), ..mk(Some("LTI Test Tool"), placements) };
        assert!(tools_supported(&[lti13(&[])]));
        assert!(tools_supported(&[lti13(&["course_navigation", "account_navigation"])]));
        assert!(tools_supported(&[lti13(&["course_navigation", "submission_type_selection"])]));
        assert!(!tools_supported(&[lti13(&["module_menu_modal"])]));
        assert!(tools_supported(&[mk(Some("admin-analytics"), &["course_navigation", "student_context_card"])]));
        assert!(tools_supported(&[mk(None, &["post_grades"])]));
        assert!(tools_supported(&[mk(None, &["quiz_index_menu", "discussion_topic_index_menu"])]));
        assert!(!tools_supported(&[mk(Some("chat"), &[])]));
        assert!(tools_supported(&[mk(None, &["global_navigation"])]));
        assert!(!tools_supported(&[mk(None, &["user_navigation"])]));
        assert!(tools_supported(&[mk(None, &["module_menu", "module_menu_modal", "module_index_menu_modal", "submission_type_selection"])]));
        assert!(tools_supported(&[mk(None, &["file_menu", "file_index_menu"])]));
    }
}

/// `SmartSearch.bedrock_client.present?`: credentials from `bedrock.yml`'s
/// vault path, else the `bedrock_creds` Rails credential (the unencrypted
/// `credentials.test.yml` only under `Rails.env.test?`). A vault path or an
/// encrypted credentials file is read the way only Rails can, so it falls back.
fn bedrock_client_present() -> Result<bool, Fallback> {
    static PRESENT: std::sync::OnceLock<Option<bool>> = std::sync::OnceLock::new();
    let found = *PRESENT.get_or_init(|| {
        let root = std::env::var("CANVAS_ROOT").unwrap_or_else(|_| ".".into());
        let read = |name: &str| std::fs::read_to_string(format!("{root}/config/{name}")).ok();
        let bedrock_yml = read("dynamic_settings.yml")
            .unwrap_or_default()
            .lines()
            .any(|l| !l.trim_start().starts_with('#') && l.contains("bedrock.yml"));
        let encrypted = std::path::Path::new(&format!("{root}/config/credentials.yml.enc")).exists();
        if bedrock_yml || encrypted {
            return None;
        }
        let env = std::env::var("RAILS_ENV").unwrap_or_else(|_| "development".into());
        if env != "test" {
            return Some(false);
        }
        let Some(raw) = read("credentials.test.yml") else { return Some(false) };
        let docs = yaml_rust2::YamlLoader::load_from_str(&raw).ok()?;
        let creds = docs.first().map(|d| &d["bedrock_creds"]);
        Some(creds.is_some_and(|c| {
            !c["aws_access_key_id"].is_badvalue() && !c["aws_secret_access_key"].is_badvalue()
        }))
    });
    found.ok_or(Fallback("smart_search bedrock credentials"))
}
