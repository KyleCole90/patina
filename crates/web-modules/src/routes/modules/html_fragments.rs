//! ERB fragment renderers for `ContextModulesController` HTML views:
//! - `app/views/context_modules/_prerequisites_message.html.erb`
//! - `app/views/context_modules/_module_item_next.html.erb`
//! - `app/views/context_modules/_module_item_conditional_next.html.erb`
//! - `app/views/context_modules/_context_module_next.html.erb`
//! - `app/views/context_modules/items_html.html.erb`
//! - `app/views/context_modules/module_html.html.erb`
//! - `app/views/context_modules/_content_next.html.erb`
//! - `app/views/shared/_select_content_dialog.html.erb`
//! - `app/views/context_modules/_keyboard_navigation.html.erb`

pub use canvas_web_core::routes::modules::html_fragments::*;

use std::fmt::Write;
use canvas_db::modules_rows as mdb;
use canvas_db::modules_rows::{ContentTagRow, ContextModuleRow};
use crate::api::Fallback;

/// Renders `app/views/context_modules/items_html.html.erb`.
pub(super) fn render_items_html(
    fc: &FragmentCtx<'_>,
    cm: &ContextModuleRow,
    items: &[ContentTagRow],
    total_items: usize,
) -> Result<String, Fallback> {
    let comp_reqs = mdb::parse_completion_requirements(cm.completion_requirements.as_deref()).map_err(crate::api::raised::stored_yaml)?;
    let mut out = String::with_capacity(items.len() * 2048 + 128);
    let manageable = if fc.can_view { "manageable" } else { "" };
    let _ = write!(
        out,
        "<ul class=\"ig-list items context_module_items {manageable}\" data-total-items=\"{total_items}\">\n"
    );
    for item in items {
        render_module_item_next(&mut out, fc, Some(item), &comp_reqs)?;
    }
    out.push_str("</ul>");
    Ok(out)
}
