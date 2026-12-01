//! Shared rules of `AssetUserAccess#log`.

/// `Context::ASSET_TYPES`, as asset string prefixes.
const ASSET_TYPES: &[&str] = &[
    "announcement", "assessment_question", "assessment_question_bank", "assignment", "assignment_group",
    "attachment", "calendar_event", "collaboration", "content_tag", "context_external_tool", "context_module",
    "discussion_entry", "discussion_topic", "folder", "learning_outcome", "learning_outcome_group",
    "media_object", "progress", "quiz", "quiz_group", "quiz_question", "quiz_submission", "rubric",
    "rubric_association", "submission", "web_conference", "wiki", "wiki_page", "eportfolio",
];

/// `asset_display_name`: the asset found from the code's last part names the
/// row. A context code (`syllabus:course_1`) finds no asset, so it is nil.
pub fn display_name<'a>(asset_code: &str, given: Option<&'a str>) -> Option<&'a str> {
    let asset = asset_code.rsplit(':').next().unwrap_or(asset_code);
    let kind = asset.rsplit_once('_').map_or(asset, |(k, _)| k);
    (kind == "enrollment" || ASSET_TYPES.contains(&kind)).then_some(given).flatten()
}

#[cfg(test)]
mod tests {
    use super::display_name;

    #[test]
    fn context_codes_have_no_name() {
        assert_eq!(display_name("syllabus:course_1", Some("Course")), None);
        assert_eq!(display_name("topics:group_2", Some("topics")), None);
        assert_eq!(display_name("quizzes:quiz_3", Some("Q")), Some("Q"));
        assert_eq!(display_name("discussion_topic_4", Some("T")), Some("T"));
        assert_eq!(display_name("enrollment_5", Some("Kid")), Some("Kid"));
    }
}
