//! The navigation chrome a page supplies: breadcrumbs (`add_crumb`) and the
//! left side's section tabs (`section_tabs`, `SectionTabTag`), plus the tab
//! lists themselves: `UserProfile#tabs_available`, `Account#tabs_available`
//! and `Course#tabs_available`, as pure functions over what
//! [`super::context`] loads.

use super::Shell;
use crate::api::Fallback;

/// One `add_crumb(name, url)`.
#[derive(Clone, Debug)]
pub struct Crumb {
    pub name: String,
    pub url: Option<String>,
}

impl Crumb {
    pub fn link(name: impl Into<String>, url: impl Into<String>) -> Crumb {
        Crumb { name: name.into(), url: Some(url.into()) }
    }

    pub fn text(name: impl Into<String>) -> Crumb {
        Crumb { name: name.into(), url: None }
    }
}

/// A tab's `id`: a `TAB_*` constant, or an LTI tool's asset string.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum TabId {
    Builtin(i64),
    Tool(i64),
    /// A `NavMenuLink` (`nav_menu_link_<id>`).
    NavMenuLink(i64),
    /// An LTI 2 app's `Lti::MessageHandler#asset_string` (`lti/message_handler_<id>`).
    MessageHandler(i64),
}

/// A tab hash from `tabs_available`, with its href already resolved.
#[derive(Clone, Debug)]
pub struct Tab {
    pub id: TabId,
    pub label: String,
    /// A tool's label that isn't a String, as the API writes it.
    pub raw_label: Option<serde_json::Value>,
    pub css_class: String,
    pub href: String,
    /// `windowTarget: _blank`.
    pub target: Option<String>,
    /// `visibility`: `admins` or `members`.
    pub visibility: Option<String>,
    pub external: bool,
    /// `hidden`: the teacher hid it, or a tool's `default: disabled`.
    pub hidden: bool,
    /// `hidden_unused`: the course has none of this content.
    pub unused: bool,
}

impl Tab {
    /// `NavMenuLinkTabs.make_tab`.
    pub fn menu_link(id: i64, label: &str, url: String) -> Tab {
        Tab {
            id: TabId::NavMenuLink(id),
            external: true,
            target: Some("_blank".into()),
            ..Tab::link(0, label, &format!("nav_menu_link_{id}"), url)
        }
    }

    /// A plain internal tab.
    pub fn link(id: i64, label: &str, css_class: &str, href: impl Into<String>) -> Tab {
        Tab {
            id: TabId::Builtin(id),
            label: label.into(),
            raw_label: None,
            css_class: css_class.into(),
            href: href.into(),
            target: None,
            visibility: None,
            external: false,
            hidden: false,
            unused: false,
        }
    }

    fn is(&self, id: i64) -> bool {
        self.id == TabId::Builtin(id)
    }

    /// `SectionTabTag#to_html`.
    pub fn html(&self, active_tab: Option<&str>) -> String {
        self.html_in(active_tab, "en")
    }

    /// [`Tab::html`] in `locale`, for a tab whose label is already in it
    /// ([`Tab::localized`]).
    pub fn html_in(&self, active_tab: Option<&str>, locale: &str) -> String {
        use crate::i18n::t_inferred;
        let active = active_tab == Some(self.css_class.as_str());
        let off = self.hidden || self.unused;
        let (title, labelled) = if self.hidden {
            (
                t_inferred(locale, "Disabled. Not visible to students", &[]),
                t_inferred(locale, "%{label}. Disabled. Not visible to students", &[("label", &self.label)]),
            )
        } else {
            (
                t_inferred(locale, "No content. Not visible to students", &[]),
                t_inferred(locale, "%{label}. No content. Not visible to students", &[("label", &self.label)]),
            )
        };
        let id = match &self.id {
            TabId::Tool(id) if self.external => format!("context_external_tool_{}-link", canvas_core::id::GlobalId(*id).local()),
            TabId::MessageHandler(id) => format!("lti/message_handler_{id}-link"),
            TabId::NavMenuLink(id) => format!("nav_menu_link_{id}-link"),
            _ => format!("{}-link", self.label.to_lowercase().replace(' ', "-")),
        };
        let mut class = self.css_class.to_lowercase().split_whitespace().collect::<Vec<_>>().join("-");
        if active {
            class.push_str(" active");
        }
        let mut a = format!(r#"<a id="{}" href="{}""#, esc(&id), esc(&self.href));
        if off {
            a += &format!(r#" aria-label="{}""#, esc(&labelled));
        }
        if active {
            a += r#" aria-current="page""#;
        }
        a += &format!(r#" class="{}""#, esc(&class));
        if matches!(self.id, TabId::NavMenuLink(_)) {
            a += r#" rel="noopener noreferrer""#;
        } else if self.target.as_deref() == Some("_blank") && self.href.contains("external_tools") {
            a += r#" rel="opener""#;
        }
        if let Some(t) = &self.target {
            a += &format!(r#" target="{}""#, esc(t));
        }
        if off {
            a += &format!(r#" data-tooltip="" data-html-tooltip-title="{}""#, esc(&title));
        }
        a.push('>');
        if NEW_TABS.contains(&self.css_class.as_str()) {
            a += &format!(r#"<span class="new-tab-indicator nav-icon" data-tabname="{}"></span>"#, self.css_class);
        }
        a += &esc(&self.label);
        if matches!(self.id, TabId::NavMenuLink(_)) {
            a += r#"<i class="icon-external-link" aria-hidden="true" role="presentation" style="padding-left: .3em"></i>"#;
        }
        if off {
            a += r#"<i class="nav-icon icon-off" aria-hidden="true" role="presentation"></i>"#;
        }
        a += "</a>";
        format!(r#"<li class="section{}">{a}</li>"#, if off { " section-hidden" } else { "" })
    }
}

impl Tab {
    /// The tab with its label in `locale`, as the `tabs_available` hash's
    /// `t("#tabs.home", "Home")` gives it. A tool's or link's label is the
    /// tool's own.
    pub fn localized(&self, locale: &str) -> Result<Tab, Fallback> {
        Ok(Tab { label: self.localized_label(locale), ..self.clone() })
    }

    pub fn localized_label(&self, locale: &str) -> String {
        if locale == "en" || !matches!(self.id, TabId::Builtin(_)) {
            return self.label.clone();
        }
        // The native Item Banks override already received the translated tool label.
        if self.is(TAB_ITEM_BANKS) && (self.href.ends_with("/banks") || self.href.ends_with("/item_banks")) {
            return self.label.clone();
        }
        if self.css_class == "conferences"
            && (self.href.starts_with("/courses/") || self.href.starts_with("/groups/"))
        {
            // `WebConference.conference_tab_name`: the plugins' names, or
            // `#tabs.conferences`
            let names: Vec<String> = self
                .label
                .split(' ')
                .map(|n| match n {
                    "BigBlueButton" => crate::i18n::t(locale, "plugins.big_blue_button.name", n, &[]),
                    "Wimba" => crate::i18n::t(locale, "plugins.wimba.name", n, &[]),
                    name => name.to_owned(),
                })
                .collect();
            let label = if self.label == "Conferences" {
                crate::i18n::t(locale, "tabs.conferences", "Conferences", &[])
            } else {
                crate::i18n::t_inferred(locale, "%{conference_type_names}", &[("conference_type_names", &names.join(" "))])
            };
            return label;
        }
        // A built-in without an explicit scope uses the inferred catalogue
        // key. Untranslated names are returned verbatim by I18n.
        let key = builtin_label_key(&self.href, &self.css_class, &self.label).unwrap_or("");
        match key {
            "" => crate::i18n::t_inferred(locale, &self.label, &[]),
            k => crate::i18n::t(locale, k, &self.label, &[]),
        }
    }
}

/// The translation key of a built-in tab's label (`""`: inferred from the
/// English), by its context (the href), css class and English label.
fn builtin_label_key(href: &str, css: &str, label: &str) -> Option<&'static str> {
    const COURSE: &[(&str, &str, &str)] = &[
        ("search", "IgniteAI Search", ""),
        ("home", "Home", "tabs.home"), ("announcements", "Announcements", "tabs.announcements"),
        ("assignments", "Assignments", "tabs.assignments"), ("discussions", "Discussions", "tabs.discussions"),
        ("grades", "Grades", "tabs.grades"), ("people", "People", "tabs.people"), ("pages", "Pages", "tabs.pages"),
        ("files", "Files", "tabs.files"), ("syllabus", "Syllabus", "tabs.syllabus"), ("outcomes", "Outcomes", "tabs.outcomes"),
        ("rubrics", "Rubrics", "tabs.rubrics"), ("quizzes", "Quizzes", "tabs.quizzes"), ("modules", "Modules", "tabs.modules"),
        ("collaborations", "Collaborations", "tabs.collaborations"), ("settings", "Settings", "tabs.settings"),
        ("schedule", "Schedule", "tabs.schedule"), ("groups", "Groups", "tabs.groups"),
        ("course_paces", "Course Pacing", "tabs.course_paces"), ("accessibility", "Accessibility", "tabs.accessibility"),
        ("notebook", "Notebook", "tabs.notebook"), ("syllabus", "Important Info", ""), ("syllabus", "Overview", ""),
        ("ai_experiences", "AI Experiences", "tabs.ai_experiences"), ("youtube_migration", "YouTube Migration", "tabs.youtube_migration"),
    ];
    const GROUP: &[(&str, &str, &str)] = &[
        ("home", "Home", "group.tabs.home"), ("announcements", "Announcements", "tabs.announcements"),
        ("pages", "Pages", "group.tabs.pages"), ("people", "People", "group.tabs.people"),
        ("discussions", "Discussions", "group.tabs.discussions"), ("files", "Files", "group.tabs.files"),
        ("collaborations", "Collaborations", "tabs.collaborations"),
    ];
    const ACCOUNT: &[(&str, &str, &str)] = &[
        ("users", "People", ""), ("permissions", "Permissions", "account.tab_permissions"),
        ("sub_accounts", "Sub-Accounts", "account.tab_sub_accounts"), ("authentication", "Authentication", "account.tab_authentication"),
        ("plugins", "Plugins", "account.tab_plugins"), ("rate_limiting", "Rate Limiting", "account.tab_rate_limiting"),
        ("jobs", "Jobs", "account.tab_jobs"), ("courses", "Courses", "account.tab_courses"),
        ("statistics", "Statistics", "account.tab_statistics"), ("account_reports", "Reports", ""),
        ("outcomes", "Outcomes", "account.tab_outcomes"), ("rubrics", "Rubrics", "account.tab_rubrics"),
        ("grading_standards", "Grading", "account.tab_grading_standards"), ("question_banks", "Question Banks", "account.tab_question_banks"),
        ("accessibility", "Accessibility", "account.tab_accessibility"), ("account_calendars", "Account Calendars", ""),
        ("terms", "Terms", "account.tab_terms"), ("brand_configs", "Themes", "account.tab_brand_configs"),
        ("developer_keys", "Developer Keys", "account.tab_developer_keys"), ("analytics_hub", "Analytics Hub", "account.tab_analytics_hub"),
        ("apps", "Apps", "account.tab_apps"), ("admin_tools", "Admin Tools", "account.tab_admin_tools"),
        ("settings", "Settings", "account.tab_settings"), ("sis_import", "SIS Import", "account.tab_sis_import"),
        ("release_notes", "Release Notes", ""),
        ("eportfolio_moderation", "ePortfolio Moderation", ""),
        ("eportfolio_moderation", "ePortfolio Moderation (Legacy)", ""),
    ];
    const PROFILE: &[(&str, &str, &str)] = &[
        ("notifications", "Notifications", "user_profile.tabs.notifications"), ("files", "Files", "tabs.files"),
        ("profile_settings", "Settings", "user_profile.tabs.settings"), ("profile", "Profile", "user_profile.tabs.profile"),
        ("eportfolios", "ePortfolios", ""), ("eportfolios", "ePortfolios (Legacy)", ""), ("content_shares", "Shared Content", ""),
        ("past_global_announcements", "Global Announcements", "tabs.past_global_announcements"),
        ("observees", "Observing", "tabs.observees"), ("qr_mobile_login", "QR for Mobile Login", "tabs.qr_mobile_login"),
    ];
    let table = if href.starts_with("/courses/") {
        COURSE
    } else if href.starts_with("/groups/") {
        GROUP
    } else if href.starts_with("/accounts/") || href == "/plugins" || href == "/jobs" {
        ACCOUNT
    } else {
        PROFILE
    };
    table.iter().find(|(c, l, _)| *c == css && *l == label).map(|(_, _, k)| *k)
}

/// `SectionTabTag::NEW_TABS`: tabs with a "new" pill.
const NEW_TABS: &[&str] = &["account_calendars", "account_reports"];

/// ERB's `html_escape`.
pub fn esc(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            c => out.push(c),
        }
    }
    out
}

/// `UserProfile#tabs_available(user, root_account:)`, for a user the shell
/// accepted (no user-navigation tools, nav menu links, observer links, or
/// profiles setting).
pub fn profile_tabs(shell: &Shell) -> Vec<Tab> {
    let mut tabs = vec![
        Tab::link(0, "Notifications", "notifications", "/profile/communication"),
        Tab::link(0, "Files", "files", "/files"),
        Tab::link(0, "Settings", "profile_settings", "/profile/settings"),
    ];
    if shell.root_settings.truthy("enable_profiles") {
        tabs.insert(1, Tab::link(0, "Profile", "profile", "/profile"));
    }
    if shell.eportfolios_enabled() {
        let label = if shell.flag(super::Owner::Root, "eportfolio_deprecation_notice") {
            "ePortfolios (Legacy)"
        } else {
            "ePortfolios"
        };
        tabs.push(Tab::link(0, label, "eportfolios", "/dashboard/eportfolios"));
    }
    if shell.non_student_enrollment() || shell.account_membership() {
        tabs.push(Tab::link(0, "Shared Content", "content_shares", "/profile/content_shares"));
    }
    tabs.extend(shell.user_nav_tools.iter().map(|t| t.tab("users", shell.user.id)));
    if shell.fake_student() {
        tabs.truncate(2);
    }
    // `insert_observer_tabs`: `as_observer_observation_links.active.exists?`
    if shell.facts.observation_links.iter().any(|&(o, _)| o == shell.me()) {
        tabs.push(Tab::link(5, "Observing", "observees", "/profile/observees"));
    }
    tabs.push(Tab::link(0, "Global Announcements", "past_global_announcements", "/account_notifications"));
    tabs.extend(shell.user_menu_links.iter().cloned());
    tabs
}

/// An LTI tool's tab for one placement (`Lti::ExternalToolTab#tabs`).
#[derive(Clone, Debug)]
pub struct ToolTab {
    pub tool_id: i64,
    /// `label_for(placement)`, as `to_s`.
    pub label: String,
    /// The label when it isn't a String, as JSON.
    pub raw_label: Option<serde_json::Value>,
    pub visibility: Option<String>,
    /// `default: disabled`.
    pub hidden: bool,
    pub blank: bool,
    /// An LTI 2 app (`Lti::MessageHandler.lti_apps_tabs`): `tool_id` is the
    /// message handler's id.
    pub lti2: bool,
}

impl ToolTab {
    fn tab(&self, context: &str, context_id: i64) -> Tab {
        let id = self.tool_id;
        if self.lti2 {
            return Tab {
                id: TabId::MessageHandler(id),
                label: self.label.clone(),
                raw_label: None,
                css_class: format!("lti/message_handler_{id}"),
                href: format!("/{context}/{context_id}/lti/basic_lti_launch_request/{id}?resource_link_fragment=nav"),
                target: None,
                visibility: None,
                external: true,
                hidden: false,
                unused: false,
            };
        }
        Tab {
            id: TabId::Tool(id),
            label: self.label.clone(),
            raw_label: self.raw_label.clone(),
            css_class: format!("context_external_tool_{}", canvas_core::id::GlobalId(id).local()),
            href: format!(
                "/{context}/{context_id}/external_tools/{id}{}",
                if self.blank { "?display=borderless" } else { "" }
            ),
            target: self.blank.then(|| "_blank".into()),
            visibility: self.visibility.clone(),
            external: true,
            hidden: self.hidden,
            unused: false,
        }
    }
}

/// What `Account#tabs_available` reads, besides the user's rights on the
/// account (`can`).
pub struct AccountFacts {
    pub id: i64,
    pub root: bool,
    /// `root_account.site_admin?`: the site admin account's own tab list.
    pub site_admin: bool,
    pub allow_sis_import: bool,
    /// `feature_enabled?(:new_account_reports_ui)`.
    pub new_reports_ui: bool,
    /// `Account.site_admin.feature_enabled?(:grading_scheme_updates)`.
    pub grading_scheme_updates: bool,
    /// `a11y_checker_account_statistics?`.
    pub a11y_statistics: bool,
    /// `branding_allowed?`.
    pub branding_allowed: bool,
    /// The root's `canvas_apps_sub_account_access` and
    /// `lti_registrations_usage_data`, both on.
    pub sub_account_apps: bool,
    /// `can_see_admin_tools_tab?`.
    pub admin_tools: bool,
    pub eportfolios_deprecated: bool,
    /// `ReleaseNote.enabled?`, read on site admin only.
    pub release_notes: bool,
    /// The account chain's `account_navigation` tools the user may see.
    pub tools: Vec<ToolTab>,
}

pub mod rights {
    pub const GRANULAR_MANAGE_ASSIGNMENT: &[&str] =
        &["manage_assignments_add", "manage_assignments_edit", "manage_assignments_delete"];
    pub const GRANULAR_MANAGE_COURSE_CONTENT: &[&str] =
        &["manage_course_content_add", "manage_course_content_edit", "manage_course_content_delete"];
    pub const GRANULAR_FILE: &[&str] = &["manage_files_add", "manage_files_edit", "manage_files_delete"];
    pub const GRANULAR_MANAGE_USER: &[&str] = &[
        "allow_course_admin_actions", "add_student_to_course", "add_teacher_to_course", "add_ta_to_course",
        "add_observer_to_course", "add_designer_to_course", "remove_student_from_course",
        "remove_teacher_from_course", "remove_ta_from_course", "remove_observer_from_course",
        "remove_designer_from_course",
    ];

    /// Every right `account_tabs` asks for.
    pub const ACCOUNT: &[&str] = &[
        "manage_account_settings", "read_course_list", "read_roster", "view_statistics", "read_reports",
        "manage_role_overrides", "manage_outcomes", "manage_rubrics", "manage_grades",
        "manage_assignments_add", "manage_assignments_edit", "manage_assignments_delete",
        "manage_account_calendar_visibility", "manage_rate_limiting", "manage_sis", "import_sis",
        "manage_developer_keys", "view_analytics_hub", "manage_lti_registrations",
        "moderate_user_content", "manage", "undelete_courses", "view_course_changes",
        "view_grade_changes", "view_notifications", "manage_site_settings", "view_jobs",
        "manage_release_notes",
    ];

    /// Every right `course_tabs` asks for.
    pub fn course() -> Vec<&'static str> {
        let mut all = vec![
            "read", "read_syllabus", "read_as_admin", "participate_as_student", "read_grades",
            "view_all_grades", "manage_grades", "read_roster", "read_forum", "post_to_forum",
            "create_forum", "moderate_forum", "read_announcements", "read_rubrics", "manage_rubrics",
            "read_files", "create_conferences",
        ];
        for group in [GRANULAR_MANAGE_ASSIGNMENT, GRANULAR_MANAGE_COURSE_CONTENT, GRANULAR_FILE, GRANULAR_MANAGE_USER] {
            all.extend_from_slice(group);
        }
        all
    }

    /// Every right `GroupShell` and `group_tabs` ask for.
    pub const GROUP: &[&str] = &["read", "read_as_admin", "manage"];
}

/// `Account#tabs_available(user)` for an account below site admin, after
/// `AvailableSectionTabs` (which removes nothing from an account's list).
pub fn account_tabs(a: &AccountFacts, can: &dyn Fn(&str) -> bool) -> Vec<Tab> {
    account_tabs_with_links(a, can, vec![])
}

pub fn account_tabs_with_links(a: &AccountFacts, can: &dyn Fn(&str) -> bool, links: Vec<Tab>) -> Vec<Tab> {
    // `Account#to_param`
    let base = if a.site_admin { "/accounts/site_admin".to_string() } else { format!("/accounts/{}", a.id) };
    let p = |suffix: &str| format!("{base}{suffix}");
    let manage_settings = can("manage_account_settings");
    let mut tabs = vec![];
    let mut add = |when: bool, id: i64, label: &str, css: &str, href: String| {
        if when {
            tabs.push(Tab::link(id, label, css, href));
        }
    };
    if a.site_admin {
        add(can("read_roster"), 6, "People", "users", p("/users"));
        add(can("manage_role_overrides"), 2, "Permissions", "permissions", p("/permissions"));
        add(manage_settings, 3, "Sub-Accounts", "sub_accounts", p("/sub_accounts"));
        add(a.root && manage_settings, 5, "Authentication", "authentication", p("/authentication_providers"));
        add(a.root && can("manage_site_settings"), 14, "Plugins", "plugins", "/plugins".into());
        add(a.root && a.release_notes && can("manage_release_notes"), 17, "Release Notes", "release_notes", p("/release_notes"));
        add(can("manage_rate_limiting"), 24, "Rate Limiting", "rate_limiting", p("/rate_limiting"));
        add(a.root && can("view_jobs"), 15, "Jobs", "jobs", "/jobs".into());
    } else {
        add(can("read_course_list"), 0, "Courses", "courses", base.clone());
        add(can("read_roster"), 6, "People", "users", p("/users"));
        add(can("view_statistics"), 1, "Statistics", "statistics", p("/statistics"));
        add(a.new_reports_ui && can("read_reports"), 23, "Reports", "account_reports", p("/reports"));
        add(can("manage_role_overrides"), 2, "Permissions", "permissions", p("/permissions"));
        add(can("manage_outcomes"), 7, "Outcomes", "outcomes", p("/outcomes"));
        add(can("manage_rubrics"), 8, "Rubrics", "rubrics", p("/rubrics"));
        let grading = if a.grading_scheme_updates { "/grading_settings" } else { "/grading_standards" };
        add(can("manage_grades"), 12, "Grading", "grading_standards", p(grading));
        add(
            rights::GRANULAR_MANAGE_ASSIGNMENT.iter().any(|r| can(r)),
            13, "Question Banks", "question_banks", p("/question_banks"),
        );
        add(can("read_course_list") && a.a11y_statistics, 25, "Accessibility", "accessibility", p("/accessibility"));
        add(manage_settings, 3, "Sub-Accounts", "sub_accounts", p("/sub_accounts"));
        add(can("manage_account_calendar_visibility"), 22, "Account Calendars", "account_calendars", p("/calendar_settings"));
        add(a.root && manage_settings, 4, "Terms", "terms", p("/terms"));
        add(a.root && manage_settings, 5, "Authentication", "authentication", p("/authentication_providers"));
        add(can("manage_rate_limiting"), 24, "Rate Limiting", "rate_limiting", p("/rate_limiting"));
        add(
            a.root && a.allow_sis_import && (can("manage_sis") || can("import_sis")),
            11, "SIS Import", "sis_import", p("/sis_import"),
        );
    }
    add(manage_settings && a.branding_allowed, 20, "Themes", "brand_configs", p("/brand_configs"));
    let keys = a.root && can("manage_developer_keys");
    add(keys, 16, "Developer Keys", "developer_keys", p("/developer_keys"));
    add(!a.site_admin && can("view_analytics_hub"), 17, "Analytics Hub", "analytics_hub", p("/analytics_hub"));
    add(
        keys || (a.sub_account_apps && !a.root && can("manage_lti_registrations")),
        18, "Apps", "apps", p("/apps"),
    );
    tabs.extend(a.tools.iter().map(|t| t.tab("accounts", a.id)));
    tabs.extend(links);
    let mut add = |when: bool, id: i64, label: &str, css: &str, href: String| {
        if when {
            tabs.push(Tab::link(id, label, css, href));
        }
    };
    add(a.admin_tools, 18, "Admin Tools", "admin_tools", p("/admin_tools"));
    let moderation = if a.eportfolios_deprecated { "ePortfolio Moderation (Legacy)" } else { "ePortfolio Moderation" };
    add(can("moderate_user_content"), 21, moderation, "eportfolio_moderation", p("/eportfolio_moderation"));
    add(true, 9, "Settings", "settings", p("/settings"));
    if !can("manage") {
        tabs.retain(|t| t.visibility.as_deref() != Some("admins"));
    }
    tabs
}

pub const TAB_HOME: i64 = 0;
pub const TAB_SYLLABUS: i64 = 1;
pub const TAB_PAGES: i64 = 2;
pub const TAB_ASSIGNMENTS: i64 = 3;
pub const TAB_QUIZZES: i64 = 4;
pub const TAB_GRADES: i64 = 5;
pub const TAB_PEOPLE: i64 = 6;
pub const TAB_GROUPS: i64 = 7;
pub const TAB_DISCUSSIONS: i64 = 8;
pub const TAB_MODULES: i64 = 10;
pub const TAB_FILES: i64 = 11;
pub const TAB_CONFERENCES: i64 = 12;
pub const TAB_SETTINGS: i64 = 13;
pub const TAB_ANNOUNCEMENTS: i64 = 14;
pub const TAB_OUTCOMES: i64 = 15;
pub const TAB_COLLABORATIONS: i64 = 16;
pub const TAB_COLLABORATIONS_NEW: i64 = 17;
pub const TAB_RUBRICS: i64 = 18;
pub const TAB_SCHEDULE: i64 = 19;
pub const TAB_COURSE_PACES: i64 = 20;
pub const TAB_SEARCH: i64 = 21;
pub const TAB_ACCESSIBILITY: i64 = 22;
pub const TAB_ITEM_BANKS: i64 = 23;
pub const TAB_YOUTUBE_MIGRATION: i64 = 24;
pub const TAB_AI_EXPERIENCES: i64 = 25;
pub const TAB_NOTEBOOK: i64 = 26;

/// Course.canvas_k6_tab_configuration partitions Course.default_tabs
/// before feature-specific tabs are added.
pub fn canvas_k6_tab_configuration() -> Vec<(TabId, Option<bool>)> {
    let visible = [TAB_HOME, TAB_ANNOUNCEMENTS, TAB_GRADES, TAB_MODULES];
    let hidden = [
        TAB_ASSIGNMENTS, TAB_DISCUSSIONS, TAB_PEOPLE, TAB_PAGES, TAB_FILES, TAB_SYLLABUS,
        TAB_OUTCOMES, TAB_RUBRICS, TAB_QUIZZES, TAB_CONFERENCES, TAB_COLLABORATIONS,
        TAB_COLLABORATIONS_NEW, TAB_SETTINGS,
    ];
    visible.into_iter().map(|id| (TabId::Builtin(id), None))
        .chain(hidden.into_iter().map(|id| (TabId::Builtin(id), Some(true))))
        .collect()
}

/// NewQuizzesHelper.override_item_banks_tab preserves the tool's position
/// and visibility while changing its destination to a native route.
pub fn override_item_banks(tabs: &mut [Tab], label: &str, href: &str, ams: bool) {
    if let Some(t) = tabs.iter_mut().find(|t| t.label == label) {
        t.id = TabId::Builtin(TAB_ITEM_BANKS);
        t.href = href.to_owned();
        t.external = false;
        if ams {
            t.css_class = "item_banks".into();
        }
    }
}

pub const GROUP_TAB_HOME: i64 = 1;
pub const GROUP_TAB_PAGES: i64 = 2;
pub const GROUP_TAB_PEOPLE: i64 = 3;
pub const GROUP_TAB_DISCUSSIONS: i64 = 4;
pub const GROUP_TAB_FILES: i64 = 5;
pub const GROUP_TAB_CONFERENCES: i64 = 6;
pub const GROUP_TAB_ANNOUNCEMENTS: i64 = 7;
pub const GROUP_TAB_PROFILE: i64 = 8;
pub const GROUP_TAB_SETTINGS: i64 = 9;
pub const GROUP_TAB_COLLABORATIONS: i64 = 10;
pub const GROUP_TAB_COLLABORATIONS_NEW: i64 = 11;

/// What `Group#tabs_available` and `AvailableSectionTabs` read besides the
/// user's rights on the group (`can`).
pub struct GroupFacts {
    pub id: i64,
    /// `group.feature_enabled?(:new_collaborations)`.
    pub new_collaborations: bool,
    pub content: canvas_db::nav_tabs::GroupContent,
}

/// `Group#tabs_available(user)` filtered through `AvailableSectionTabs`.
pub fn group_tabs(g: &GroupFacts, can: &dyn Fn(&str) -> bool) -> Vec<Tab> {
    let base = format!("/groups/{}", g.id);
    let p = |s: &str| format!("{base}{s}");
    let mut tabs = vec![
        Tab::link(GROUP_TAB_HOME, "Home", "home", base.clone()),
        Tab::link(GROUP_TAB_ANNOUNCEMENTS, "Announcements", "announcements", p("/announcements")),
        Tab::link(GROUP_TAB_PAGES, "Pages", "pages", p("/wiki")),
        Tab::link(GROUP_TAB_PEOPLE, "People", "people", p("/users")),
        Tab::link(GROUP_TAB_DISCUSSIONS, "Discussions", "discussions", p("/discussion_topics")),
        Tab::link(GROUP_TAB_FILES, "Files", "files", p("/files")),
    ];
    if can("read") {
        if g.content.has_conference_plugin() || g.content.conference_lti {
            tabs.push(Tab::link(
                GROUP_TAB_CONFERENCES,
                g.content.conference_tab_name(),
                "conferences",
                p("/conferences"),
            ));
        }
        if !g.new_collaborations && g.content.has_collaborations {
            tabs.push(Tab::link(
                GROUP_TAB_COLLABORATIONS,
                "Collaborations",
                "collaborations",
                p("/collaborations"),
            ));
        }
        if g.new_collaborations {
            tabs.push(Tab::link(
                GROUP_TAB_COLLABORATIONS_NEW,
                "Collaborations",
                "collaborations",
                p("/lti_collaborations"),
            ));
        }
    }
    tabs
}

/// What `Course#tabs_available` reads for a course that isn't K-5,
/// Horizon, or searchable, besides the user's rights on it (`can`).
pub struct CourseFacts {
    pub id: i64,
    /// `tab_configuration`: each saved tab's id and `hidden`.
    pub config: Vec<(TabId, bool)>,
    pub course_paces: bool,
    pub a11y_checker: bool,
    /// The course's `ai_experiences` flag.
    pub ai_experiences: bool,
    /// The account's `notebook` flag.
    pub notebook: bool,
    /// The course's `new_collaborations` flag.
    pub new_collaborations: bool,
    pub template: bool,
    pub allow_student_discussion_topics: bool,
    pub content: canvas_db::nav_tabs::CourseContent,
    /// The course and account chain's `course_navigation` tools the user may see.
    pub tools: Vec<ToolTab>,
}

/// `Course.default_tabs`, hrefs resolved.
pub fn course_defaults(id: i64, conference_label: &str) -> Vec<Tab> {
    let b = format!("/courses/{}", crate::shard::to_param(id));
    let p = |s: &str| format!("{b}{s}");
    let mut rubrics = Tab::link(TAB_RUBRICS, "Rubrics", "rubrics", p("/rubrics"));
    rubrics.visibility = Some("admins".into());
    vec![
        Tab::link(TAB_HOME, "Home", "home", b.clone()),
        Tab::link(TAB_ANNOUNCEMENTS, "Announcements", "announcements", p("/announcements")),
        Tab::link(TAB_ASSIGNMENTS, "Assignments", "assignments", p("/assignments")),
        Tab::link(TAB_DISCUSSIONS, "Discussions", "discussions", p("/discussion_topics")),
        Tab::link(TAB_GRADES, "Grades", "grades", p("/grades")),
        Tab::link(TAB_PEOPLE, "People", "people", p("/users")),
        Tab::link(TAB_PAGES, "Pages", "pages", p("/wiki")),
        Tab::link(TAB_FILES, "Files", "files", p("/files")),
        Tab::link(TAB_SYLLABUS, "Syllabus", "syllabus", p("/assignments/syllabus")),
        Tab::link(TAB_OUTCOMES, "Outcomes", "outcomes", p("/outcomes")),
        rubrics,
        Tab::link(TAB_QUIZZES, "Quizzes", "quizzes", p("/quizzes")),
        Tab::link(TAB_MODULES, "Modules", "modules", p("/modules")),
        Tab::link(TAB_CONFERENCES, conference_label, "conferences", p("/conferences")),
        Tab::link(TAB_COLLABORATIONS, "Collaborations", "collaborations", p("/collaborations")),
        Tab::link(TAB_COLLABORATIONS_NEW, "Collaborations", "collaborations", p("/lti_collaborations")),
        Tab::link(TAB_SETTINGS, "Settings", "settings", p("/settings")),
    ]
}

/// `Course#tabs_available(user, include_external: true,
/// include_hidden_unused: true)`, then `AvailableSectionTabs`' filter.
pub fn course_tabs(c: &CourseFacts, can: &dyn Fn(&str) -> bool) -> Vec<Tab> {
    course_tabs_with(c, can, false, false, vec![])
}

/// `Course#tabs_available(user, for_reordering: true)`, as the settings
/// page's `sortable_tabs` reads it: no access filters, so hidden tools stay.
/// `horizon`: `Course.horizon_course_nav_tabs`.
pub fn course_tabs_for_reordering(c: &CourseFacts, can: &dyn Fn(&str) -> bool, horizon: bool) -> Vec<Tab> {
    course_tabs_full(c, can, horizon, false, true, vec![])
}

/// [`course_tabs`] for the tabs API (`tabs_available(api: true)`): hidden
/// external tools stay for a user who can `read_as_admin`.
pub fn course_tabs_api(c: &CourseFacts, can: &dyn Fn(&str) -> bool) -> Vec<Tab> {
    course_tabs_with(c, can, false, true, vec![])
}

/// [`course_tabs_api`] with the course's `NavMenuLinkTabs.course_tabs`
/// (external tabs after the tools; hidden ones stay, marked hidden).
pub fn course_tabs_api_with_links(c: &CourseFacts, can: &dyn Fn(&str) -> bool, links: Vec<Tab>) -> Vec<Tab> {
    course_tabs_with(c, can, false, true, links)
}

/// `Course::HORIZON_HIDDEN_TABS`.
const HORIZON_HIDDEN_TABS: [i64; 6] =
    [TAB_HOME, TAB_RUBRICS, TAB_OUTCOMES, TAB_COLLABORATIONS, TAB_COLLABORATIONS_NEW, TAB_DISCUSSIONS];

/// [`course_tabs`] for a horizon course: `Course.horizon_course_nav_tabs`
/// drops `HORIZON_HIDDEN_TABS` and renames Syllabus to Overview.
pub fn horizon_course_nav_tabs(c: &CourseFacts, can: &dyn Fn(&str) -> bool) -> Vec<Tab> {
    course_tabs_with(c, can, true, false, vec![])
}

fn course_tabs_with(c: &CourseFacts, can: &dyn Fn(&str) -> bool, horizon: bool, api: bool, links: Vec<Tab>) -> Vec<Tab> {
    course_tabs_full(c, can, horizon, api, false, links)
}

fn add_search(c: &CourseFacts, defaults: &mut Vec<Tab>) {
    if c.content.smart_search {
        defaults.insert(1, Tab::link(TAB_SEARCH, "IgniteAI Search", "search", format!("/courses/{}/search", crate::shard::to_param(c.id))));
    }
}

fn place_search(tabs: &mut Vec<Tab>, defaults: &mut Vec<Tab>) {
    if !tabs.is_empty() && let Some(at) = defaults.iter().position(|t| t.is(TAB_SEARCH)) {
        tabs.insert(1, defaults.remove(at));
    }
}

fn add_youtube_migration(c: &CourseFacts, tabs: &mut Vec<Tab>, can: &dyn Fn(&str) -> bool) {
    if c.content.youtube_migration && rights::GRANULAR_MANAGE_COURSE_CONTENT.iter().any(|p| can(p)) {
        let at = tabs.iter().position(|t| t.is(TAB_SETTINGS)).unwrap_or(tabs.len());
        tabs.insert(at, Tab::link(TAB_YOUTUBE_MIGRATION, "YouTube Migration", "youtube_migration",
            format!("/courses/{}/youtube_migration", crate::shard::to_param(c.id))));
    }
}

/// `reorder`: `for_reordering: true` skips the access filters.
pub fn course_tabs_full(c: &CourseFacts, can: &dyn Fn(&str) -> bool, horizon: bool, api: bool, reorder: bool, links: Vec<Tab>) -> Vec<Tab> {
    use rights::*;
    let any = |rights: &[&[&str]]| rights.iter().flat_map(|r| r.iter()).any(|r| can(r));
    let p = |s: &str| format!("/courses/{}{s}", crate::shard::to_param(c.id));
    let mut defaults = course_defaults(c.id, c.content.conference_tab_name());
    if horizon {
        defaults.retain(|t| !HORIZON_HIDDEN_TABS.iter().any(|&h| t.is(h)));
        if let Some(t) = defaults.iter_mut().find(|t| t.is(TAB_SYLLABUS)) {
            t.label = "Overview".into();
        }
    }
    add_search(c, &mut defaults);
    if c.course_paces && any(&[GRANULAR_MANAGE_COURSE_CONTENT]) {
        let at = defaults.iter().position(|t| t.is(TAB_MODULES)).expect("modules tab") + 1;
        defaults.insert(at, Tab::link(TAB_COURSE_PACES, "Course Pacing", "course_paces", p("/course_pacing")));
    }
    if c.a11y_checker && any(&[GRANULAR_MANAGE_COURSE_CONTENT]) {
        defaults.push(Tab::link(TAB_ACCESSIBILITY, "Accessibility", "accessibility", p("/accessibility")));
    }
    let ai = Tab::link(TAB_AI_EXPERIENCES, "AI Experiences", "ai_experiences", p("/ai_experiences"));
    if c.ai_experiences {
        let at = defaults.iter().position(|t| t.is(TAB_SETTINGS)).unwrap_or(defaults.len());
        defaults.insert(at, ai);
    }
    if c.notebook {
        let mut t = Tab::link(TAB_NOTEBOOK, "Notebook", "notebook", p("/notebook"));
        t.visibility = Some("members".into());
        defaults.push(t);
    }
    let home = defaults.iter().find(|t| t.is(TAB_HOME)).cloned();
    let settings = defaults.iter().find(|t| t.is(TAB_SETTINGS)).cloned();
    let mut external: Vec<Tab> = c.tools.iter().map(|t| t.tab("courses", c.id)).collect();
    external.extend(links);

    // the saved order, each entry filled in from its default or tool tab
    let mut tabs = vec![];
    for (id, hidden) in &c.config {
        let found = defaults.iter().chain(external.iter()).find(|t| &t.id == id).cloned();
        let Some(mut tab) = found else { continue };
        tab.hidden = *hidden;
        defaults.retain(|t| &t.id != id);
        external.retain(|t| &t.id != id);
        tabs.push(tab);
    }
    place_search(&mut tabs, &mut defaults);
    if let Some(at) = defaults.iter().position(|t| t.is(TAB_AI_EXPERIENCES))
        && !tabs.is_empty()
    {
        let ai = defaults.remove(at);
        let at = tabs.iter().position(|t| t.is(TAB_SETTINGS)).unwrap_or(tabs.len());
        tabs.insert(at, ai);
    }
    tabs.append(&mut defaults);
    tabs.append(&mut external);
    tabs.retain(|t| !t.is(TAB_SETTINGS));
    tabs.extend(settings);
    tabs.retain(|t| !t.is(TAB_HOME));
    if let Some(home) = home {
        tabs.insert(0, home);
    }

    let content = &c.content;
    let unused = [
        (TAB_MODULES, content.modules),
        (TAB_FILES, content.files),
        (TAB_QUIZZES, content.quizzes),
        (TAB_ASSIGNMENTS, content.assignments),
        (TAB_ANNOUNCEMENTS, content.announcements),
        (TAB_OUTCOMES, content.outcomes),
        (TAB_PAGES, content.pages || content.student_wiki_edits),
        (TAB_CONFERENCES, can("create_conferences")),
        (TAB_DISCUSSIONS, content.discussions || c.allow_student_discussion_topics),
    ];
    for (id, has) in unused {
        if !has && let Some(t) = tabs.iter_mut().find(|t| t.is(id)) {
            t.unused = true;
        }
    }

    if !reorder {
        filter_course_tabs(&mut tabs, can, api);
    }
    available_section_tabs(c, &mut tabs, api);
    add_youtube_migration(c, &mut tabs, can);
    tabs
}

/// `tabs_available`' "remove tabs that the user doesn't have access to"
/// block (skipped `for_reordering`).
fn filter_course_tabs(out: &mut Vec<Tab>, can: &dyn Fn(&str) -> bool, api: bool) {
    use rights::*;
    let any = |rights: &[&[&str]]| rights.iter().flat_map(|r| r.iter()).any(|r| can(r));
    let mut tabs = std::mem::take(out);
    let delete_unless = |tabs: &mut Vec<Tab>, ids: &[i64], rights: &[&[&str]]| {
        if tabs.iter().any(|t| ids.iter().any(|&i| t.is(i))) && !any(rights) {
            tabs.retain(|t| !ids.iter().any(|&i| t.is(i)));
        }
    };
    let read = &["read"][..];
    delete_unless(
        &mut tabs,
        &[TAB_HOME, TAB_ANNOUNCEMENTS, TAB_PAGES, TAB_OUTCOMES, TAB_CONFERENCES, TAB_COLLABORATIONS, TAB_MODULES],
        &[read, GRANULAR_MANAGE_COURSE_CONTENT],
    );
    if !any(&[&["participate_as_student", "read_as_admin"]]) {
        tabs.retain(|t| t.visibility.as_deref() != Some("members"));
    }
    delete_unless(&mut tabs, &[TAB_ASSIGNMENTS, TAB_QUIZZES], &[read, GRANULAR_MANAGE_COURSE_CONTENT, GRANULAR_MANAGE_ASSIGNMENT]);
    delete_unless(
        &mut tabs,
        &[TAB_SYLLABUS],
        &[&["read", "read_syllabus"], GRANULAR_MANAGE_COURSE_CONTENT, GRANULAR_MANAGE_ASSIGNMENT],
    );
    if !can("read_as_admin") {
        tabs.retain(|t| t.visibility.as_deref() != Some("admins"));
    }
    // hidden tools never show in the nav (the API keeps them for admins)
    if !(api && can("read_as_admin")) {
        // (hidden nav menu links stay, crossed out)
        tabs.retain(|t| !(t.external && t.hidden && !matches!(t.id, TabId::NavMenuLink(_))));
    }
    delete_unless(&mut tabs, &[TAB_GRADES], &[&["read_grades", "view_all_grades", "manage_grades"]]);
    delete_unless(&mut tabs, &[TAB_PEOPLE], &[&["read_roster"]]);
    delete_unless(&mut tabs, &[TAB_DISCUSSIONS], &[&["read_forum", "post_to_forum", "create_forum", "moderate_forum"]]);
    delete_unless(&mut tabs, &[TAB_NOTEBOOK], &[&["participate_as_student"]]);
    delete_unless(&mut tabs, &[TAB_SETTINGS], &[&["read_as_admin"]]);
    delete_unless(&mut tabs, &[TAB_ANNOUNCEMENTS], &[&["read_announcements"]]);
    delete_unless(&mut tabs, &[TAB_RUBRICS], &[&["read_rubrics", "manage_rubrics"]]);
    delete_unless(&mut tabs, &[TAB_FILES], &[&["read_files"], GRANULAR_FILE]);
    if !any(&[GRANULAR_MANAGE_COURSE_CONTENT, &["participate_as_student", "read_as_admin"]]) {
        tabs.retain(|t| !t.is(TAB_OUTCOMES));
    }
    let staff = any(&[GRANULAR_MANAGE_COURSE_CONTENT, &["read_as_admin"]]);
    tabs.retain(|t| {
        let extra: &[&[&str]] = match t.id {
            TabId::Builtin(TAB_ASSIGNMENTS | TAB_SYLLABUS | TAB_QUIZZES) => {
                &[GRANULAR_MANAGE_COURSE_CONTENT, GRANULAR_MANAGE_ASSIGNMENT]
            }
            TabId::Builtin(TAB_GRADES) => &[&["view_all_grades", "manage_grades"]],
            TabId::Builtin(TAB_FILES) => &[GRANULAR_FILE],
            TabId::Builtin(TAB_DISCUSSIONS) => &[&["moderate_forum"]],
            TabId::Builtin(TAB_PEOPLE) => &[GRANULAR_MANAGE_USER],
            _ => &[],
        };
        !((t.hidden || t.unused) && !staff && (extra.is_empty() || !any(extra)))
    });
    *out = tabs;
}

/// `AvailableSectionTabs`' filter. The tabs API (`api`) filters
/// conferences by plugin only and keeps People in a template course.
fn available_section_tabs(c: &CourseFacts, tabs: &mut Vec<Tab>, api: bool) {
    tabs.retain(|t| match t.id {
        TabId::Builtin(TAB_COLLABORATIONS) => !c.new_collaborations && c.content.has_collaborations,
        TabId::Builtin(TAB_CONFERENCES) => c.content.has_conference_plugin() || (!api && c.content.conference_lti),
        TabId::Builtin(TAB_COLLABORATIONS_NEW) => c.new_collaborations,
        TabId::Builtin(TAB_PEOPLE) => api || !c.template,
        _ => true,
    });
}

/// `Course#tabs_available(user, course_subject_tabs: true, api: true)` for a
/// K-5 subject course: `Course.course_subject_tabs` (Home, Schedule, Modules,
/// Grades, Groups) plus the dynamic tabs, merged with `tab_configuration`.
pub fn course_subject_tabs(c: &CourseFacts, can: &dyn Fn(&str) -> bool, has_active_groups: bool) -> Vec<Tab> {
    course_subject_tabs_with_links(c, can, has_active_groups, vec![])
}

/// [`course_subject_tabs`] with the course's nav menu links among the
/// external tabs.
pub fn course_subject_tabs_with_links(c: &CourseFacts, can: &dyn Fn(&str) -> bool, has_active_groups: bool, links: Vec<Tab>) -> Vec<Tab> {
    use rights::*;
    let any = |rights: &[&[&str]]| rights.iter().flat_map(|r| r.iter()).any(|r| can(r));
    let b = format!("/courses/{}", crate::shard::to_param(c.id));
    let base = course_defaults(c.id, c.content.conference_tab_name());
    let pick = |id: i64| base.iter().find(|t| t.is(id)).cloned();
    let mut defaults: Vec<Tab> = [
        pick(TAB_HOME),
        Some(Tab::link(TAB_SCHEDULE, "Schedule", "schedule", b.clone())),
        pick(TAB_MODULES),
        pick(TAB_GRADES),
        Some(Tab::link(TAB_GROUPS, "Groups", "groups", format!("{b}/groups"))),
    ]
    .into_iter()
    .flatten()
    .collect();
    // the dynamic tabs join these defaults too (AI Experiences is then dropped)
    add_search(c, &mut defaults);
    if c.course_paces && any(&[GRANULAR_MANAGE_COURSE_CONTENT]) {
        let at = defaults.iter().position(|t| t.is(TAB_MODULES)).map_or(defaults.len(), |i| i + 1);
        defaults.insert(at, Tab::link(TAB_COURSE_PACES, "Course Pacing", "course_paces", format!("{b}/course_pacing")));
    }
    if c.a11y_checker && any(&[GRANULAR_MANAGE_COURSE_CONTENT]) {
        defaults.push(Tab::link(TAB_ACCESSIBILITY, "Accessibility", "accessibility", format!("{b}/accessibility")));
    }
    if c.notebook {
        let mut t = Tab::link(TAB_NOTEBOOK, "Notebook", "notebook", format!("{b}/notebook"));
        t.visibility = Some("members".into());
        defaults.push(t);
    }
    let mut external: Vec<Tab> = c.tools.iter().map(|t| t.tab("courses", c.id)).collect();
    external.extend(links);
    let mut tabs = vec![];
    for (id, hidden) in &c.config {
        let found = defaults.iter().chain(external.iter()).find(|t| &t.id == id).cloned();
        let Some(mut tab) = found else { continue };
        tab.hidden = *hidden;
        defaults.retain(|t| &t.id != id);
        external.retain(|t| &t.id != id);
        tabs.push(tab);
    }
    // an unsaved Schedule goes second
    if let Some(at) = defaults.iter().position(|t| t.is(TAB_SCHEDULE))
        && !tabs.is_empty()
    {
        let sched = defaults.remove(at);
        tabs.insert(1, sched);
    }
    place_search(&mut tabs, &mut defaults);
    tabs.append(&mut defaults);
    tabs.append(&mut external);
    // tools at the bottom, with Groups last when it ended the list
    let (ext, mut tabs): (Vec<Tab>, Vec<Tab>) = tabs.into_iter().partition(|t| t.external);
    let groups = if tabs.last().is_some_and(|t| t.is(TAB_GROUPS)) { tabs.pop() } else { None };
    tabs.extend(ext);
    tabs.extend(groups);

    if !can("read_as_admin") && !has_active_groups {
        tabs.retain(|t| !t.is(TAB_GROUPS));
    }
    let delete_unless = |tabs: &mut Vec<Tab>, ids: &[i64], rights: &[&[&str]]| {
        if tabs.iter().any(|t| ids.iter().any(|&i| t.is(i))) && !any(rights) {
            tabs.retain(|t| !ids.iter().any(|&i| t.is(i)));
        }
    };
    let read = &["read"][..];
    delete_unless(&mut tabs, &[TAB_HOME, TAB_MODULES], &[read, GRANULAR_MANAGE_COURSE_CONTENT]);
    delete_unless(&mut tabs, &[TAB_NOTEBOOK], &[&["participate_as_student"]]);
    if !any(&[&["participate_as_student", "read_as_admin"]]) {
        tabs.retain(|t| t.visibility.as_deref() != Some("members"));
    }
    if !can("read_as_admin") {
        tabs.retain(|t| t.visibility.as_deref() != Some("admins"));
    }
    if !can("read_as_admin") {
        tabs.retain(|t| !(t.external && t.hidden && !matches!(t.id, TabId::NavMenuLink(_))));
    }
    delete_unless(&mut tabs, &[TAB_GRADES], &[&["read_grades", "view_all_grades", "manage_grades"]]);
    delete_unless(&mut tabs, &[TAB_GROUPS], &[&["read_roster"]]);
    let staff = any(&[GRANULAR_MANAGE_COURSE_CONTENT, &["read_as_admin"]]);
    tabs.retain(|t| {
        let extra: &[&[&str]] = match t.id {
            TabId::Builtin(TAB_GRADES) => &[&["view_all_grades", "manage_grades"]],
            _ => &[],
        };
        !((t.hidden || t.unused) && !staff && (extra.is_empty() || !any(extra)))
    });
    add_youtube_migration(c, &mut tabs, can);
    tabs
}

/// `Course#tabs_available(user, include_external: true, include_hidden_unused: true)`
/// for a K-5 subject course's left-hand course nav (`elementary_course_nav_tabs`),
/// then `AvailableSectionTabs`' filter.
pub fn elementary_course_nav_tabs(c: &CourseFacts, can: &dyn Fn(&str) -> bool) -> Vec<Tab> {
    elementary_course_nav_tabs_with_links(c, can, vec![], false)
}

/// `api`: the tabs API keeps hidden tools for a user who can `read_as_admin`.
pub fn elementary_course_nav_tabs_with_links(c: &CourseFacts, can: &dyn Fn(&str) -> bool, links: Vec<Tab>, api: bool) -> Vec<Tab> {
    use rights::*;
    let any = |rights: &[&[&str]]| rights.iter().flat_map(|r| r.iter()).any(|r| can(r));
    let p = |s: &str| format!("/courses/{}{s}", crate::shard::to_param(c.id));
    let mut defaults: Vec<Tab> = course_defaults(c.id, c.content.conference_tab_name())
        .into_iter()
        .filter(|t| !t.is(TAB_HOME))
        .map(|mut t| {
            if t.is(TAB_SYLLABUS) {
                t.label = "Important Info".into();
            }
            t
        })
        .collect();
    add_search(c, &mut defaults);
    if c.course_paces && any(&[GRANULAR_MANAGE_COURSE_CONTENT]) {
        let at = defaults.iter().position(|t| t.is(TAB_MODULES)).expect("modules tab") + 1;
        defaults.insert(at, Tab::link(TAB_COURSE_PACES, "Course Pacing", "course_paces", p("/course_pacing")));
    }
    if c.a11y_checker && any(&[GRANULAR_MANAGE_COURSE_CONTENT]) {
        defaults.push(Tab::link(TAB_ACCESSIBILITY, "Accessibility", "accessibility", p("/accessibility")));
    }
    if c.ai_experiences {
        let at = defaults.iter().position(|t| t.is(TAB_SETTINGS)).unwrap_or(defaults.len());
        defaults.insert(at, Tab::link(TAB_AI_EXPERIENCES, "AI Experiences", "ai_experiences", p("/ai_experiences")));
    }
    if c.notebook {
        let mut t = Tab::link(TAB_NOTEBOOK, "Notebook", "notebook", p("/notebook"));
        t.visibility = Some("members".into());
        defaults.push(t);
    }
    let settings = defaults.iter().find(|t| t.is(TAB_SETTINGS)).cloned();
    let hidden_in_config: std::collections::HashSet<&TabId> = c
        .config
        .iter()
        .filter_map(|(id, hidden)| hidden.then_some(id))
        .collect();
    // tools keep their own `hidden` (`default: disabled`); only nav menu
    // links take it from the configuration
    let mut external: Vec<Tab> = c.tools.iter().map(|t| t.tab("courses", c.id)).collect();

    external.extend(links.into_iter().map(|mut t| {
        t.hidden = hidden_in_config.contains(&t.id);
        t
    }));

    // `start_from_tab_config` is false for K-5 subject course left-nav.
    let mut tabs = defaults;
    tabs.append(&mut external);
    tabs.retain(|t| !t.is(TAB_SETTINGS));
    tabs.extend(settings);

    let content = &c.content;
    let unused = [
        (TAB_MODULES, content.modules),
        (TAB_FILES, content.files),
        (TAB_QUIZZES, content.quizzes),
        (TAB_ASSIGNMENTS, content.assignments),
        (TAB_ANNOUNCEMENTS, content.announcements),
        (TAB_OUTCOMES, content.outcomes),
        (TAB_PAGES, content.pages || content.student_wiki_edits),
        (TAB_CONFERENCES, can("create_conferences")),
        (TAB_DISCUSSIONS, content.discussions || c.allow_student_discussion_topics),
    ];
    for (id, has) in unused {
        if !has && let Some(t) = tabs.iter_mut().find(|t| t.is(id)) {
            t.unused = true;
        }
    }

    let delete_unless = |tabs: &mut Vec<Tab>, ids: &[i64], rights: &[&[&str]]| {
        if tabs.iter().any(|t| ids.iter().any(|&i| t.is(i))) && !any(rights) {
            tabs.retain(|t| !ids.iter().any(|&i| t.is(i)));
        }
    };
    let read = &["read"][..];
    delete_unless(
        &mut tabs,
        &[TAB_HOME, TAB_ANNOUNCEMENTS, TAB_PAGES, TAB_OUTCOMES, TAB_CONFERENCES, TAB_COLLABORATIONS, TAB_MODULES],
        &[read, GRANULAR_MANAGE_COURSE_CONTENT],
    );
    if !any(&[&["participate_as_student", "read_as_admin"]]) {
        tabs.retain(|t| t.visibility.as_deref() != Some("members"));
    }
    delete_unless(&mut tabs, &[TAB_ASSIGNMENTS, TAB_QUIZZES], &[read, GRANULAR_MANAGE_COURSE_CONTENT, GRANULAR_MANAGE_ASSIGNMENT]);
    delete_unless(
        &mut tabs,
        &[TAB_SYLLABUS],
        &[&["read", "read_syllabus"], GRANULAR_MANAGE_COURSE_CONTENT, GRANULAR_MANAGE_ASSIGNMENT],
    );
    if !can("read_as_admin") {
        tabs.retain(|t| t.visibility.as_deref() != Some("admins"));
    }
    // `hidden_external_tabs` reads the configuration's hidden ids here
    if !(api && can("read_as_admin")) {
        tabs.retain(|t| !(t.external && !matches!(t.id, TabId::NavMenuLink(_)) && hidden_in_config.contains(&t.id)));
    }
    delete_unless(&mut tabs, &[TAB_GRADES], &[&["read_grades", "view_all_grades", "manage_grades"]]);
    delete_unless(&mut tabs, &[TAB_PEOPLE], &[&["read_roster"]]);
    delete_unless(&mut tabs, &[TAB_DISCUSSIONS], &[&["read_forum", "post_to_forum", "create_forum", "moderate_forum"]]);
    delete_unless(&mut tabs, &[TAB_NOTEBOOK], &[&["participate_as_student"]]);
    delete_unless(&mut tabs, &[TAB_SETTINGS], &[&["read_as_admin"]]);
    delete_unless(&mut tabs, &[TAB_ANNOUNCEMENTS], &[&["read_announcements"]]);
    delete_unless(&mut tabs, &[TAB_RUBRICS], &[&["read_rubrics", "manage_rubrics"]]);
    delete_unless(&mut tabs, &[TAB_FILES], &[&["read_files"], GRANULAR_FILE]);
    if !any(&[GRANULAR_MANAGE_COURSE_CONTENT, &["participate_as_student", "read_as_admin"]]) {
        tabs.retain(|t| !t.is(TAB_OUTCOMES));
    }
    let staff = any(&[GRANULAR_MANAGE_COURSE_CONTENT, &["read_as_admin"]]);
    tabs.retain(|t| {
        let extra: &[&[&str]] = match t.id {
            TabId::Builtin(TAB_ASSIGNMENTS | TAB_SYLLABUS | TAB_QUIZZES) => {
                &[GRANULAR_MANAGE_COURSE_CONTENT, GRANULAR_MANAGE_ASSIGNMENT]
            }
            TabId::Builtin(TAB_GRADES) => &[&["view_all_grades", "manage_grades"]],
            TabId::Builtin(TAB_FILES) => &[GRANULAR_FILE],
            TabId::Builtin(TAB_DISCUSSIONS) => &[&["moderate_forum"]],
            TabId::Builtin(TAB_PEOPLE) => &[GRANULAR_MANAGE_USER],
            _ => &[],
        };
        !((t.hidden || t.unused) && !staff && (extra.is_empty() || !any(extra)))
    });
    tabs.retain(|t| match t.id {
        TabId::Builtin(TAB_COLLABORATIONS) => !c.new_collaborations && c.content.has_collaborations,
        TabId::Builtin(TAB_CONFERENCES) => c.content.has_conference_plugin() || c.content.conference_lti,
        TabId::Builtin(TAB_COLLABORATIONS_NEW) => c.new_collaborations,
        TabId::Builtin(TAB_PEOPLE) => !c.template,
        _ => true,
    });
    add_youtube_migration(c, &mut tabs, can);
    tabs
}

/// `Course#tabs_available(user, include_external: false, include_hidden_unused: true)`
/// for a K-5 homeroom course (`Course.default_homeroom_tabs`), then
/// `AvailableSectionTabs`' filter.
pub fn elementary_homeroom_nav_tabs(c: &CourseFacts, can: &dyn Fn(&str) -> bool) -> Vec<Tab> {
    use rights::*;
    let any = |rights: &[&[&str]]| rights.iter().flat_map(|r| r.iter()).any(|r| can(r));
    let p = |s: &str| format!("/courses/{}{s}", crate::shard::to_param(c.id));
    let mut defaults: Vec<Tab> = [
        TAB_ANNOUNCEMENTS,
        TAB_SYLLABUS,
        TAB_PEOPLE,
        TAB_FILES,
        TAB_SETTINGS,
    ]
    .into_iter()
    .filter_map(|id| {
        course_defaults(c.id, c.content.conference_tab_name())
            .into_iter()
            .find(|t| t.is(id))
            .map(|mut t| {
                if t.is(TAB_SYLLABUS) {
                    t.label = "Important Info".into();
                }
                t
            })
    })
    .collect();
    add_search(c, &mut defaults);
    if c.a11y_checker && any(&[GRANULAR_MANAGE_COURSE_CONTENT]) {
        defaults.push(Tab::link(TAB_ACCESSIBILITY, "Accessibility", "accessibility", p("/accessibility")));
    }
    if c.ai_experiences {
        let at = defaults.iter().position(|t| t.is(TAB_SETTINGS)).unwrap_or(defaults.len());
        defaults.insert(at, Tab::link(TAB_AI_EXPERIENCES, "AI Experiences", "ai_experiences", p("/ai_experiences")));
    }
    if c.notebook {
        let mut t = Tab::link(TAB_NOTEBOOK, "Notebook", "notebook", p("/notebook"));
        t.visibility = Some("members".into());
        defaults.push(t);
    }
    let settings = defaults.iter().find(|t| t.is(TAB_SETTINGS)).cloned();

    // `include_external = false` and `start_from_tab_config = true` for K-5 homeroom.
    let mut tabs = vec![];
    for (id, hidden) in &c.config {
        let found = defaults.iter().find(|t| &t.id == id).cloned();
        let Some(mut tab) = found else { continue };
        tab.hidden = *hidden;
        defaults.retain(|t| &t.id != id);
        tabs.push(tab);
    }
    place_search(&mut tabs, &mut defaults);
    if let Some(at) = defaults.iter().position(|t| t.is(TAB_AI_EXPERIENCES))
        && !tabs.is_empty()
    {
        let ai = defaults.remove(at);
        let at = tabs.iter().position(|t| t.is(TAB_SETTINGS)).unwrap_or(tabs.len());
        tabs.insert(at, ai);
    }
    tabs.append(&mut defaults);
    tabs.retain(|t| !t.is(TAB_SETTINGS));
    tabs.extend(settings);

    let content = &c.content;
    let unused = [
        (TAB_FILES, content.files),
        (TAB_ANNOUNCEMENTS, content.announcements),
    ];
    for (id, has) in unused {
        if !has && let Some(t) = tabs.iter_mut().find(|t| t.is(id)) {
            t.unused = true;
        }
    }

    let delete_unless = |tabs: &mut Vec<Tab>, ids: &[i64], rights: &[&[&str]]| {
        if tabs.iter().any(|t| ids.iter().any(|&i| t.is(i))) && !any(rights) {
            tabs.retain(|t| !ids.iter().any(|&i| t.is(i)));
        }
    };
    let read = &["read"][..];
    delete_unless(&mut tabs, &[TAB_ANNOUNCEMENTS], &[read, GRANULAR_MANAGE_COURSE_CONTENT]);
    if !any(&[&["participate_as_student", "read_as_admin"]]) {
        tabs.retain(|t| t.visibility.as_deref() != Some("members"));
    }
    delete_unless(
        &mut tabs,
        &[TAB_SYLLABUS],
        &[&["read", "read_syllabus"], GRANULAR_MANAGE_COURSE_CONTENT, GRANULAR_MANAGE_ASSIGNMENT],
    );
    if !can("read_as_admin") {
        tabs.retain(|t| t.visibility.as_deref() != Some("admins"));
    }
    delete_unless(&mut tabs, &[TAB_PEOPLE], &[&["read_roster"]]);
    delete_unless(&mut tabs, &[TAB_NOTEBOOK], &[&["participate_as_student"]]);
    delete_unless(&mut tabs, &[TAB_SETTINGS], &[&["read_as_admin"]]);
    delete_unless(&mut tabs, &[TAB_ANNOUNCEMENTS], &[&["read_announcements"]]);
    delete_unless(&mut tabs, &[TAB_FILES], &[&["read_files"], GRANULAR_FILE]);

    let staff = any(&[GRANULAR_MANAGE_COURSE_CONTENT, &["read_as_admin"]]);
    tabs.retain(|t| {
        let extra: &[&[&str]] = match t.id {
            TabId::Builtin(TAB_SYLLABUS) => &[GRANULAR_MANAGE_COURSE_CONTENT, GRANULAR_MANAGE_ASSIGNMENT],
            TabId::Builtin(TAB_FILES) => &[GRANULAR_FILE],
            TabId::Builtin(TAB_PEOPLE) => &[GRANULAR_MANAGE_USER],
            _ => &[],
        };
        !((t.hidden || t.unused) && !staff && (extra.is_empty() || !any(extra)))
    });
    tabs.retain(|t| match t.id {
        TabId::Builtin(TAB_PEOPLE) => !c.template,
        _ => true,
    });
    add_youtube_migration(c, &mut tabs, can);
    tabs
}

/// `Course#tabs_available(user, course_subject_tabs: true)` serialized as
/// Rails passes it to `js_env({ TABS: ... })` on `courses#show` for K-5
/// subject courses.
pub fn course_subject_tabs_json(
    c: &CourseFacts,
    config_opt: &[(TabId, Option<bool>)],
    has_active_groups: bool,
    can: &dyn Fn(&str) -> bool,
) -> Vec<serde_json::Value> {
    use rights::*;
    use serde_json::{Map, Value, json};

    #[derive(Clone)]
    struct SubjectTab {
        id: TabId,
        label: String,
        css_class: String,
        href_sym: &'static str,
        visibility: Option<String>,
        external: Option<bool>,
        hidden: Option<bool>,
        target: Option<String>,
        args: Option<Value>,
        from_config: bool,
    }

    let any = |rights: &[&[&str]]| rights.iter().flat_map(|r| r.iter()).any(|r| can(r));
    let builtin = |id: i64, label: &str, css_class: &str, href_sym: &'static str| SubjectTab {
        id: TabId::Builtin(id),
        label: label.into(),
        css_class: css_class.into(),
        href_sym,
        visibility: None,
        external: None,
        hidden: None,
        target: None,
        args: None,
        from_config: false,
    };

    // `Course.course_subject_tabs` order: HOME(0), SCHEDULE(19), MODULES(10), GRADES(5), GROUPS(7)
    let mut defaults = vec![
        builtin(TAB_HOME, "Home", "home", "course_path"),
        builtin(TAB_SCHEDULE, "Schedule", "schedule", "course_path"),
        builtin(TAB_MODULES, "Modules", "modules", "course_context_modules_path"),
        builtin(TAB_GRADES, "Grades", "grades", "course_grades_path"),
        builtin(TAB_GROUPS, "Groups", "groups", "course_groups_path"),
    ];
    if c.content.smart_search {
        defaults.insert(1, builtin(TAB_SEARCH, "IgniteAI Search", "search", "course_search_path"));
    }
    if c.course_paces && any(&[GRANULAR_MANAGE_COURSE_CONTENT]) {
        let at = defaults.iter().position(|t| t.id == TabId::Builtin(TAB_MODULES)).expect("modules") + 1;
        defaults.insert(at, builtin(TAB_COURSE_PACES, "Course Pacing", "course_paces", "course_course_pacing_path"));
    }
    if c.a11y_checker && any(&[GRANULAR_MANAGE_COURSE_CONTENT]) {
        defaults.push(builtin(TAB_ACCESSIBILITY, "Accessibility", "accessibility", "course_accessibility_index_path"));
    }
    if c.notebook {
        let mut t = builtin(TAB_NOTEBOOK, "Notebook", "notebook", "course_notebook_path");
        t.visibility = Some("members".into());
        defaults.push(t);
    }

    let mut external: Vec<SubjectTab> = c
        .tools
        .iter()
        .map(|t| {
            if t.lti2 {
                // `Lti::MessageHandler.lti_apps_tabs`; `js_env` stringifies the `_id` args
                let asset = format!("lti/message_handler_{}", t.tool_id);
                return SubjectTab {
                    id: TabId::MessageHandler(t.tool_id),
                    label: t.label.clone(),
                    css_class: asset,
                    href_sym: "course_basic_lti_launch_request_path",
                    visibility: None,
                    external: Some(true),
                    hidden: Some(false),
                    target: None,
                    args: Some(json!({
                        "message_handler_id": t.tool_id.to_string(),
                        "resource_link_fragment": "nav",
                        "course_id": c.id.to_string(),
                    })),
                    from_config: false,
                };
            }
            let asset = format!("context_external_tool_{}", t.tool_id);
            let mut args = vec![json!(c.id), json!(t.tool_id)];
            if t.blank {
                args.push(json!({ "display": "borderless" }));
            }
            SubjectTab {
                id: TabId::Tool(t.tool_id),
                label: t.label.clone(),
                css_class: asset,
                href_sym: "course_external_tool_path",
                visibility: t.visibility.clone(),
                external: Some(true),
                hidden: Some(t.hidden),
                target: t.blank.then(|| "_blank".into()),
                args: Some(Value::Array(args)),
                from_config: false,
            }
        })
        .collect();

    let mut tabs: Vec<SubjectTab> = vec![];
    for (id, hidden_opt) in config_opt {
        let found = defaults
            .iter()
            .chain(external.iter())
            .find(|t| &t.id == id)
            .cloned();
        let Some(mut tab) = found else { continue };
        tab.hidden = *hidden_opt;
        tab.from_config = true;
        defaults.retain(|t| &t.id != id);
        external.retain(|t| &t.id != id);
        tabs.push(tab);
    }

    if let Some(pos) = defaults.iter().position(|t| t.id == TabId::Builtin(TAB_SCHEDULE))
        && !tabs.is_empty()
    {
        let sched = defaults.remove(pos);
        tabs.insert(1, sched);
    }

    if !tabs.is_empty() && let Some(at) = defaults.iter().position(|t| t.id == TabId::Builtin(TAB_SEARCH)) {
        tabs.insert(1, defaults.remove(at));
    }
    tabs.append(&mut defaults);
    tabs.append(&mut external);
    tabs.retain(|t| t.id != TabId::Builtin(TAB_SETTINGS) && t.id != TabId::Builtin(TAB_AI_EXPERIENCES));

    let ext_tabs: Vec<SubjectTab> = tabs.iter().filter(|t| t.external == Some(true)).cloned().collect();
    tabs.retain(|t| t.external != Some(true));
    let groups_tab = if tabs.last().is_some_and(|t| t.id == TabId::Builtin(TAB_GROUPS)) {
        tabs.pop()
    } else {
        None
    };
    tabs.extend(ext_tabs);
    if let Some(g) = groups_tab {
        tabs.push(g);
    }

    // Hide Groups tab for students if there are no active groups
    if !can("read_as_admin") && !has_active_groups {
        tabs.retain(|t| t.id != TabId::Builtin(TAB_GROUPS));
    }

    let delete_unless = |tabs: &mut Vec<SubjectTab>, ids: &[i64], rights: &[&[&str]]| {
        if tabs.iter().any(|t| matches!(t.id, TabId::Builtin(b) if ids.contains(&b))) && !any(rights) {
            tabs.retain(|t| !matches!(t.id, TabId::Builtin(b) if ids.contains(&b)));
        }
    };
    let read = &["read"][..];
    delete_unless(&mut tabs, &[TAB_HOME, TAB_MODULES], &[read, GRANULAR_MANAGE_COURSE_CONTENT]);
    if !any(&[&["participate_as_student", "read_as_admin"]]) {
        tabs.retain(|t| t.visibility.as_deref() != Some("members"));
    }
    if !can("read_as_admin") {
        tabs.retain(|t| t.visibility.as_deref() != Some("admins"));
    }
    tabs.retain(|t| !(t.external == Some(true) && t.hidden == Some(true)));
    delete_unless(&mut tabs, &[TAB_GRADES], &[&["read_grades", "view_all_grades", "manage_grades"]]);
    delete_unless(&mut tabs, &[TAB_GROUPS], &[&["read_roster"]]);
    delete_unless(&mut tabs, &[TAB_NOTEBOOK], &[&["participate_as_student"]]);

    let staff = any(&[GRANULAR_MANAGE_COURSE_CONTENT, &["read_as_admin"]]);
    tabs.retain(|t| {
        let is_hidden = t.hidden == Some(true);
        let extra: &[&[&str]] = match t.id {
            TabId::Builtin(TAB_GRADES) => &[&["view_all_grades", "manage_grades"]],
            _ => &[],
        };
        !(is_hidden && !staff && (extra.is_empty() || !any(extra)))
    });

    if c.content.youtube_migration && any(&[GRANULAR_MANAGE_COURSE_CONTENT]) {
        tabs.push(builtin(TAB_YOUTUBE_MIGRATION, "YouTube Migration", "youtube_migration", "course_youtube_migration_path"));
    }
    tabs.into_iter()
        .map(|t| {
            let mut m = Map::new();
            let id_val = match t.id {
                TabId::Builtin(i) => json!(i),
                TabId::Tool(i) => json!(format!("context_external_tool_{i}")),
                TabId::NavMenuLink(i) => json!(format!("nav_menu_link_{i}")),
                TabId::MessageHandler(i) => json!(format!("lti/message_handler_{i}")),
            };
            if t.from_config {
                m.insert("id".into(), id_val);
                if let Some(h) = t.hidden {
                    m.insert("hidden".into(), json!(h));
                }
                m.insert("label".into(), json!(t.label));
                m.insert("href".into(), json!(t.href_sym));
                m.insert("css_class".into(), json!(t.css_class));
                m.insert("args".into(), t.args.unwrap_or(Value::Null));
                m.insert("visibility".into(), t.visibility.map_or(Value::Null, Value::String));
                m.insert("external".into(), t.external.map_or(Value::Null, Value::Bool));
                m.insert("icon".into(), Value::Null);
                if let Some(target) = t.target {
                    m.insert("target".into(), json!(target));
                }
            } else if t.external == Some(true) {
                m.insert("id".into(), id_val);
                m.insert("label".into(), json!(t.label));
                m.insert("css_class".into(), json!(t.css_class));
                if matches!(t.id, TabId::MessageHandler(_)) {
                    m.insert("href".into(), json!(t.href_sym));
                }
                m.insert("visibility".into(), t.visibility.map_or(Value::Null, Value::String));
                m.insert("href".into(), json!(t.href_sym));
                m.insert("external".into(), json!(true));
                m.insert("hidden".into(), json!(t.hidden.unwrap_or(false)));
                m.insert("args".into(), t.args.unwrap_or(Value::Null));
                if let Some(target) = t.target {
                    m.insert("target".into(), json!(target));
                }
            } else {
                m.insert("id".into(), id_val);
                m.insert("label".into(), json!(t.label));
                m.insert("css_class".into(), json!(t.css_class));
                m.insert("href".into(), json!(t.href_sym));
                if let Some(vis) = t.visibility {
                    m.insert("visibility".into(), json!(vis));
                }
            }
            Value::Object(m)
        })
        .collect()
}

/// `nav_name`: the left side's `aria-label`, from the path.
pub fn nav_name(fullpath: &str) -> &'static str {
    match () {
        _ if fullpath.starts_with("/courses") => "Courses Navigation Menu",
        _ if fullpath.starts_with("/profile") => "Account Navigation Menu",
        _ if fullpath.starts_with("/accounts") => "Admin Navigation Menu",
        _ if fullpath.starts_with("/groups") => "Groups Navigation Menu",
        _ => "Context Navigation Menu",
    }
}

/// The `courseMenuToggle` label for an expanded menu.
pub fn hide_menu_text(fullpath: &str) -> &'static str {
    match () {
        _ if fullpath.starts_with("/groups") => "Hide Groups Navigation Menu",
        _ if fullpath.starts_with("/accounts") => "Hide Admin Navigation Menu",
        _ if fullpath.starts_with("/profile") => "Hide Account Navigation Menu",
        _ if fullpath.starts_with("/courses") => "Hide Courses Navigation Menu",
        _ => "Hide Navigation Menu",
    }
}

pub fn show_menu_text(fullpath: &str) -> &'static str {
    match () {
        _ if fullpath.starts_with("/groups") => "Show Groups Navigation Menu",
        _ if fullpath.starts_with("/accounts") => "Show Admin Navigation Menu",
        _ if fullpath.starts_with("/profile") => "Show Account Navigation Menu",
        _ if fullpath.starts_with("/courses") => "Show Courses Navigation Menu",
        _ => "Show Navigation Menu",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn course(config: Vec<(TabId, bool)>) -> CourseFacts {
        CourseFacts {
            id: 7,
            config,
            course_paces: false,
            a11y_checker: false,
            ai_experiences: false,
            notebook: false,
            new_collaborations: false,
            template: false,
            allow_student_discussion_topics: true,
            content: canvas_db::nav_tabs::CourseContent { assignments: true, ..Default::default() },
            tools: vec![ToolTab { tool_id: 9, label: "Tool".into(), raw_label: None, visibility: None, hidden: false, blank: false, lti2: false }],
        }
    }

    fn labels(tabs: &[Tab]) -> Vec<&str> {
        tabs.iter().map(|t| t.label.as_str()).collect()
    }

    #[test]
    fn dynamic_tabs_keep_saved_search_position_and_gate_migration() {
        let mut c = course(vec![(TabId::Builtin(TAB_HOME), false), (TabId::Tool(9), false)]);
        c.content.smart_search = true;
        c.content.youtube_migration = true;
        c.content.conference_lti = true;
        let teacher = course_tabs(&c, &|_| true);
        let names = labels(&teacher);
        assert_eq!(&names[..3], ["Home", "IgniteAI Search", "Tool"]);
        assert_eq!(&names[names.len() - 2..], ["YouTube Migration", "Settings"]);
        assert!(names.contains(&"Conferences"));
        c.config.push((TabId::Builtin(TAB_SEARCH), false));
        let student = course_tabs(&c, &|p| matches!(p, "read" | "participate_as_student"));
        assert_eq!(&labels(&student)[..3], ["Home", "Tool", "IgniteAI Search"]);
        assert!(!labels(&student).contains(&"YouTube Migration"));
    }

    #[test]
    fn students_lose_hidden_unused_and_admin_tabs() {
        let c = course(vec![(TabId::Tool(9), false), (TabId::Builtin(TAB_ASSIGNMENTS), true)]);
        let student = |r: &str| matches!(r, "read" | "participate_as_student" | "read_grades" | "read_roster" | "read_forum" | "post_to_forum" | "read_announcements" | "read_files");
        assert_eq!(labels(&course_tabs(&c, &student)), ["Home", "Tool", "Discussions", "Grades", "People", "Syllabus"]);
        let teacher = |r: &str| r != "manage_rubrics";
        let tabs = course_tabs(&c, &teacher);
        assert_eq!(&labels(&tabs)[..3], ["Home", "Tool", "Assignments"]);
        assert!(tabs[2].hidden && tabs.iter().find(|t| t.label == "Pages").unwrap().unused);
        assert_eq!(labels(&tabs).last(), Some(&"Settings"));
    }

    #[test]
    fn renders_hidden_and_blank_tabs_like_section_tab_tag() {
        let mut t = Tab::link(TAB_PAGES, "Pages", "pages", "/courses/7/wiki");
        t.hidden = true;
        assert_eq!(
            t.html(None),
            r#"<li class="section section-hidden"><a id="pages-link" href="/courses/7/wiki" aria-label="Pages. Disabled. Not visible to students" class="pages" data-tooltip="" data-html-tooltip-title="Disabled. Not visible to students">Pages<i class="nav-icon icon-off" aria-hidden="true" role="presentation"></i></a></li>"#
        );
        let tool = ToolTab { tool_id: 5, label: "T".into(), raw_label: None, visibility: None, hidden: false, blank: true, lti2: false }.tab("courses", 7);
        assert_eq!(
            tool.html(Some("x")),
            r#"<li class="section"><a id="context_external_tool_5-link" href="/courses/7/external_tools/5?display=borderless" class="context_external_tool_5" rel="opener" target="_blank">T</a></li>"#
        );
    }

    #[test]
    fn k5_subject_tabs_match_rails_order_and_filtering() {
        let c = course(vec![]);
        let teacher = |r: &str| r != "manage_rubrics";
        let student = |r: &str| matches!(r, "read" | "participate_as_student" | "read_grades" | "read_roster");
        let t_tabs = course_subject_tabs_json(&c, &[], false, &teacher);
        let t_labels: Vec<&str> = t_tabs.iter().map(|v| v["label"].as_str().unwrap()).collect();
        // External tools sit before Groups when Groups wasn't reordered
        assert_eq!(t_labels, ["Home", "Schedule", "Modules", "Grades", "Tool", "Groups"]);

        let s_no_groups = course_subject_tabs_json(&c, &[], false, &student);
        let s_labels: Vec<&str> = s_no_groups.iter().map(|v| v["label"].as_str().unwrap()).collect();
        assert_eq!(s_labels, ["Home", "Schedule", "Modules", "Grades", "Tool"]);

        let s_with_groups = course_subject_tabs_json(&c, &[], true, &student);
        let s_labels_g: Vec<&str> = s_with_groups.iter().map(|v| v["label"].as_str().unwrap()).collect();
        assert_eq!(s_labels_g, ["Home", "Schedule", "Modules", "Grades", "Tool", "Groups"]);

        // Hidden Grades in tab_configuration inserts Schedule at index 1 (before Home)
        let cfg = vec![(TabId::Builtin(TAB_GRADES), Some(true))];
        let s_hidden = course_subject_tabs_json(&c, &cfg, false, &student);
        let sh_labels: Vec<&str> = s_hidden.iter().map(|v| v["label"].as_str().unwrap()).collect();
        assert_eq!(sh_labels, ["Schedule", "Home", "Modules", "Tool"]);

        // Elementary left-nav drops Home and renames Syllabus to Important Info
        let nav_tabs = elementary_course_nav_tabs(&c, &teacher);
        assert!(nav_tabs.iter().all(|t| !t.is(TAB_HOME)));
        assert_eq!(nav_tabs.iter().find(|t| t.is(TAB_SYLLABUS)).unwrap().label, "Important Info");

        // Elementary homeroom nav keeps Announcements, Important Info, People, Files, Settings (no external tools)
        let hr_tabs = elementary_homeroom_nav_tabs(&c, &teacher);
        assert_eq!(labels(&hr_tabs), ["Announcements", "Important Info", "People", "Files", "Settings"]);
    }
}
