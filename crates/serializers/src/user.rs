//! `Api::V1::User#user_json` and `#user_display_json`.

use canvas_db::serializer_rows::User;
use canvas_policy::facts::Settings;
use canvas_policy::ids::{AccountId, UserId};
use serde_json::{Map, Value, json};

use crate::{Json, ProjectionError, View, opt, service_enabled, time};

/// The includes `user_json` reads that the port doesn't build.
const EXTRA_INCLUDES: &[(&str, &str)] = &[
    ("deleted_pseudonyms", "user_json deleted_pseudonyms"),
    ("avatar_state", "user_json avatar_state"),
    ("sections", "user_json sections"),
    ("group_ids", "user_json group_ids"),
    ("effective_locale", "user_json effective_locale"),
    ("confirmation_url", "user_json confirmation_url"),
    ("last_login", "user_json last_login"),
    ("permissions", "user_json permissions"),
    ("time_zone", "user_json time_zone"),
    ("lti_id", "user_json lti_id"),
    ("uuid", "user_json uuid"),
    ("temporary_enrollment_providers", "temporary enrollment providers"),
];

/// One `user_json` call.
pub struct UserArgs<'a> {
    pub user: i64,
    pub includes: &'a [String],
    /// The `@context` (and `context`) course; `None` for no course.
    pub course: Option<i64>,
    /// The enrollments passed in, in order; `None` when the call passes none.
    pub enrollments: Option<&'a [i64]>,
    pub excludes: &'a [String],
}

fn has(list: &[String], name: &str) -> bool {
    list.iter().any(|s| s == name)
}

/// The context passed to user_json for a group or an account roster.
/// The parent course, when present, stays in UserArgs for SIS rights.
#[derive(Clone, Copy)]
pub enum RosterContext {
    Group { id: i64, account: i64 },
    Account(i64),
}

impl View<'_> {
    pub fn user(&self, id: i64) -> &User {
        self.rows.users.get(&id).unwrap_or_else(|| panic!("user {id} not loaded"))
    }

    /// `user_json(user, @current_user, session, includes, context, enrollments, excludes)`.
    pub fn user_json(&self, a: &UserArgs) -> Json {
        self.user_json_for_roster(a, None)
    }

    /// [`View::user_json`] with no includes, context or enrollments: every
    /// unported case needs one of those, so it always answers.
    pub fn user_json_plain(&self, user: i64) -> Map<String, Value> {
        let args = UserArgs { user, includes: &[], course: None, enrollments: None, excludes: &[] };
        match self.user_json(&args) {
            Ok(json) => json,
            Err(error) => unreachable!("user_json with no includes: {error:?}"),
        }
    }

    pub fn user_json_for_roster(&self, a: &UserArgs, roster: Option<RosterContext>) -> Json {
        let can = |right: &str| match roster {
            Some(RosterContext::Group { id, .. }) => self.p.grants(&self.p.facts.group_facts.groups[&id], self.me(), right),
            Some(RosterContext::Account(id)) => self.account_can(id, right),
            None => a.course.is_some_and(|id| self.course_can(id, right)),
        };
        if let Some((_, why)) = EXTRA_INCLUDES.iter().find(|(i, _)| has(a.includes, i)) {
            return Err(ProjectionError::Missing(why));
        }
        let u = self.user(a.user);
        let mut json = Map::new();
        json.insert("id".into(), u.id.into());
        json.insert("name".into(), opt(u.name.clone()));
        json.insert("created_at".into(), time(Some(u.created_at)));
        json.insert("sortable_name".into(), sortable_name(u).into());
        json.insert("short_name".into(), opt(u.short_name.clone().or_else(|| u.name.clone())));

        let not_pseudonym = !has(a.excludes, "pseudonym");
        let admin = match roster {
            Some(RosterContext::Group { account, .. }) => self.viewer.is_some_and(|me| {
                ["manage_students", "read_sis", "view_user_logins"].into_iter().any(can)
                    || self.p.facts.account_users.iter().any(|au| {
                        au.active && au.user == UserId(me) && au.account == AccountId(account)
                    })
                    || self.account_can(self.root_of(account), "manage_sis")
            }),
            Some(RosterContext::Account(id)) => self.user_json_is_admin_account(id),
            None => self.user_json_is_admin(a.course),
        };
        let mut sis_pseudonym = None;
        if has(a.includes, "sis_user_id") || (not_pseudonym && admin) {
            // A group uses its parent for read_sis, but the domain root for SisPseudonym.
            let p = self.implicit_sis(u.id, if roster.is_some() { None } else { a.course });
            sis_pseudonym = p.filter(|p| p.sis_user_id.is_some());
            let read_sis = match (a.course, roster) {
                (None, Some(RosterContext::Group { account, .. } | RosterContext::Account(account))) => {
                    self.account_can(account, "read_sis") || self.account_can(self.domain_root, "manage_sis")
                }
                _ => self.can_read_sis_data(a.course),
            };
            if read_sis {
                json.insert("sis_user_id".into(), opt(p.and_then(|p| p.sis_user_id.clone())));
                json.insert("integration_id".into(), opt(p.and_then(|p| p.integration_id.clone())));
            }
            if not_pseudonym && admin {
                if self.account_can(self.domain_root, "manage_sis") {
                    json.insert("sis_import_id".into(), opt(p.and_then(|p| p.sis_batch_id)));
                }
                if let Some(p) = p.filter(|_| can("view_user_logins")) {
                    json.insert("login_id".into(), p.unique_id.clone().into());
                }
            }
        }
        if let Some(pronouns) = self.pronouns(u) {
            json.insert("pronouns".into(), pronouns.into());
        }
        if u.workflow_state == "deleted" {
            if let Some(m) = u.merged_into_user_id {
                json.insert("merged_into_user_id".into(), m.into());
            }
        }
        if self.avatars_on(self.user_account(u)) && has(a.includes, "avatar_url") {
            json.insert("avatar_url".into(), opt(self.avatar_url(u)?));
        }
        if has(a.includes, "last_name") || has(a.includes, "first_name") {
            let (given, surname, _) = name_parts(Some(&sortable_name(u)), true);
            if has(a.includes, "last_name") {
                json.insert("last_name".into(), surname.unwrap_or_default().into());
            }
            if has(a.includes, "first_name") {
                json.insert("first_name".into(), given.unwrap_or_default().into());
            }
        }
        if let Some(ids) = a.enrollments {
            if has(a.includes, "current_grading_period_scores") && !self.rows.current_period_scores_loaded {
                return Err(ProjectionError::Missing("grading periods"));
            }
            let opts = crate::enrollment::Opts {
                user: u.id,
                sis_pseudonym,
                current_period_scores: has(a.includes, "current_grading_period_scores"),
            };
            let list = ids
                .iter()
                .map(|id| self.enrollment_json(*id, a.includes, a.excludes, &opts, a.course).map(Value::Object))
                .collect::<Result<Vec<_>, _>>()?;
            json.insert("enrollments".into(), list.into());
        }
        let personal = !has(a.excludes, "personal_info");
        if has(a.includes, "email") && personal {
            if a.course.is_none() && roster.is_none() {
                return Err(ProjectionError::Missing("user_json email without a context"));
            }
            if can("read_email_addresses") {
                json.insert("email".into(), opt(self.rows.emails.get(&u.id).cloned()));
            }
        }
        let root = &self.account(self.domain_root).settings;
        if personal && root.truthy("enable_profiles") {
            let profile = self.rows.profiles.get(&u.id);
            let field = |f: fn(&canvas_db::serializer_rows::Profile) -> &Option<String>| {
                opt(profile.and_then(|p| f(p).clone()))
            };
            if has(a.includes, "bio") {
                json.insert("bio".into(), field(|p| &p.bio));
            }
            if has(a.includes, "title") {
                json.insert("title".into(), field(|p| &p.title));
            }
            if has(a.includes, "pronunciation") && root.truthy("enable_name_pronunciation") {
                json.insert("pronunciation".into(), field(|p| &p.pronunciation));
            }
        }
        if has(a.includes, "locale") {
            json.insert("locale".into(), opt(u.locale.clone()));
        }
        if has(a.includes, "terms_of_use") {
            let prefs = Settings::parse(u.preferences.as_deref());
            json.insert("terms_of_use".into(), prefs.truthy("accepted_terms").into());
        }
        if has(a.includes, "custom_links") {
            let links = match &self.rows.roster_custom_links {
                Some((placements, students)) if a.course.is_some() && students.contains(&u.id) => placements
                    .iter()
                    .map(|p| {
                        let url = p["base_url"].as_str().unwrap_or_default();
                        json!({
                            "text": p["title"],
                            "url": format!("{url}&student_id={}", u.id),
                            "icon_class": if p["canvas_icon_class"].is_null() { json!("icon-lti") } else { p["canvas_icon_class"].clone() },
                            "tool_id": p.get("tool_id").cloned().unwrap_or(Value::Null),
                        })
                    })
                    .collect(),
                Some(_) => vec![],
                None if self.rows.admin_analytics_tool => {
                    return Err(ProjectionError::Missing("roster custom links from an admin analytics tool"));
                }
                None => vec![],
            };
            json.insert("custom_links".into(), Value::Array(links));
        }
        Ok(json)
    }

    /// `user_json(user, @current_user, session, includes, account, nil, excludes)`
    /// for an Account context (e.g. `@domain_root_account` in audit compound JSON).
    pub fn user_json_in_account(
        &self,
        user: i64,
        account: i64,
        includes: &[String],
        excludes: &[String],
    ) -> Json {
        let uuid = has(includes, "uuid");
        if let Some((_, why)) = EXTRA_INCLUDES.iter().filter(|(i, _)| *i != "uuid").find(|(i, _)| has(includes, i)) {
            return Err(ProjectionError::Missing(why));
        }
        if includes.iter().any(|i| i != "uuid") {
            return Err(ProjectionError::Missing("user_json_in_account with includes"));
        }
        let mut json = self.user_json_in_account_bare(user, account, excludes);
        let u = self.user(user);
        if uuid {
            // `UserPastLtiId.uuid_for_user_in_context(user, account)`
            if u.has_past_lti_ids {
                return Err(ProjectionError::Missing("user_json past_uuid"));
            }
            json.insert("uuid".into(), opt(u.uuid.clone()));
            let root = self.rows.accounts.get(&self.domain_root).map(|a| a.row.uuid.clone());
            let Some(root_uuid) = root else {
                return Err(ProjectionError::Missing("user_json account_uuid"));
            };
            json.insert("account_uuid".into(), opt(root_uuid));
        }
        Ok(json)
    }

    /// [`View::user_json_in_account`] with no includes.
    pub fn user_json_in_account_bare(&self, user: i64, account: i64, excludes: &[String]) -> Map<String, Value> {
        let u = self.user(user);
        let mut json = Map::new();
        json.insert("id".into(), u.id.into());
        json.insert("name".into(), opt(u.name.clone()));
        json.insert("created_at".into(), time(Some(u.created_at)));
        json.insert("sortable_name".into(), sortable_name(u).into());
        json.insert("short_name".into(), opt(u.short_name.clone().or_else(|| u.name.clone())));

        let not_pseudonym = !has(excludes, "pseudonym");
        let admin = self.user_json_is_admin_account(account);
        if not_pseudonym && admin {
            let p = self.implicit_sis(u.id, None);
            if self.account_can(account, "read_sis") || self.account_can(self.domain_root, "manage_sis") {
                json.insert("sis_user_id".into(), opt(p.and_then(|p| p.sis_user_id.clone())));
                json.insert("integration_id".into(), opt(p.and_then(|p| p.integration_id.clone())));
            }
            if self.account_can(self.domain_root, "manage_sis") {
                json.insert("sis_import_id".into(), opt(p.and_then(|p| p.sis_batch_id)));
            }
            if let Some(p) = p.filter(|_| self.account_can(account, "view_user_logins")) {
                json.insert("login_id".into(), p.unique_id.clone().into());
            }
        }
        if let Some(pronouns) = self.pronouns(u) {
            json.insert("pronouns".into(), pronouns.into());
        }
        if u.workflow_state == "deleted" {
            if let Some(m) = u.merged_into_user_id {
                json.insert("merged_into_user_id".into(), m.into());
            }
        }
        json
    }

    /// `user_json_is_admin?(account, current_user)`.
    pub fn user_json_is_admin_account(&self, account: i64) -> bool {
        let Some(me) = self.viewer else {
            return false;
        };
        ["manage_students", "read_sis", "view_user_logins"]
            .iter()
            .any(|r| self.account_can(account, r))
            || self.p.facts.account_users.iter().any(|au| {
                au.active && au.user == UserId(me) && au.account == AccountId(account)
            })
            || self.account_can(self.root_of(account), "manage_sis")
    }

    /// `user_display_json(user, parent_context, includes)`.
    pub fn user_display_json(&self, user: i64, course: Option<i64>, includes: &[String]) -> Json {
        let u = self.user(user);
        let uid_param = canvas_core::id::GlobalId(u.id).to_param();
        let html_url = match course {
            Some(c) => format!("/courses/{}/users/{uid_param}", canvas_core::id::GlobalId(c).to_param()),
            // `ApplicationController#user_url`: your own is your profile
            None if self.viewer == Some(u.id) => format!("/about/{uid_param}"),
            None => format!("/users/{uid_param}"),
        };
        let mut json = Map::new();
        json.insert("id".into(), u.id.into());
        json.insert("anonymous_id".into(), base36(u.id).into());
        json.insert("display_name".into(), opt(u.short_name.clone().or_else(|| u.name.clone())));
        json.insert("avatar_image_url".into(), opt(self.avatar_url(u)?));
        json.insert("html_url".into(), self.url(&html_url));
        json.insert("pronouns".into(), opt(self.pronouns(u)));
        if has(includes, "avatar_is_fallback") && self.avatars_on(self.domain_root) {
            json.insert("avatar_is_fallback".into(), u.avatar_image_url.is_none().into());
        }
        let prefs = Settings::parse(u.preferences.as_deref());
        if prefs.truthy("fake_student") {
            if !self.rows.fake_students_loaded {
                return Err(ProjectionError::Missing("user_display_json fake_student"));
            }
            if self.rows.fake_students.contains(&u.id) {
                json.insert("fake_student".into(), true.into());
            }
        }
        if has(includes, "email") {
            if let Some(email) = self.rows.emails.get(&u.id).filter(|e| !e.is_empty()) {
                json.insert("email".into(), email.clone().into());
            }
        }
        Ok(json)
    }

    /// `user_json_is_admin?(context, current_user)` for a course context.
    fn user_json_is_admin(&self, course: Option<i64>) -> bool {
        let (Some(course), Some(me)) = (course, self.viewer) else {
            return false;
        };
        let c = self.course(course);
        ["manage_students", "read_sis", "view_user_logins"].iter().any(|r| self.course_can(course, r))
            || self.p.facts.account_users.iter().any(|au| {
                au.active && au.user == UserId(me) && au.account == AccountId(c.row.account_id)
            })
            || self.account_can(self.root_of(c.row.account_id), "manage_sis")
    }

    fn root_of(&self, account: i64) -> i64 {
        *self.chain(account).last().unwrap()
    }

    /// `user_can_read_sis_data?(@current_user, context)`.
    pub(crate) fn can_read_sis_data(&self, course: Option<i64>) -> bool {
        let reads = match course {
            Some(c) => self.course_can(c, "read_sis"),
            None => self.account_can(self.domain_root, "read_sis"),
        };
        reads || self.account_can(self.domain_root, "manage_sis")
    }

    /// `User#account`: the first live login's account, else `Account.default`.
    fn user_account(&self, u: &User) -> i64 {
        self.rows
            .pseudonyms
            .get(&u.id)
            .and_then(|l| l.iter().find(|p| p.workflow_state != "deleted"))
            .map_or(self.p.facts.default_account.0, |p| p.account_id)
    }

    fn avatars_on(&self, account: i64) -> bool {
        service_enabled(self.account(account).row.allowed_services.as_deref(), "avatars")
    }

    /// `User#pronouns` with the domain root account as the current one.
    fn pronouns(&self, u: &User) -> Option<String> {
        if !self.account(self.domain_root).settings.truthy("can_add_pronouns") {
            return None;
        }
        let p = u.pronouns.as_deref()?;
        Some(
            match p {
                "she_her" => "She/Her",
                "he_him" => "He/Him",
                "they_them" => "They/Them",
                other => other,
            }
            .to_string(),
        )
    }

    /// `AvatarHelper.avatar_url_for_user(user, request, root_account: @domain_root_account)`.
    pub fn avatar_url(&self, u: &User) -> Result<Option<String>, ProjectionError> {
        let fallback = format!("{}/images/messages/avatar-50.png", self.origin);
        if !self.avatars_on(self.domain_root) {
            return Ok(Some(fallback));
        }
        let setting = self.account(self.domain_root).settings.str("avatars").unwrap_or("enabled").to_string();
        if setting == "disabled" {
            return Ok(Some(fallback));
        }
        let source = u.avatar_image_source.as_deref();
        let mut url = None;
        let approved = u.avatar_state.as_deref() == Some("approved");
        if setting == "enabled" || (setting == "enabled_pending" && approved) || setting == "sis_only" {
            if let Some(image) = &u.avatar_image_url {
                url = Some(
                    if matches!(source, Some("attachment" | "external"))
                        && self.file_association_access(u.id)
                    {
                        // `rescue URI::InvalidURIError` keeps the URL
                        crate::avatar::avatar_location(u.id, image).unwrap_or_else(|| image.clone())
                    } else {
                        image.clone()
                    },
                );
            }
        }
        if url.is_none() && setting == "enabled" && source == Some("gravatar") {
            let email = self.rows.emails.get(&u.id).map(String::as_str);
            url = Some(crate::avatar::gravatar_url(email, 50, Some(&fallback), self.origin));
        }
        let url = url.unwrap_or(fallback);
        if let Some(rest) = url.strip_prefix("http://").or_else(|| url.strip_prefix("https://")) {
            // `%r{\Ahttps?://([^/]+)(/images/thumbnails/.+)}`, kept relative when
            // `Account.find_by_domain(host)` (the default host's `Account.default`)
            // is the domain root.
            if let Some((host, path)) = rest.split_once('/') {
                let tail = path.strip_prefix("images/thumbnails/").and_then(|t| t.split('\n').next());
                if let Some(tail) = tail.filter(|t| !t.is_empty()) {
                    let Some(default_host) = self.rows.default_host.as_deref() else {
                        return Err(ProjectionError::Missing("avatar thumbnail on another domain"));
                    };
                    if host == default_host && self.p.facts.default_account.0 == self.domain_root {
                        return Ok(Some(format!("{}/images/thumbnails/{tail}", self.origin)));
                    }
                }
            }
            return Ok(Some(url));
        }
        Ok(Some(if url.is_empty() { url } else { format!("{}{url}", self.origin) }))
    }

    /// `associated_root_accounts.any? { feature_enabled?(:file_association_access) }`.
    fn file_association_access(&self, user: i64) -> bool {
        self.p.facts.user_accounts.iter().any(|(u, a, _)| {
            *u == UserId(user) && self.p.is_root(*a) && self.p.feature_enabled(*a, "file_association_access")
        })
    }
}

fn base36(mut n: i64) -> String {
    let digits = b"0123456789abcdefghijklmnopqrstuvwxyz";
    let mut out = Vec::new();
    loop {
        out.push(digits[(n % 36) as usize]);
        n /= 36;
        if n == 0 {
            break;
        }
    }
    out.reverse();
    String::from_utf8(out).unwrap()
}

/// `User#sortable_name`: the column, else `User.last_name_first(name)`.
pub fn sortable_name(u: &User) -> String {
    if let Some(s) = &u.sortable_name {
        return s.clone();
    }
    last_name_first(u.name.as_deref(), None, false)
}

/// `User::SUFFIXES`, matched against a whole word.
fn is_suffix(s: &str) -> bool {
    matches!(
        &s.to_lowercase()[..],
        "sr" | "sr." | "snr" | "snr." | "jr" | "jr." | "jnr" | "jnr." | "senior" | "junior" | "ii" | "iii"
            | "iv" | "v" | "vi" | "esq" | "esq." | "esquire"
    )
}

const WS: &[char] = &[' ', '\t', '\n', '\r', '\x0c', '\x0b'];

/// `User.name_parts(name, likely_already_surname_first:)`: given, surname, suffix.
pub fn name_parts(name: Option<&str>, likely_surname_first: bool) -> (Option<String>, Option<String>, Option<String>) {
    name_parts_with_prior(name, None, likely_surname_first)
}

/// `User.last_name_first(name, name_was, likely_already_surname_first:)`:
/// the sortable name, steered by the surname of the prior sortable name.
pub fn last_name_first(name: Option<&str>, name_was: Option<&str>, likely_surname_first: bool) -> String {
    let prior = name_parts(name_was, likely_surname_first).1;
    let (given, surname, suffix) = name_parts_with_prior(name, prior.as_deref(), false);
    let given = [given, suffix].into_iter().flatten().collect::<Vec<_>>().join(" ");
    match surname {
        Some(s) => format!("{s}, {given}").trim_matches(WS).to_string(),
        None => given,
    }
}

/// `User.name_parts(name, prior_surname:, likely_already_surname_first:)`.
pub fn name_parts_with_prior(
    name: Option<&str>,
    prior_surname: Option<&str>,
    likely_surname_first: bool,
) -> (Option<String>, Option<String>, Option<String>) {
    let Some(name) = name else { return (None, None, None) };
    let stripped = name.trim_matches(|c| WS.contains(&c) || c == '\0');
    // `split(/\s*,\s*/, 3)`
    let mut parts: Vec<String> = Vec::new();
    if !stripped.is_empty() {
        let raw: Vec<&str> = stripped.splitn(3, ',').collect();
        for (i, p) in raw.iter().enumerate() {
            let mut p: &str = p;
            if i > 0 {
                p = p.trim_start_matches(WS);
            }
            if i + 1 < raw.len() {
                p = p.trim_end_matches(WS);
            }
            parts.push(p.to_string());
        }
    }
    let mut it = parts.into_iter();
    let (mut surname, mut given, mut suffix) = (it.next(), it.next(), it.next());
    if let Some(s) = suffix.clone().filter(|s| !is_suffix(s)) {
        given = Some(format!("{} {s}", given.unwrap_or_default()));
        suffix = None;
    }
    match &given {
        Some(g) => {
            if !likely_surname_first
                && suffix.is_none()
                && surname.as_deref().is_some_and(|s| s.contains(WS))
                && is_suffix(g)
            {
                suffix = given.take();
                given = surname.take();
            }
        }
        None => {
            given = Some(stripped.to_string());
            surname = None;
        }
    }
    let mut given_parts: Vec<String> =
        given.unwrap_or_default().split(WS).filter(|s| !s.is_empty()).map(str::to_string).collect();
    if suffix.is_none() && given_parts.len() > 1 && given_parts.last().is_some_and(|l| is_suffix(l)) {
        suffix = given_parts.pop();
    }
    // the prior surname's words, when the name ends with them
    let prior: Vec<&str> = prior_surname.map(|p| p.split(WS).filter(|w| !w.is_empty()).collect()).unwrap_or_default();
    if surname.is_none()
        && !prior.is_empty()
        && given_parts.len() >= prior.len()
        && given_parts[given_parts.len() - prior.len()..].iter().zip(&prior).all(|(a, b)| a == b)
    {
        surname = Some(given_parts.split_off(given_parts.len() - prior.len()).join(" "));
    }
    if surname.is_none() && given_parts.len() > 1 {
        surname = given_parts.pop();
    }
    let given = (!given_parts.is_empty()).then(|| given_parts.join(" "));
    (given, surname, suffix)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parts(n: &str, first: bool) -> (Option<String>, Option<String>, Option<String>) {
        name_parts(Some(n), first)
    }

    #[test]
    fn last_name_first_keeps_a_multi_word_prior_surname() {
        assert_eq!(last_name_first(Some("Ana Van Dyke"), Some("Van Dyke, Ann"), true), "Van Dyke, Ana");
        assert_eq!(last_name_first(Some("Ana Smith"), Some("Van Dyke, Ann"), true), "Smith, Ana");
        assert_eq!(last_name_first(Some("Dyke"), Some("Dyke, Ann"), true), "Dyke,");
        assert_eq!(last_name_first(Some("John Doe Jr"), None, true), "Doe, John Jr");
    }

    #[test]
    fn splits_names_like_rails() {
        let s = |x: &str| Some(x.to_string());
        // `User.name_parts` in a Rails console
        assert_eq!(parts("Doe, John", true), (s("John"), s("Doe"), None));
        assert_eq!(parts("Ho, Chi, Min", true), (s("Chi Min"), s("Ho"), None));
        assert_eq!(parts("John Doe Sr.", false), (s("John"), s("Doe"), s("Sr.")));
        assert_eq!(parts("Madonna", false), (s("Madonna"), None, None));
        assert_eq!(parts("Smith, Jr., Bob", true), (s("Jr. Bob"), s("Smith"), None));
        assert_eq!(parts("John Doe, Sr.", false), (s("John"), s("Doe"), s("Sr.")));
        assert_eq!(base36(31483), "oaj");
    }
}
