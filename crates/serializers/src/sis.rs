//! `SisPseudonym.for` (app/models/sis_pseudonym.rb) on one shard, where
//! `works_for_account?` is always true and `trust_exists?` false.

use canvas_db::serializer_rows::{Enrollment, Pseudonym};

use crate::View;

/// `SisPseudonym.collation_key` without ICU: active first, SIS ids first,
/// then the login, then position.
fn sorted<'a>(logins: impl Iterator<Item = &'a Pseudonym>) -> Vec<&'a Pseudonym> {
    let mut list: Vec<&Pseudonym> = logins.filter(|p| p.workflow_state != "deleted").collect();
    list.sort_by_key(|p| (p.sis_user_id.is_none(), p.unique_id.to_lowercase(), p.position));
    list
}

/// SisPseudonym.for(user, course) with the default exact lookup.
pub fn exact_sis(logins: &[Pseudonym], on_enrollment: Option<i64>, root: i64) -> Option<&Pseudonym> {
    let candidates = sorted(logins.iter().filter(|p| p.sis_user_id.is_some()));
    candidates.iter().copied().find(|p| Some(p.id) == on_enrollment)
        .or_else(|| candidates.into_iter().find(|p| p.account_id == root))
}

impl<'a> View<'a> {
    fn logins(&self, user: i64) -> &'a [Pseudonym] {
        self.rows.pseudonyms.get(&user).map_or(&[], Vec::as_slice)
    }

    fn live(&self, id: Option<i64>) -> Option<&'a Pseudonym> {
        self.rows.pseudonyms_by_id.get(&id?).filter(|p| p.workflow_state != "deleted")
    }

    /// `SisPseudonym.for(user, course || domain root, type: :implicit,
    /// require_sis: false, root_account: @domain_root_account)`.
    pub(crate) fn implicit_sis(&self, user: i64, course: Option<i64>) -> Option<&'a Pseudonym> {
        // find_on_enrollment_for_context, from the preloaded cache
        let on_enrollment = course
            .and_then(|_| self.live(self.rows.enrollment_sis.get(&user).copied()))
            .filter(|p| p.sis_user_id.is_some());
        on_enrollment
            .or_else(|| sorted(self.logins(user).iter()).into_iter().find(|p| p.account_id == self.domain_root))
            .or_else(|| sorted(self.logins(user).iter()).into_iter().next())
    }

    /// `SisPseudonym.for(user, enrollment, type: :trusted, root_account:
    /// @domain_root_account)` (`require_sis` defaults to true).
    pub(crate) fn trusted_sis(&self, e: &Enrollment) -> Option<&'a Pseudonym> {
        let site_admin = self.p.facts.site_admin.0;
        let pick = |account: i64| {
            sorted(self.logins(e.user_id).iter())
                .into_iter()
                .find(|p| p.account_id == account && p.sis_user_id.is_some())
        };
        self.live(e.sis_pseudonym_id)
            .or_else(|| pick(self.domain_root))
            .or_else(|| if self.domain_root == site_admin { None } else { pick(site_admin) })
    }
}
