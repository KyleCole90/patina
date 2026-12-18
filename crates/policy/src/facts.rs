//! The rows policy evaluation reads, loaded once per request (`load.rs`).
//! Plain data: evaluation never queries, so it is pure over a `Facts`.

use std::collections::HashMap;

use chrono::NaiveDateTime;
use yaml_rust2::{Yaml, YamlLoader};

use crate::ids::{AccountId, CourseId, RoleId, UserId};
use crate::registry::BaseRole;

#[derive(Clone, Debug, Default)]
pub struct Facts {
    pub site_admin: AccountId,
    /// `Account.default`, the account `User#account` falls back to.
    pub default_account: AccountId,
    pub accounts: HashMap<AccountId, Account>,
    pub roles: HashMap<RoleId, Role>,
    /// Keyed by `(account, role, permission)`; one row per key (unique index).
    pub overrides: HashMap<(AccountId, RoleId, String), RoleOverride>,
    pub account_users: Vec<AccountUser>,
    pub courses: HashMap<CourseId, Course>,
    pub terms: HashMap<i64, Term>,
    pub enrollments: Vec<Enrollment>,
    pub users: HashMap<UserId, User>,
    /// Every login, deleted ones included, in `position` order.
    pub pseudonyms: Vec<Pseudonym>,
    /// `User#associated_accounts`: `user_account_associations` on the
    /// user's home shard, ordered by depth per user.
    pub user_accounts: Vec<(UserId, AccountId, i32)>,
    /// `associated_accounts.shard(user.associated_shards)`: the rows on the
    /// login (default) shard, the only associated shard in OSS.
    pub default_shard_user_accounts: Vec<(UserId, AccountId)>,
    /// `course_account_associations` without crosslisted sections.
    pub course_accounts: Vec<(CourseId, AccountId)>,
    /// Active `user_observation_links` as `(observer, student)`.
    pub observation_links: Vec<(UserId, UserId)>,
    /// `Setting.get("allowed_custom_site_admin_roles")`, split on commas.
    pub custom_site_admin_roles: Vec<String>,
    /// Plugins with an enabled `plugin_settings` row.
    pub enabled_plugins: Vec<String>,
    pub coursework: crate::coursework_facts::CourseworkFacts,
    pub group_facts: crate::enrollment_facts::GroupFacts,
    pub files: crate::files_facts::FilesFacts,
    pub outcomes_rubrics: crate::outcomes_rubrics_facts::OutcomesRubricsFacts,
    pub wiki: crate::wiki_page::WikiFacts,
    pub modules: crate::modules_facts::ModulesFacts,
}

#[derive(Clone, Debug)]
pub struct Account {
    pub id: AccountId,
    pub parent: Option<AccountId>,
    /// `None` for a root account.
    pub root: Option<AccountId>,
    pub active: bool,
    pub calendar_visible: bool,
    pub settings: Settings,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RoleState {
    BuiltIn,
    Active,
    Inactive,
    Deleted,
}

#[derive(Clone, Debug)]
pub struct Role {
    pub id: RoleId,
    pub name: String,
    pub base: BaseRole,
    pub account: Option<AccountId>,
    pub state: RoleState,
}

impl Role {
    /// `Role#belongs_to_account?`
    pub fn belongs_to_account(&self) -> bool {
        !matches!(self.state, RoleState::BuiltIn | RoleState::Deleted)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RoleOverride {
    pub enabled: bool,
    pub locked: bool,
    pub applies_to_self: bool,
    pub applies_to_descendants: bool,
}

#[derive(Clone, Copy, Debug)]
pub struct AccountUser {
    pub account: AccountId,
    pub user: UserId,
    pub role: RoleId,
    pub active: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CourseState {
    Created,
    Claimed,
    Available,
    Completed,
    Deleted,
}

#[derive(Clone, Debug)]
pub struct Course {
    pub id: CourseId,
    pub account: AccountId,
    pub root_account: AccountId,
    pub state: CourseState,
    pub term: Option<i64>,
    pub conclude_at: Option<NaiveDateTime>,
    pub restrict_to_dates: bool,
    pub is_public: bool,
    pub template: bool,
    pub has_sis_source_id: bool,
    pub settings: Settings,
}

#[derive(Clone, Copy, Debug)]
pub struct Term {
    pub end_at: Option<NaiveDateTime>,
}

/// `Enrollment#type`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EnrollmentType {
    Student,
    Teacher,
    Ta,
    Designer,
    Observer,
    StudentView,
}

impl EnrollmentType {
    pub fn parse(s: &str) -> Option<EnrollmentType> {
        Some(match s {
            "StudentEnrollment" => EnrollmentType::Student,
            "TeacherEnrollment" => EnrollmentType::Teacher,
            "TaEnrollment" => EnrollmentType::Ta,
            "DesignerEnrollment" => EnrollmentType::Designer,
            "ObserverEnrollment" => EnrollmentType::Observer,
            "StudentViewEnrollment" => EnrollmentType::StudentView,
            _ => return None,
        })
    }

    /// `of_admin_type`: Teacher, TA, Designer.
    pub fn admin(self) -> bool {
        matches!(
            self,
            EnrollmentType::Teacher | EnrollmentType::Ta | EnrollmentType::Designer
        )
    }

    /// `of_content_admins`: Teacher, Designer.
    pub fn content_admin(self) -> bool {
        matches!(self, EnrollmentType::Teacher | EnrollmentType::Designer)
    }

    /// `of_instructor_type`: Teacher, TA.
    pub fn instructor(self) -> bool {
        matches!(self, EnrollmentType::Teacher | EnrollmentType::Ta)
    }

    /// The base role an `applies_to_concluded` role list names this type by.
    pub fn base_role(self) -> Option<BaseRole> {
        Some(match self {
            EnrollmentType::Student => BaseRole::StudentEnrollment,
            EnrollmentType::Teacher => BaseRole::TeacherEnrollment,
            EnrollmentType::Ta => BaseRole::TaEnrollment,
            EnrollmentType::Designer => BaseRole::DesignerEnrollment,
            EnrollmentType::Observer => BaseRole::ObserverEnrollment,
            EnrollmentType::StudentView => return None,
        })
    }
}

/// `enrollment_states.state`: the date-adjusted state Rails stores. The
/// `*_by_date` scopes read it as stored, so evaluation does too.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DateState {
    Active,
    Invited,
    PendingInvited,
    PendingActive,
    Completed,
    Inactive,
    CreationPending,
    Rejected,
    Deleted,
    /// No `enrollment_states` row; every `*_by_date` scope excludes it.
    Missing,
}

impl DateState {
    pub fn parse(s: &str) -> Option<DateState> {
        Some(match s {
            "active" => DateState::Active,
            "invited" => DateState::Invited,
            "pending_invited" => DateState::PendingInvited,
            "pending_active" => DateState::PendingActive,
            "completed" => DateState::Completed,
            "inactive" => DateState::Inactive,
            "creation_pending" => DateState::CreationPending,
            "rejected" => DateState::Rejected,
            "deleted" => DateState::Deleted,
            _ => return None,
        })
    }
}

#[derive(Clone, Debug)]
pub struct Enrollment {
    pub user: UserId,
    pub course: CourseId,
    pub kind: EnrollmentType,
    pub role: RoleId,
    /// `enrollments.workflow_state`.
    pub workflow_state: String,
    pub date_state: DateState,
    pub restricted_access: bool,
    pub associated_user: Option<UserId>,
    pub root_account: AccountId,
}

impl Enrollment {
    fn by_date(&self, states: &[DateState]) -> bool {
        !self.restricted_access && states.contains(&self.date_state)
    }
    /// `active_by_date` (ignores restricted access, as Rails does).
    pub fn active_by_date(&self) -> bool {
        self.date_state == DateState::Active
    }
    pub fn completed_by_date(&self) -> bool {
        self.by_date(&[DateState::Completed])
    }
    pub fn active_or_pending_by_date(&self) -> bool {
        use DateState::*;
        self.by_date(&[Active, Invited, PendingInvited, PendingActive])
    }
    pub fn not_inactive_by_date(&self) -> bool {
        use DateState::*;
        self.by_date(&[Active, Invited, Completed, PendingInvited, PendingActive])
    }
    pub fn deleted(&self) -> bool {
        self.workflow_state == "deleted"
    }
}

#[derive(Clone, Debug)]
pub struct User {
    pub id: UserId,
    pub deleted: bool,
    /// `preferences[:fake_student]`; `fake_student?` also needs a
    /// StudentViewEnrollment.
    pub fake_student_pref: bool,
    /// `User#active_merged_into_user` (loaded into the facts too).
    pub active_merged_into: Option<UserId>,
}

#[derive(Clone, Debug)]
pub struct Pseudonym {
    pub id: i64,
    pub user: UserId,
    pub account: AccountId,
    pub active: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mfa {
    Disabled,
    Optional,
    RequiredForAdmins,
    Required,
}

/// A Ruby `serialize :settings` hash (Psych YAML with symbol keys).
#[derive(Clone, Debug, Default)]
pub struct Settings(Option<Yaml>);

impl Settings {
    pub fn parse(text: Option<&str>) -> Settings {
        let doc = text
            .and_then(|t| YamlLoader::load_from_str(t).ok())
            .and_then(|mut d| d.pop());
        Settings(doc.filter(|d| d.as_hash().is_some()))
    }

    pub fn get(&self, key: &str) -> Option<&Yaml> {
        let hash = self.0.as_ref()?.as_hash()?;
        hash.get(&Yaml::String(format!(":{key}")))
            .or_else(|| hash.get(&Yaml::String(key.to_string())))
            .filter(|v| !v.is_null())
    }

    /// The hash's keys, without a symbol key's leading `:`.
    pub fn keys(&self) -> Vec<String> {
        let Some(hash) = self.0.as_ref().and_then(Yaml::as_hash) else {
            return vec![];
        };
        hash.keys()
            .filter_map(|k| k.as_str())
            .map(|k| k.trim_start_matches(':').to_string())
            .collect()
    }

    /// A string value.
    pub fn str(&self, key: &str) -> Option<&str> {
        self.get(key)?.as_str()
    }

    /// Ruby truthiness of `settings[key]`.
    pub fn truthy(&self, key: &str) -> bool {
        !matches!(self.get(key), None | Some(Yaml::Boolean(false)))
    }

    /// A boolean `add_setting` with `default: true`: anything but `false`.
    pub fn not_false(&self, key: &str) -> bool {
        !matches!(self.get(key), Some(Yaml::Boolean(false)))
    }

    pub fn int(&self, key: &str) -> Option<i64> {
        match self.get(key)? {
            Yaml::Integer(i) => Some(*i),
            Yaml::String(s) => s.parse().ok(),
            _ => None,
        }
    }

    /// A symbol or string value, without the leading `:`.
    pub fn word(&self, key: &str) -> Option<&str> {
        self.get(key)?.as_str().map(|s| s.trim_start_matches(':'))
    }

    /// An inheritable setting's `{ value:, locked: }` hash; a bare value
    /// counts as unlocked.
    pub fn inheritable(&self, key: &str) -> Option<(bool, bool)> {
        let v = self.get(key)?;
        let truthy =
            |y: Option<&Yaml>| !matches!(y, None | Some(Yaml::Null) | Some(Yaml::Boolean(false)));
        match v.as_hash() {
            Some(h) => Some((
                truthy(h.get(&Yaml::String(":value".into()))),
                truthy(h.get(&Yaml::String(":locked".into()))),
            )),
            None => Some((truthy(Some(v)), false)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_psych_settings() {
        let s = Settings::parse(Some(
            "---\n:users_can_edit_name: false\n:mfa_settings: :optional\n:tags:\n  :value: false\n  :locked: true\n",
        ));
        assert!(!s.not_false("users_can_edit_name"));
        assert!(s.not_false("missing"));
        assert!(!s.truthy("missing"));
        assert_eq!(s.word("mfa_settings"), Some("optional"));
        assert_eq!(s.inheritable("tags"), Some((false, true)));
        assert!(!Settings::parse(None).truthy("x"));
    }
}
