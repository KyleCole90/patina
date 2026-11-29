# frozen_string_literal: true
# Twin courses with the Quizzes 2 tool: module-dialog New Quizzes creates
# (assignment[new_quizzes_quiz_type], assignment[new_quizzes_anonymous_submission]).
require "json"
tag = "#{Process.pid}_#{rand(100_000)}"
teacher = User.create!(name: "WNQ Teacher")
teacher.pseudonyms.create!(unique_id: "wnq_t_#{tag}@example.com", account: Account.default)
Account.default.settings[:provision] = { "lti" => "lti url" }
Account.default.save!
out = {}
%w[rails rust].each do |side|
  course = Account.default.courses.create!(name: "WNQ", workflow_state: "available")
  course.enroll_teacher(teacher, enrollment_state: "active")
  course.enable_feature!(:quizzes_next)
  Account.default.enable_feature!(:quizzes_next)
  course.require_assignment_group
  tool = course.context_external_tools.create!(name: "Quizzes.Next", consumer_key: "k", shared_secret: "s",
                                               tool_id: "Quizzes 2", url: "http://localhost:3000/quizzes_next")
  out[side] = { course: course.id, group: course.assignment_groups.first.id, tool: tool.id, teacher: teacher.pseudonym.id, teacher_user: teacher.id }
end
puts "FIXTURES=" + JSON.generate(out)
