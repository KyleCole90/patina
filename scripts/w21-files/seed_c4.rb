# frozen_string_literal: true

# Gate 1 seed for Commit 4 (Respondus replace, duplicate MD5, MIME types,
# token rehash / test_cluster_only, unregistered/deleted users, nil fileData).
require "json"
conn = ActiveRecord::Base.connection
tables = conn.tables - %w[schema_migrations ar_internal_metadata switchman_shards]
non_empty = tables.select { |t| conn.select_value("SELECT 1 FROM #{conn.quote_table_name(t)} LIMIT 1") }
conn.execute("TRUNCATE #{non_empty.map { |t| conn.quote_table_name(t) }.join(", ")} RESTART IDENTITY CASCADE") unless non_empty.empty?
Rails.cache.clear
Account.clear_special_account_cache!(force: true)
Setting.reset_cache!
root = Account.default(force_create: true)
Account.site_admin(force_create: true)
root.update!(name: "Default Account")
root.authentication_providers.create!(auth_type: "canvas") unless root.authentication_providers.active.exists?

s = PluginSetting.new(name: "qti_converter")
s.settings = Canvas::Plugin.find("qti_converter").default_settings.merge({ enabled: "true" })
s.save!
s = PluginSetting.new(name: "respondus_soap_endpoint")
s.settings = { enabled: "true" }
s.save!

mk = lambda do |name, pw, state = "registered"|
  u = User.create!(name:, workflow_state: state)
  p_rec = u.pseudonyms.create!(account: root, unique_id: "#{name.downcase}@example.com", password: pw, password_confirmation: pw)
  [u, p_rec]
end
t, = mk.call("Nobody", "asdfasdf", "registered")
pending_u, = mk.call("PendingU", "pendpass1", "creation_pending")
del_u, = mk.call("DeletedU", "delpass1", "deleted")
st, = mk.call("Student", "studpass1", "registered")

course = Course.create!(name: "Respondus Course", account: root)
course.enroll_teacher(t).accept
course.enroll_student(st, enrollment_state: "active")
# Pre-create the hidden folder so Rails' process-wide Folder.@@path_lookups
# matches Postgres across flow snapshots.
Folder.assert_path("imported qti files", course) { |f| f.hidden = true }

# Empty practice quiz (no assignment build)
quiz_empty = Quizzes::Quiz.create!(title: "quiz_empty", context: course, quiz_type: "practice_quiz")

# Quiz with active questions, quiz_group, question_count, quiz_data, assignment
quiz_full = Quizzes::Quiz.create!(title: "quiz_full", context: course, quiz_type: "assignment", points_possible: 5)
qg = quiz_full.quiz_groups.create!(name: "G1", pick_count: 1, question_points: 2)
qq1 = quiz_full.quiz_questions.create!(question_data: { question_name: "q1", question_type: "essay_question", question_text: "hi", points_possible: 2 })
quiz_full.quiz_questions.create!(quiz_group: qg, question_data: { question_name: "q2", question_type: "essay_question", question_text: "hi2", points_possible: 2 })
quiz_full.update_columns(question_count: 2, unpublished_question_count: 2, quiz_data: [{ id: qq1.id }])

# Quiz with student submission (cannot be replaced)
quiz_taken = Quizzes::Quiz.create!(title: "quiz_taken", context: course)
Quizzes::QuizSubmission.create!(quiz: quiz_taken, user: st, workflow_state: "complete")

# Quiz with settings_only submission (CAN be replaced!)
quiz_settings_only = Quizzes::Quiz.create!(title: "quiz_settings_only", context: course, quiz_type: "practice_quiz")
Quizzes::QuizSubmission.create!(quiz: quiz_settings_only, user: st, workflow_state: "settings_only")

# Question bank with assessment_questions + referencing quiz_group in another quiz
bank = AssessmentQuestionBank.create!(title: "bank_full", context: course)
bank.assessment_questions.create!(question_data: { question_name: "bq1", question_type: "essay_question", question_text: "bhi", points_possible: 1 })
quiz_ref = Quizzes::Quiz.create!(title: "quiz_ref", context: course)
quiz_ref.quiz_groups.create!(name: "BG", assessment_question_bank: bank, pick_count: 1, question_points: 1)

# test_cluster_only developer key token
tc_key = DeveloperKey.create!(name: "TC Key", test_cluster_only: true)
tc_tok = AccessToken.create!(user: t, developer_key: tc_key)

v = ActiveSupport::MessageVerifier.new(Canvas::Security.encryption_key, digest: "SHA1")
sel_ctx = v.generate({ "user_id" => t.id, "selection_state" => [course.id.to_s] })
bad_sel_ctx = v.generate({ "user_id" => t.id, "selection_state" => 42 })
str_pending_ctx = v.generate({ "user_id" => t.id, "selection_state" => [course.id.to_s], "pending_migration_id" => "999999", "pending_migration_itemType" => 123 })

puts JSON.generate({
  root: root.id,
  course: course.id,
  quiz_empty: quiz_empty.id,
  quiz_full: quiz_full.id,
  quiz_taken: quiz_taken.id,
  quiz_settings_only: quiz_settings_only.id,
  bank: bank.id,
  tc_token: tc_tok.full_token,
  sel_ctx:,
  bad_sel_ctx:,
  str_pending_ctx:,
})
