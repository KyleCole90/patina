# frozen_string_literal: true

# Gate 1 seed for w24 assignments round 2. Request clock: 2026-05-04 12:00 UTC.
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
%w[teach stu].each do |k|
  u, p = make_user(root, k)
  users[k] = u
  out[k] = u.id
  out["#{k}_p"] = p.id
end
course = root.courses.create!(name: "Destroys", workflow_state: "available")
course.enroll_teacher(users["teach"], enrollment_state: "active")
course.enroll_student(users["stu"], enrollment_state: "active")
out[:course] = course.id
mod = course.context_modules.create!(name: "Unit")

def rubric_for(course, title, points)
  course.rubrics.create!(title:, points_possible: points, data: [{ id: "c1", description: "Crit", points:, ratings: [{ id: "r1", description: "Full", points: }, { id: "r2", description: "None", points: 0 }] }])
end

# a module item with a completion requirement
plain = course.assignments.create!(title: "Plain", points_possible: 10, submission_types: "online_text_entry")
tag = mod.add_item(type: "assignment", id: plain.id)
mod.completion_requirements = { tag.id => { type: "must_submit" } }
mod.save!
out[:plain] = plain.id
# a rubric used only here
rub = course.assignments.create!(title: "Rubric", points_possible: 5, submission_types: "online_text_entry")
rubric_for(course, "Solo", 5).associate_with(rub, course, purpose: "grading", use_for_grading: true)
out[:rub] = rub.id
# a rubric shared by two assignments, and one bookmarked in the course
shared = rubric_for(course, "Shared", 4)
s1 = course.assignments.create!(title: "Shared one", points_possible: 4, submission_types: "online_text_entry")
s2 = course.assignments.create!(title: "Shared two", points_possible: 4, submission_types: "online_text_entry")
shared.associate_with(s1, course, purpose: "grading", use_for_grading: true)
shared.associate_with(s2, course, purpose: "grading", use_for_grading: true)
out[:shared] = s1.id
book = rubric_for(course, "Booked", 3)
bk = course.assignments.create!(title: "Booked", points_possible: 3, submission_types: "online_text_entry")
book.associate_with(course, course, purpose: "bookmark")
book.associate_with(bk, course, purpose: "grading", use_for_grading: false)
out[:booked] = bk.id
# rubric points differ from the assignment (Rails folds them into the save)
pts = course.assignments.create!(title: "Points", points_possible: 9, submission_types: "online_text_entry")
rubric_for(course, "Pts", 2).associate_with(pts, course, purpose: "grading", use_for_grading: false)
pts.rubric_association.update_columns(use_for_grading: true)
out[:points] = pts.id
# an outcome alignment and a rubric with an outcome
outcome = course.created_learning_outcomes.create!(title: "Outcome", short_description: "Outcome")
course.root_outcome_group.add_outcome(outcome)
al = course.assignments.create!(title: "Aligned", points_possible: 2, submission_types: "online_text_entry")
outcome.align(al, course)
out[:aligned] = al.id
# a graded topic in a module, and a quiz in a module
topic = course.discussion_topics.create!(title: "Graded topic", message: "hi", user: users["teach"])
topic.assignment = course.assignments.build(title: "Graded topic", points_possible: 6, submission_types: "discussion_topic")
topic.assignment.saved_by = :discussion_topic
topic.save!
mod.add_item(type: "discussion_topic", id: topic.id)
out[:topic_asg] = topic.reload.assignment_id
out[:topic] = topic.id
quiz = course.quizzes.create!(title: "Quiz", quiz_type: "assignment", points_possible: 3)
quiz.publish!
mod.add_item(type: "quiz", id: quiz.id)
out[:quiz_asg] = quiz.reload.assignment_id
out[:quiz] = quiz.id
# a submission graded so scores recompute
plain.grade_student(users["stu"], grade: "7", grader: users["teach"])
out[:web] = course.assignments.create!(title: "Web", points_possible: 1, submission_types: "online_text_entry").tap do |a|
  rubric_for(course, "Web rubric", 1).associate_with(a, course, purpose: "grading", use_for_grading: true)
  mod.add_item(type: "assignment", id: a.id)
end.id
graded = course.assignments.create!(title: "Graded", points_possible: 4, submission_types: "online_text_entry")
graded.grade_student(users["stu"], grade: "3", grader: users["teach"])
out[:graded] = graded.id
bare = course.quizzes.create!(title: "Bare quiz", quiz_type: "assignment", points_possible: 2)
bare.publish!
out[:quiz_bare] = bare.reload.assignment_id
# a checkpointed topic: deleting a checkpoint's calendar event deletes them all
course.account.enable_feature!(:discussion_checkpoints)
cp_topic = DiscussionTopic.create_graded_topic!(course:, title: "Checkpointed")
[CheckpointLabels::REPLY_TO_TOPIC, CheckpointLabels::REPLY_TO_ENTRY].each_with_index do |label, i|
  Checkpoints::DiscussionCheckpointCreatorService.call(discussion_topic: cp_topic, checkpoint_label: label,
                                                       dates: [{ type: "everyone", due_at: Time.utc(2026, 5, 10 + i) }],
                                                       points_possible: 5, replies_required: 2)
end
out[:cp_parent] = cp_topic.reload.assignment_id
out[:cp_sub] = Assignment.find(out[:cp_parent]).sub_assignments.first.id
# regrades: graded submissions whose grade an assignment change recomputes
stu2, stu2_p = make_user(root, "stu two")
course.enroll_student(stu2, enrollment_state: "active")
out[:stu2] = stu2.id
{ rg_points: "points", rg_percent: "percent", rg_pass: "pass_fail", rg_letter: "letter_grade" }.each do |key, type|
  a = course.assignments.create!(title: key.to_s, points_possible: 10, grading_type: type, submission_types: "online_text_entry")
  if type == "pass_fail"
    a.grade_student(users["stu"], grade: "complete", grader: users["teach"])
  else
    a.grade_student(users["stu"], grade: "7", grader: users["teach"])
    a.grade_student(stu2, grade: "9.5", grader: users["teach"])
  end
  out[key] = a.id
end
puts out.to_json
