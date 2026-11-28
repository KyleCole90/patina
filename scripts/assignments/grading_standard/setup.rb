# frozen_string_literal: true
# Twin courses for assignment API creates and updates that set a grading standard:
# each twin has its own course standard (usage_count 0) and one plain assignment.
require "json"

account = Account.default
tag = "#{Process.pid}_#{rand(100_000)}"
teacher = User.create!(name: "GS Teacher")
teacher.pseudonyms.create!(unique_id: "gs_t_#{tag}@example.com", account:)
out = { teacher: teacher.pseudonym.id }
%w[rails rust].each do |side|
  course = account.courses.create!(name: "GS #{side}", workflow_state: "available")
  course.enroll_teacher(teacher, enrollment_state: "active")
  gs = course.grading_standards.create!(title: "GS #{side}", data: [["A", 0.9], ["B", 0.8], ["F", 0]])
  gs.update_columns(usage_count: 7, updated_at: 1.day.ago) # stale count the save rewrites
  asg = course.assignments.create!(title: "Plain", points_possible: 10, workflow_state: "published")
  out[side] = { course: course.id, standard: gs.id, asg: asg.id, group: asg.assignment_group_id }
end
puts "GS_FIXTURES=" + JSON.generate(out)
