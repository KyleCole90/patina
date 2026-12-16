//! `Api::V1::Account#account_json`.

use canvas_db::serializer_course_rows as cdb;
use canvas_policy::ids::AccountId;
use serde_json::{Map, Value};

use crate::course::tz_name;
use crate::{Json, ProjectionError, View, opt};

/// `Account.time_zone_attribute_defaults[:default_time_zone]`: "America/Denver",
/// or "UTC" under the Rails test harness (`rails_test_mode.rb`).
static UTC_DEFAULT_TIME_ZONE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Test mode: a root account without a time zone defaults to UTC, as the
/// Rails test harness sets it. Call once at startup.
pub fn use_utc_default_time_zone() {
    UTC_DEFAULT_TIME_ZONE.store(true, std::sync::atomic::Ordering::Relaxed);
}

/// Whether [`use_utc_default_time_zone`] was called.
pub fn utc_default_time_zone() -> bool {
    UTC_DEFAULT_TIME_ZONE.load(std::sync::atomic::Ordering::Relaxed)
}

/// The includes `account_json` reads that the port doesn't build.
const EXTRA_INCLUDES: &[(&str, &str)] = &[
    ("registration_settings", "account_json registration_settings"),
    ("services", "account_json services"),
    ("global_id", "account_json global_id"),
];

const MB: i64 = 1_000_000;

fn has(list: &[String], name: &str) -> bool {
    list.iter().any(|s| s == name)
}

impl View<'_> {
    pub(crate) fn account_row(&self, id: i64) -> &cdb::Account {
        self.rows
            .account_details
            .get(&id)
            .unwrap_or_else(|| panic!("account {id} details not loaded"))
    }

    /// `Account#default_time_zone`: its own, a root's default, or its root's.
    pub(crate) fn default_time_zone(&self, id: i64) -> Result<String, ProjectionError> {
        let a = self.account_row(id);
        match (&a.default_time_zone, a.root_account_id) {
            (Some(z), _) => Ok(z.clone()),
            (None, 0) if UTC_DEFAULT_TIME_ZONE.load(std::sync::atomic::Ordering::Relaxed) => Ok("UTC".into()),
            (None, 0) => Ok("America/Denver".into()),
            (None, root) => self.default_time_zone(root),
        }
    }

    /// An inherited quota: the first account up the chain that sets it,
    /// else `root` at the root.
    fn quota(&self, id: i64, column: fn(&cdb::Account) -> Option<i64>, root: i64) -> i64 {
        for a in self.chain(id) {
            let a = self.account_row(a);
            if let Some(q) = column(a) {
                return q;
            }
            if a.root_account_id == 0 {
                return root;
            }
        }
        root
    }

    /// `account_json(account, @current_user, session, includes, read_only:)`.
    pub fn account_json(&self, id: i64, includes: &[String], read_only: bool) -> Json {
        let a = self.account_row(id);
        let parent = self.account(id).row.parent_account_id;
        let root = a.root_account_id == 0;
        let mut json = Map::new();
        json.insert("id".into(), id.into());
        json.insert("name".into(), opt(a.name.clone()));
        json.insert("parent_account_id".into(), opt(parent));
        json.insert(
            "root_account_id".into(),
            if root { Value::Null } else { a.root_account_id.into() },
        );
        json.insert("workflow_state".into(), a.workflow_state.clone().into());
        json.insert("uuid".into(), opt(a.uuid.clone()));
        let zone = self.default_time_zone(id)?;
        if read_only {
            json.insert("default_time_zone".into(), tz_name(&zone).into());
            return Ok(json);
        }
        if let Some((_, why)) = EXTRA_INCLUDES.iter().find(|(i, _)| has(includes, i)) {
            return Err(ProjectionError::Missing(why));
        }
        json.insert(
            "default_storage_quota_mb".into(),
            (self.quota(id, |a| a.default_storage_quota, 500 * MB) / MB).into(),
        );
        json.insert(
            "default_user_storage_quota_mb".into(),
            (a.default_user_storage_quota.unwrap_or(50 * MB) / MB).into(),
        );
        json.insert(
            "default_group_storage_quota_mb".into(),
            (self.quota(id, |a| a.default_group_storage_quota, 50 * MB) / MB).into(),
        );
        json.insert("default_time_zone".into(), tz_name(&zone).into());
        if !root {
            let r = a.root_account_id;
            let read = self.account_can(r, "read_sis") || self.account_can(r, "manage_sis");
            if read {
                json.insert("sis_account_id".into(), opt(self.account(id).row.sis_source_id.clone()));
            }
            if self.account_can(r, "manage_sis") {
                json.insert("sis_import_id".into(), opt(a.sis_batch_id));
            }
            if read {
                json.insert("integration_id".into(), opt(a.integration_id.clone()));
            }
        }
        if has(includes, "lti_guid") {
            json.insert("lti_guid".into(), opt(a.lti_guid.clone()));
        }
        if has(includes, "site_admin") && AccountId(id) == self.p.facts.site_admin {
            json.insert("site_admin".into(), true.into());
        }
        json.insert("course_template_id".into(), opt(a.course_template_id));
        if has(includes, "course_count") {
            json.insert("course_count".into(), a.course_count.into());
        }
        if has(includes, "sub_account_count") {
            json.insert("sub_account_count".into(), a.sub_account_count.into());
        }
        if has(includes, "horizon_account") {
            let on = self.p.inherited_setting(AccountId(id), "horizon_account", false).0;
            json.insert("horizon_account".into(), on.into());
        }
        Ok(json)
    }
}
