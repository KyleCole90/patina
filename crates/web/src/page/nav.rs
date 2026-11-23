//! The navigation chrome a page supplies: breadcrumbs (`add_crumb`) and the
//! left side's section tabs (`section_tabs`, `SectionTabTag`), plus the tab
//! lists of the contexts the port renders.

use super::Shell;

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

/// A section tab as `SectionTabTag` renders it: a plain internal link.
#[derive(Clone, Debug, serde::Serialize)]
pub struct Tab {
    pub label: &'static str,
    pub css_class: &'static str,
    pub href: &'static str,
}

impl Tab {
    /// `SectionTabTag#a_id`.
    pub fn a_id(&self) -> String {
        format!("{}-link", self.label.to_lowercase().replace(' ', "-"))
    }
}

/// `UserProfile#tabs_available(user, root_account:)`, for a user the shell
/// accepted (no user-navigation tools, nav menu links, observer links, or
/// profiles setting).
pub fn profile_tabs(shell: &Shell) -> Vec<Tab> {
    let mut tabs = vec![
        Tab { label: "Notifications", css_class: "notifications", href: "/profile/communication" },
        Tab { label: "Files", css_class: "files", href: "/files" },
        Tab { label: "Settings", css_class: "profile_settings", href: "/profile/settings" },
    ];
    if shell.eportfolios_enabled() {
        let label = if shell.flag(super::Owner::Root, "eportfolio_deprecation_notice") {
            "ePortfolios (Legacy)"
        } else {
            "ePortfolios"
        };
        tabs.push(Tab { label, css_class: "eportfolios", href: "/dashboard/eportfolios" });
    }
    if shell.non_student_enrollment() || shell.account_membership() {
        tabs.push(Tab { label: "Shared Content", css_class: "content_shares", href: "/profile/content_shares" });
    }
    if shell.fake_student() {
        tabs.truncate(2);
    }
    tabs.push(Tab {
        label: "Global Announcements",
        css_class: "past_global_announcements",
        href: "/account_notifications",
    });
    tabs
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
