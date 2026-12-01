C = "/api/v1/courses/{course}/quizzes"
W = "/courses/{course}/quizzes"
steps = [
    ("api create", "POST", C, [("quiz[title]", "New"), ("quiz[description]", "<p>d</p>")], "teacher"),
    ("api create published", "POST", C, [("quiz[title]", "NewPub"), ("quiz[published]", "true")], "teacher"),
    ("api create graded", "POST", C, [("quiz[title]", "NewG"), ("quiz[quiz_type]", "assignment")], "teacher"),
    ("api create file link", "POST", C, [("quiz[title]", "NewF"), ("quiz[description]", '<p><a href="/courses/{course}/files/{file}/download">f</a></p>')], "teacher"),
    ("api update", "PUT", C + "/{q_upd}", [("quiz[title]", "Upd2"), ("quiz[time_limit]", "30")], "teacher"),
    ("api update same", "PUT", C + "/{q_upd}", [("quiz[title]", "Upd2")], "teacher"),
    ("api publish", "PUT", C + "/{q_pub}", [("quiz[published]", "true")], "teacher"),
    ("api destroy", "DELETE", C + "/{q_del}", None, "teacher"),
    ("question create", "POST", C + "/{q_qst}/questions", [("question[question_name]", "Q"), ("question[question_type]", "essay_question"), ("question[points_possible]", "3")], "teacher"),
    ("lod", "PUT", C + "/{q_lod}/date_details", [("due_at", "2031-01-02T03:04:05Z")], "teacher"),
    ("module item title", "PUT", "/api/v1/courses/{course}/modules/{mod}/items/{tag_mod}", [("module_item[title]", "Renamed")], "teacher"),
    ("web create", "POST", W, [("quiz[title]", "WebNew")], "teacher"),
    ("web create graded", "POST", W, [("quiz[title]", "WebNewG"), ("quiz[quiz_type]", "assignment")], "teacher"),
    ("web update", "PUT", W + "/{q_web}", [("quiz[title]", "WebUpd"), ("quiz[description]", "<b>x</b>")], "teacher"),
    ("web publish", "POST", W + "/publish", [("quizzes[]", "{q_web}")], "teacher"),
    ("web destroy", "DELETE", W + "/{q_cdel}", None, "teacher"),
]
mask = {"id", "assignment_group_id", "assignment_id", "last_assignment_id", "asset_string", "assessment_question_bank_id", "assessment_question_id", "html_url", "mobile_url", "preview_url", "speed_grader_url", "quiz_extensions_url", "message_students_url", "quiz_reports_url", "quiz_statistics_url", "quiz_submission_versions_html_url", "quiz_submission_html_url", "quiz_submissions_zip_url", "moderate_url", "section_count", "version_number"}
