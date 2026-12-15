//! The part of `routes::modules::api_items_writes` other areas use; the rest is in
//! rust/crates/web-modules/src/routes/modules/api_items_writes.rs.



pub fn asset_table(ct: &str) -> Option<&'static str> {
    match ct {
        "Assignment" => Some("assignments"),
        "Attachment" => Some("attachments"),
        "WikiPage" => Some("wiki_pages"),
        "Quizzes::Quiz" => Some("quizzes"),
        "DiscussionTopic" => Some("discussion_topics"),
        _ => None,
    }
}
