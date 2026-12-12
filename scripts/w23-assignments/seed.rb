# frozen_string_literal: true

# Gate 1 seed for w23 assignments. Request clock: 2026-05-04 12:00 UTC.
require "json"
conn = ActiveRecord::Base.connection
tables = conn.tables - %w[schema_migrations ar_internal_metadata switchman_shards]
non_empty = tables.select { |t| conn.select_value("SELECT 1 FROM #{conn.quote_table_name(t)} LIMIT 1") }
conn.execute("TRUNCATE #{non_empty.map { |t| conn.quote_table_name(t) }.join(", ")} RESTART IDENTITY CASCADE") unless non_empty.empty?
Rails.cache.clear
Setting.reset_cache!
RequestStore.clear!
Account.clear_special_account_cache!(force: true)
root = Account.default(force_create: true)
Account.site_admin(force_create: true)
Account.clear_special_account_cache!(force: true)
DeveloperKey.instance_variable_set(:@special_keys, {})

def make_user(acct, name, locale = nil)
  u = User.create!(name:, workflow_state: "registered", locale:)
  p = u.pseudonyms.create!(account: acct, unique_id: "#{name.downcase.tr(" ", ".")}@example.com", password: "password123", password_confirmation: "password123")
  u.communication_channels.create!(path: "#{name.downcase.tr(" ", ".")}@example.com", path_type: "email")
  [u, p]
end

out = { root: root.id }
users = {}
%w[teach stu other].each do |k|
  u, p = make_user(root, k.tr("_", " "))
  users[k] = u
  out[k] = u.id
  out["#{k}_p"] = p.id
end
course = root.courses.create!(name: "Linked quizzes", workflow_state: "available")
course.enroll_teacher(users["teach"], enrollment_state: "active")
course.enroll_student(users["stu"], enrollment_state: "active")
out[:course] = course.id
%w[assignment graded_survey].each do |kind|
  quiz = course.quizzes.create!(title: kind, quiz_type: kind, points_possible: 5)
  group = quiz.quiz_groups.create!(name: "Group", pick_count: 1, question_points: 2)
  quiz.quiz_questions.create!(quiz_group: group, question_data: { question_type: "essay_question", question_text: "A", points_possible: 2 })
  quiz.quiz_questions.create!(question_data: { question_type: "text_only_question", question_text: "Read this", points_possible: 0 })
  quiz.quiz_questions.create!(question_data: { question_type: "essay_question", question_text: "B", points_possible: 3 })
  quiz.publish!
  quiz.quiz_questions.create!(question_data: { question_type: "essay_question", question_text: "Draft", points_possible: 4 })
  out[kind] = quiz.reload.assignment_id
end
draft = course.quizzes.create!(title: "Unpublished", quiz_type: "assignment", workflow_state: "unpublished")
draft.quiz_questions.create!(question_data: { question_type: "essay_question", question_text: "A", points_possible: 5 })
out[:draft] = draft.reload.assignment_id
plain = course.assignments.create!(title: "Plain", points_possible: 10, submission_types: "online_text_entry")
out[:plain] = plain.id
root.settings[:provision] = { "lti" => "lti url" }
root.save!
root.enable_feature!(:quizzes_next)
nq = root.courses.create!(name: "New Quizzes", workflow_state: "available")
nq.enroll_teacher(users["teach"], enrollment_state: "active")
nq.enable_feature!(:quizzes_next)
nq.require_assignment_group
nq.context_external_tools.create!(name: "Quiz", consumer_key: "k", shared_secret: "s",
                                  tool_id: "Quizzes 2", url: "http://localhost:3000/quizzes_next")
out[:nq] = nq.id
pdf = lambda do |context, name|
  context.attachments.create!(uploaded_data: StringIO.new("%PDF-1.4 #{name}"), filename: name,
                              display_name: name, content_type: "application/pdf", folder: context.student_annotation_documents_folder)
end
document = pdf.call(course, "first.pdf")
out[:doc] = document.id
out[:second] = pdf.call(course, "second.pdf").id
out[:foreign] = pdf.call(root.courses.create!(name: "Other"), "foreign.pdf").id
out[:group] = course.group_categories.create!(name: "Project").id
out[:annotation] = course.assignments.create!(title: "Markup", submission_types: "student_annotation",
                                             annotatable_attachment_id: document.id, points_possible: 5).id
root.enable_feature!(:discussion_checkpoints)
topic = DiscussionTopic.create_graded_topic!(course:, title: "Checkpoints")
dates = [{ type: "everyone", due_at: Time.utc(2026, 5, 12, 18) },
         { type: "override", set_type: "ADHOC", student_ids: [users["stu"].id], due_at: Time.utc(2026, 5, 13, 18) }]
[CheckpointLabels::REPLY_TO_TOPIC, CheckpointLabels::REPLY_TO_ENTRY].each do |label|
  Checkpoints::DiscussionCheckpointCreatorService.call(discussion_topic: topic, checkpoint_label: label,
                                                      dates: dates.deep_dup, points_possible: 4, replies_required: 1)
end
out[:topic] = topic.id
out[:parent] = topic.assignment_id
out[:override] = topic.assignment.reload.assignment_overrides.active.first.id
out[:section] = course.course_sections.create!(name: "Second").id
root.enable_feature!(:newquizzes_on_quiz_page)
dest = root.courses.create!(name: "Copy course", workflow_state: "available")
dest.enroll_teacher(users["teach"], enrollment_state: "active")
out[:dest] = dest.id
[course, dest].each do |context|
  %w[failed_to_duplicate failed_to_clone_outcome_alignment].each do |state|
    target = context.assignments.create!(title: "Retry #{state}", points_possible: 5, submission_types: "online_text_entry")
    target.update_column(:workflow_state, state)
    out["#{context == course ? "same" : "cross"}_#{state}"] = target.id
  end
end
out[:ordinary] = course.attachments.create!(uploaded_data: StringIO.new("%PDF-1.4 notes"), filename: "ordinary.pdf",
                                           display_name: "ordinary.pdf", content_type: "application/pdf").id
late = root.courses.create!(name: "Late course", workflow_state: "available")
late.enroll_teacher(users["teach"], enrollment_state: "active")
late.enroll_student(users["stu"], enrollment_state: "active")
late.create_late_policy!(missing_submission_deduction_enabled: true, missing_submission_deduction: 50,
                         late_submission_deduction_enabled: true, late_submission_deduction: 10, late_submission_interval: "day")
out[:late] = late.id
out[:editor] = nq.assignments.create!(title: "Editor", submission_types: "online_text_entry", points_possible: 5).id
out[:menu] = dest.assignments.create!(title: "Menu", submission_types: "online_text_entry", points_possible: 10).id
[{}, { icon_url: "https://tool.example.com/icon.png" }, { canvas_icon_class: "icon-quiz" }].each_with_index do |icon, i|
  url = "https://tool.example.com/launch/#{i}"
  dest.context_external_tools.create!(name: "Menu & #{i}", consumer_key: "menu", shared_secret: "secret", url:,
                                      settings: { assignment_menu: { url:, text: "Menu & #{i}", **icon } })
end
grading = root.courses.create!(name: "Grading standards", workflow_state: "available")
grading.enroll_teacher(users["teach"], enrollment_state: "active")
out[:grading] = grading.id
%w[scale empty unknown missing].each do |kind|
  scheme = grading.grading_standards.create!(title: kind, data: [["Pass", 0.6], ["Fail", 0]])
  item = grading.assignments.create!(title: kind, grading_type: "letter_grade", grading_standard: scheme, points_possible: 10)
  scheme.update_column(:data, []) if kind == "empty"
  scheme.update_column(:version, 42) if kind == "unknown"
  scheme.delete if kind == "missing"
  out[kind] = item.id
end
remote = root.courses.create!(name: "Other rubric owner", workflow_state: "available")
[dest, remote, root, course].zip(%w[shared remote account here]).each do |owner, name|
  rubric = owner.rubrics.create!(title: "Rubric #{name}", user: users["teach"],
                                  data: [{ points: 5, description: "Criterion", long_description: "", id: "c1",
                                           ratings: [{ points: 5, description: "Full", id: "r1" }, { points: 0, description: "None", id: "r2" }] }])
  item = course.assignments.create!(title: "Rubric #{name}", submission_types: "online_text_entry", points_possible: 5)
  rubric.associate_with(item, course, purpose: "grading", use_for_grading: true)
  out["rubric_#{name}"] = item.id
end
root.enable_feature!(:allow_attachment_association_creation)
linked = DiscussionTopic.create_graded_topic!(course:, title: "Files", user: users["teach"])
out[:linked] = linked.assignment_id
puts out.to_json
