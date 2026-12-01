# frozen_string_literal: true
# Twin courses: live assessment results generate LearningOutcomeResults
# (simply_versioned) inline on the test server; a second post updates them.
require "json"
tag = "#{Process.pid}_#{rand(100_000)}"
teacher = User.create!(name: "LV Teacher")
teacher.pseudonyms.create!(unique_id: "lv_t_#{tag}@example.com", account: Account.default)
s1 = User.create!(name: "LV One")
s2 = User.create!(name: "LV Two")
out = {}
%w[rails rust].each do |side|
  course = Account.default.courses.create!(name: "LV", workflow_state: "available")
  course.enroll_teacher(teacher, enrollment_state: "active")
  course.enroll_student(s1, enrollment_state: "active")
  course.enroll_student(s2, enrollment_state: "active")
  outcome = course.created_learning_outcomes.create!(description: "o", short_description: "o")
  course.root_outcome_group.add_outcome(outcome)
  assessment = LiveAssessments::Assessment.create!(context: course, key: "k-#{side}", title: "an assessment")
  outcome.align(assessment, course, mastery_type: "none", mastery_score: 0.6)
  out[side] = { course: course.id, assessment: assessment.id, outcome: outcome.id, s1: s1.id, s2: s2.id, teacher: teacher.pseudonym.id }
end
puts "FIXTURES=" + JSON.generate(out)
