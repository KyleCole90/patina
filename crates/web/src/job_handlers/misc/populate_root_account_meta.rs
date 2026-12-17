//! Declarative model/association metadata for DataFixup::PopulateRootAccountIdOnModels.

pub(super) const RESOLVED_ACCOUNT_SQL: &str =
    "COALESCE(NULLIF(\"accounts\".root_account_id, 0), \"accounts\".\"id\")";

pub(super) const DONE_TABLES: &[&str] = &[
    "Account", "Assignment", "Course", "CourseSection", "Enrollment", "EnrollmentTerm", "Group",
];

#[derive(Clone, Copy)]
pub(super) enum AssocKind {
    BelongsTo { fk: &'static str, poly_type_col: Option<&'static str> },
    HasOne { target_fk: &'static str },
    HasOneThrough {
        through_table: &'static str,
        through_fk: &'static str,
        poly_type_col: &'static str,
        target_fk_on_through: &'static str,
    },
}

#[derive(Clone, Copy)]
pub(super) struct AssocMeta {
    pub(super) assoc: &'static str,
    pub(super) default_col: &'static str,
    pub(super) target_class: &'static str,
    pub(super) target_table: &'static str,
    pub(super) kind: AssocKind,
}

#[derive(Clone, Copy)]
pub(super) struct ModelMeta {
    pub(super) class_name: &'static str,
    pub(super) table: &'static str,
    pub(super) pk: &'static str,
    pub(super) multi_root: bool,
    pub(super) assocs: &'static [AssocMeta],
    pub(super) dependencies: &'static [&'static str],
    pub(super) override_module: Option<&'static str>,
    pub(super) unfillable_where: Option<&'static str>,
    pub(super) fill_zeros_where: Option<&'static str>,
    pub(super) nonexistent_zero_assocs: &'static [&'static str],
    pub(super) ignore_cross_shard: bool,
}

const fn bt(assoc: &'static str, fk: &'static str, tc: &'static str, tt: &'static str, col: &'static str) -> AssocMeta {
    AssocMeta { assoc, default_col: col, target_class: tc, target_table: tt, kind: AssocKind::BelongsTo { fk, poly_type_col: None } }
}
const fn btp(assoc: &'static str, fk: &'static str, ptc: &'static str, tc: &'static str, tt: &'static str, col: &'static str) -> AssocMeta {
    AssocMeta { assoc, default_col: col, target_class: tc, target_table: tt, kind: AssocKind::BelongsTo { fk, poly_type_col: Some(ptc) } }
}
const fn ho(assoc: &'static str, target_fk: &'static str, tc: &'static str, tt: &'static str) -> AssocMeta {
    AssocMeta { assoc, default_col: "root_account_id", target_class: tc, target_table: tt, kind: AssocKind::HasOne { target_fk } }
}
const fn hot(assoc: &'static str, through_table: &'static str, through_fk: &'static str, poly_type_col: &'static str, target_fk_on_through: &'static str, tc: &'static str, tt: &'static str) -> AssocMeta {
    AssocMeta { assoc, default_col: "root_account_id", target_class: tc, target_table: tt, kind: AssocKind::HasOneThrough { through_table, through_fk, poly_type_col, target_fk_on_through } }
}
const fn m(class_name: &'static str, table: &'static str, assocs: &'static [AssocMeta]) -> ModelMeta {
    ModelMeta { class_name, table, pk: "id", multi_root: false, assocs, dependencies: &[], override_module: None, unfillable_where: None, fill_zeros_where: None, nonexistent_zero_assocs: &[], ignore_cross_shard: false }
}

pub(super) const MODELS: &[ModelMeta] = &[
    m("AccessToken", "access_tokens", &[bt("developer_key", "developer_key_id", "DeveloperKey", "developer_keys", "root_account_id")]),
    m("AccountUser", "account_users", &[bt("account", "account_id", "Account", "accounts", RESOLVED_ACCOUNT_SQL)]),
    m("AssessmentQuestion", "assessment_questions", &[bt("assessment_question_bank", "assessment_question_bank_id", "AssessmentQuestionBank", "assessment_question_banks", "root_account_id")]),
    m("AssessmentQuestionBank", "assessment_question_banks", &[btp("account", "context_id", "context_type", "Account", "accounts", RESOLVED_ACCOUNT_SQL), btp("course", "context_id", "context_type", "Course", "courses", "root_account_id")]),
    ModelMeta { dependencies: &["attachment", "calendar_event"], override_module: Some("DataFixup::PopulateRootAccountIdOnAssetUserAccesses"), ..m("AssetUserAccess", "asset_user_accesses", &[btp("context_course", "context_id", "context_type", "Course", "courses", "root_account_id"), btp("context_group", "context_id", "context_type", "Group", "groups", "root_account_id"), btp("context_account", "context_id", "context_type", "Account", "accounts", RESOLVED_ACCOUNT_SQL)]) },
    m("AssignmentGroup", "assignment_groups", &[btp("course", "context_id", "context_type", "Course", "courses", "root_account_id")]),
    m("AssignmentOverride", "assignment_overrides", &[bt("assignment", "assignment_id", "AbstractAssignment", "assignments", "root_account_id"), bt("quiz", "quiz_id", "Quizzes::Quiz", "quizzes", "root_account_id")]),
    m("AssignmentOverrideStudent", "assignment_override_students", &[bt("assignment", "assignment_id", "AbstractAssignment", "assignments", "root_account_id"), bt("quiz", "quiz_id", "Quizzes::Quiz", "quizzes", "root_account_id")]),
    ModelMeta { dependencies: &["account", "assessment_question", "assignment", "course", "group", "submission"], ..m("Attachment", "attachments", &[]) },
    m("AttachmentAssociation", "attachment_associations", &[btp("course", "context_id", "context_type", "Course", "courses", "root_account_id"), btp("group", "context_id", "context_type", "Group", "groups", "root_account_id"), btp("submission", "context_id", "context_type", "Submission", "submissions", "root_account_id"), bt("attachment", "attachment_id", "Attachment", "attachments", "root_account_id")]),
    ModelMeta { fill_zeros_where: Some("context_type = 'User' AND effective_context_code IS NULL"), nonexistent_zero_assocs: &["context_course", "context_group", "context_course_section"], ..m("CalendarEvent", "calendar_events", &[btp("context_course", "context_id", "context_type", "Course", "courses", "root_account_id"), btp("context_group", "context_id", "context_type", "Group", "groups", "root_account_id"), btp("context_course_section", "context_id", "context_type", "CourseSection", "course_sections", "root_account_id")]) },
    m("Collaboration", "collaborations", &[btp("course", "context_id", "context_type", "Course", "courses", "root_account_id"), btp("group", "context_id", "context_type", "Group", "groups", "root_account_id")]),
    ModelMeta { multi_root: true, dependencies: &["user"], override_module: Some("DataFixup::PopulateRootAccountIdsOnCommunicationChannels"), ..m("CommunicationChannel", "communication_channels", &[]) },
    ModelMeta { fill_zeros_where: Some("context_type = 'User'"), ignore_cross_shard: true, ..m("ContentMigration", "content_migrations", &[btp("account", "context_id", "context_type", "Account", "accounts", RESOLVED_ACCOUNT_SQL), btp("course", "context_id", "context_type", "Course", "courses", "root_account_id"), btp("group", "context_id", "context_type", "Group", "groups", "root_account_id")]) },
    m("ContentParticipation", "content_participations", &[btp("submission", "content_id", "content_type", "Submission", "submissions", "root_account_id")]),
    m("ContentParticipationCount", "content_participation_counts", &[btp("course", "context_id", "context_type", "Course", "courses", "root_account_id")]),
    m("ContentShare", "content_shares", &[hot("course", "content_exports", "content_export_id", "context_type", "context_id", "Course", "courses"), hot("group", "content_exports", "content_export_id", "context_type", "context_id", "Group", "groups")]),
    m("ContextExternalTool", "context_external_tools", &[btp("account", "context_id", "context_type", "Account", "accounts", RESOLVED_ACCOUNT_SQL), btp("course", "context_id", "context_type", "Course", "courses", "root_account_id")]),
    m("ContextModule", "context_modules", &[btp("course", "context_id", "context_type", "Course", "courses", "root_account_id")]),
    m("ContextModuleProgression", "context_module_progressions", &[bt("context_module", "context_module_id", "ContextModule", "context_modules", "root_account_id")]),
    m("CourseAccountAssociation", "course_account_associations", &[bt("account", "account_id", "Account", "accounts", RESOLVED_ACCOUNT_SQL)]),
    m("CustomGradebookColumn", "custom_gradebook_columns", &[bt("course", "course_id", "Course", "courses", "root_account_id")]),
    m("CustomGradebookColumnDatum", "custom_gradebook_column_data", &[bt("custom_gradebook_column", "custom_gradebook_column_id", "CustomGradebookColumn", "custom_gradebook_columns", "root_account_id")]),
    m("ContentTag", "content_tags", &[btp("account", "context_id", "context_type", "Account", "accounts", RESOLVED_ACCOUNT_SQL), btp("assignment", "context_id", "context_type", "Assignment", "assignments", "root_account_id"), btp("course", "context_id", "context_type", "Course", "courses", "root_account_id"), btp("learning_outcome_group", "context_id", "context_type", "LearningOutcomeGroup", "learning_outcome_groups", "root_account_id"), btp("quiz", "context_id", "context_type", "Quizzes::Quiz", "quizzes", "root_account_id")]),
    ModelMeta { unfillable_where: Some("account_id IS NULL"), ..m("DeveloperKey", "developer_keys", &[bt("account", "account_id", "Account", "accounts", RESOLVED_ACCOUNT_SQL)]) },
    m("DeveloperKeyAccountBinding", "developer_key_account_bindings", &[bt("account", "account_id", "Account", "accounts", RESOLVED_ACCOUNT_SQL)]),
    m("DiscussionEntry", "discussion_entries", &[bt("discussion_topic", "discussion_topic_id", "DiscussionTopic", "discussion_topics", "root_account_id")]),
    m("DiscussionEntryParticipant", "discussion_entry_participants", &[bt("discussion_entry", "discussion_entry_id", "DiscussionEntry", "discussion_entries", "root_account_id")]),
    m("DiscussionTopic", "discussion_topics", &[btp("course", "context_id", "context_type", "Course", "courses", "root_account_id"), btp("group", "context_id", "context_type", "Group", "groups", "root_account_id")]),
    m("DiscussionTopicParticipant", "discussion_topic_participants", &[bt("discussion_topic", "discussion_topic_id", "DiscussionTopic", "discussion_topics", "root_account_id")]),
    ModelMeta { pk: "enrollment_id", ..m("EnrollmentState", "enrollment_states", &[bt("enrollment", "enrollment_id", "Enrollment", "enrollments", "root_account_id")]) },
    m("Favorite", "favorites", &[btp("course", "context_id", "context_type", "Course", "courses", "root_account_id"), btp("group", "context_id", "context_type", "Group", "groups", "root_account_id")]),
    m("Folder", "folders", &[btp("account", "context_id", "context_type", "Account", "accounts", RESOLVED_ACCOUNT_SQL), btp("course", "context_id", "context_type", "Course", "courses", "root_account_id"), btp("group", "context_id", "context_type", "Group", "groups", "root_account_id")]),
    m("GradingPeriod", "grading_periods", &[bt("grading_period_group", "grading_period_group_id", "GradingPeriodGroup", "grading_period_groups", "root_account_id")]),
    m("GradingPeriodGroup", "grading_period_groups", &[bt("root_account", "account_id", "Account", "accounts", RESOLVED_ACCOUNT_SQL), bt("course", "course_id", "Course", "courses", "root_account_id")]),
    m("GradingStandard", "grading_standards", &[btp("account", "context_id", "context_type", "Account", "accounts", RESOLVED_ACCOUNT_SQL), btp("course", "context_id", "context_type", "Course", "courses", "root_account_id")]),
    m("GroupCategory", "group_categories", &[btp("account", "context_id", "context_type", "Account", "accounts", RESOLVED_ACCOUNT_SQL), btp("course", "context_id", "context_type", "Course", "courses", "root_account_id")]),
    m("GroupMembership", "group_memberships", &[bt("group", "group_id", "Group", "groups", "root_account_id")]),
    m("LatePolicy", "late_policies", &[bt("course", "course_id", "Course", "courses", "root_account_id")]),
    ModelMeta { multi_root: true, dependencies: &["content_tag"], override_module: Some("DataFixup::PopulateRootAccountIdsOnLearningOutcomes"), ..m("LearningOutcome", "learning_outcomes", &[]) },
    ModelMeta { fill_zeros_where: Some("context_id IS NULL"), ..m("LearningOutcomeGroup", "learning_outcome_groups", &[btp("account", "context_id", "context_type", "Account", "accounts", RESOLVED_ACCOUNT_SQL), btp("course", "context_id", "context_type", "Course", "courses", "root_account_id")]) },
    m("LearningOutcomeQuestionResult", "learning_outcome_question_results", &[bt("learning_outcome_result", "learning_outcome_result_id", "LearningOutcomeResult", "learning_outcome_results", "root_account_id")]),
    m("LearningOutcomeResult", "learning_outcome_results", &[btp("course", "context_id", "context_type", "Course", "courses", "root_account_id")]),
    m("Lti::LineItem", "lti_line_items", &[bt("assignment", "assignment_id", "AbstractAssignment", "assignments", "root_account_id")]),
    m("Lti::ResourceLink", "lti_resource_links", &[bt("context_external_tool", "context_external_tool_id", "ContextExternalTool", "context_external_tools", "root_account_id")]),
    m("Lti::Result", "lti_results", &[bt("line_item", "lti_line_item_id", "Lti::LineItem", "lti_line_items", "root_account_id")]),
    m("MasterCourses::ChildContentTag", "master_courses_child_content_tags", &[bt("child_subscription", "child_subscription_id", "MasterCourses::ChildSubscription", "master_courses_child_subscriptions", "root_account_id")]),
    m("MasterCourses::ChildSubscription", "master_courses_child_subscriptions", &[bt("child_course", "child_course_id", "Course", "courses", "root_account_id")]),
    m("MasterCourses::MasterContentTag", "master_courses_master_content_tags", &[bt("master_template", "master_template_id", "MasterCourses::MasterTemplate", "master_courses_master_templates", "root_account_id")]),
    m("MasterCourses::MasterMigration", "master_courses_master_migrations", &[bt("master_template", "master_template_id", "MasterCourses::MasterTemplate", "master_courses_master_templates", "root_account_id")]),
    m("MasterCourses::MasterTemplate", "master_courses_master_templates", &[bt("course", "course_id", "Course", "courses", "root_account_id")]),
    m("MasterCourses::MigrationResult", "master_courses_migration_results", &[bt("master_migration", "master_migration_id", "MasterCourses::MasterMigration", "master_courses_master_migrations", "root_account_id")]),
    m("OriginalityReport", "originality_reports", &[bt("submission", "submission_id", "Submission", "submissions", "root_account_id")]),
    m("OutcomeProficiency", "outcome_proficiencies", &[btp("account", "context_id", "context_type", "Account", "accounts", RESOLVED_ACCOUNT_SQL)]),
    m("OutcomeProficiencyRating", "outcome_proficiency_ratings", &[bt("outcome_proficiency", "outcome_proficiency_id", "OutcomeProficiency", "outcome_proficiencies", "root_account_id")]),
    m("PostPolicy", "post_policies", &[bt("course", "course_id", "Course", "courses", "root_account_id")]),
    m("Quizzes::Quiz", "quizzes", &[btp("course", "context_id", "context_type", "Course", "courses", "root_account_id")]),
    m("Quizzes::QuizGroup", "quiz_groups", &[bt("quiz", "quiz_id", "Quizzes::Quiz", "quizzes", "root_account_id")]),
    m("Quizzes::QuizQuestion", "quiz_questions", &[bt("quiz", "quiz_id", "Quizzes::Quiz", "quizzes", "root_account_id")]),
    m("Quizzes::QuizSubmission", "quiz_submissions", &[bt("quiz", "quiz_id", "Quizzes::Quiz", "quizzes", "root_account_id")]),
    m("Quizzes::QuizSubmissionEvent", "quiz_submission_events", &[bt("quiz_submission", "quiz_submission_id", "Quizzes::QuizSubmission", "quiz_submissions", "root_account_id")]),
    m("Role", "roles", &[bt("account", "account_id", "Account", "accounts", RESOLVED_ACCOUNT_SQL)]),
    m("RoleOverride", "role_overrides", &[btp("account", "context_id", "context_type", "Account", "accounts", RESOLVED_ACCOUNT_SQL)]),
    m("Rubric", "rubrics", &[btp("account", "context_id", "context_type", "Account", "accounts", RESOLVED_ACCOUNT_SQL), btp("course", "context_id", "context_type", "Course", "courses", "root_account_id")]),
    m("RubricAssessment", "rubric_assessments", &[bt("rubric", "rubric_id", "Rubric", "rubrics", "root_account_id")]),
    m("RubricAssociation", "rubric_associations", &[btp("account", "context_id", "context_type", "Account", "accounts", RESOLVED_ACCOUNT_SQL), btp("course", "context_id", "context_type", "Course", "courses", "root_account_id")]),
    m("Score", "scores", &[bt("enrollment", "enrollment_id", "Enrollment", "enrollments", "root_account_id")]),
    m("ScoreStatistic", "score_statistics", &[bt("assignment", "assignment_id", "AbstractAssignment", "assignments", "root_account_id")]),
    m("Submission", "submissions", &[bt("assignment", "assignment_id", "AbstractAssignment", "assignments", "root_account_id")]),
    m("SubmissionComment", "submission_comments", &[btp("course", "context_id", "context_type", "Course", "courses", "root_account_id")]),
    m("SubmissionVersion", "submission_versions", &[btp("course", "context_id", "context_type", "Course", "courses", "root_account_id")]),
    ModelMeta { multi_root: true, dependencies: &["user_account_association"], override_module: Some("DataFixup::PopulateRootAccountIdsOnUsers"), ..m("User", "users", &[]) },
    m("UserAccountAssociation", "user_account_associations", &[bt("account", "account_id", "Account", "accounts", RESOLVED_ACCOUNT_SQL)]),
    m("WebConference", "web_conferences", &[btp("account", "context_id", "context_type", "Account", "accounts", RESOLVED_ACCOUNT_SQL), btp("course", "context_id", "context_type", "Course", "courses", "root_account_id"), btp("group", "context_id", "context_type", "Group", "groups", "root_account_id")]),
    m("WebConferenceParticipant", "web_conference_participants", &[bt("web_conference", "web_conference_id", "WebConference", "web_conferences", "root_account_id")]),
    ModelMeta { ignore_cross_shard: true, ..m("Wiki", "wikis", &[ho("course", "wiki_id", "Course", "courses"), ho("group", "wiki_id", "Group", "groups")]) },
    m("WikiPage", "wiki_pages", &[btp("course", "context_id", "context_type", "Course", "courses", "root_account_id"), btp("group", "context_id", "context_type", "Group", "groups", "root_account_id")]),
];

pub(super) fn find_model(class_name: &str) -> Option<&'static ModelMeta> {
    MODELS.iter().find(|m| m.class_name == class_name)
}

pub(super) fn dep_symbol_to_class(sym: &str) -> Option<&'static str> {
    match sym {
        "account" => Some("Account"),
        "assessment_question" => Some("AssessmentQuestion"),
        "assignment" => Some("Assignment"),
        "attachment" => Some("Attachment"),
        "calendar_event" => Some("CalendarEvent"),
        "content_tag" => Some("ContentTag"),
        "course" => Some("Course"),
        "group" => Some("Group"),
        "submission" => Some("Submission"),
        "user" => Some("User"),
        "user_account_association" => Some("UserAccountAssociation"),
        _ => None,
    }
}

pub(super) fn class_to_table(class_name: &str) -> Option<(&'static str, bool, Option<&'static str>)> {
    if let Some(m) = find_model(class_name) {
        return Some((m.table, m.multi_root, m.unfillable_where));
    }
    match class_name {
        "Account" => Some(("accounts", false, None)),
        "Assignment" | "AbstractAssignment" => Some(("assignments", false, None)),
        "Course" => Some(("courses", false, None)),
        "CourseSection" => Some(("course_sections", false, None)),
        "Enrollment" => Some(("enrollments", false, None)),
        "EnrollmentTerm" => Some(("enrollment_terms", false, None)),
        "Group" => Some(("groups", false, None)),
        _ => None,
    }
}
