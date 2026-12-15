//! The part of `routes::modules::update_item` other areas use; the rest is in
//! rust/crates/web-modules/src/routes/modules/update_item.rs.

use canvas_db::pages_store as pdb;
use crate::api::Fallback;

/// The page save hooks only synchronize the assignment when Mastery Paths is enabled.
pub async fn wiki_slug(
    conn: &mut canvas_db::PgConnection,
    course: i64,
    page: i64,
    base: String,
) -> Result<String, Fallback> {
    let urls = pdb::existing_urls_with_prefix(conn, "Course", course, &base, Some(page)).await?;
    if !urls.contains(&base) {
        return Ok(base);
    }
    let mut n = 2;
    while urls.contains(&format!("{base}-{n}")) {
        n += 1;
    }
    Ok(format!("{base}-{n}"))
}
