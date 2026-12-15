//! The part of `routes::accounts::admins` other areas use; the rest is in
//! rust/crates/web-accounts/src/routes/accounts/admins.rs.

use crate::api::Fallback;

/// User.new(name: a[:name] || a[:address]) uses User#last_name_first.
pub fn user_list_user_names(a: &crate::routes::users::user_list_v1::Resolved) -> Result<(String, String), Fallback> {
    let name = a.name.clone().unwrap_or_else(|| a.address.clone());
    let sortable = canvas_serializers::user::last_name_first(Some(&name), None, false);
    Ok((name, sortable))
}
