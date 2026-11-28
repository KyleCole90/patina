# frozen_string_literal: true
# Twin courses for assignment creates while an "Assignment Created" notification exists
# that cannot dispatch: unpublished creates, and a published create in a claimed course.
# teardown.rb deletes the notification.
require "json"

account = Account.default
tag = "#{Process.pid}_#{rand(100_000)}"
Notification.find_or_create_by!(name: "Assignment Created", category: "Due Date")
teacher = User.create!(name: "ACN Teacher")
teacher.pseudonyms.create!(unique_id: "acn_t_#{tag}@example.com", account:)
student = User.create!(name: "ACN Student")
student.pseudonyms.create!(unique_id: "acn_s_#{tag}@example.com", account:)
student.communication_channels.create!(path: "acn_s_#{tag}@example.com", path_type: "email").confirm!
out = { teacher: teacher.pseudonym.id }
%w[rails rust].each do |side|
  { available: "available", claimed: "claimed" }.each do |kind, state|
    course = account.courses.create!(name: "ACN #{kind} #{side}", workflow_state: state)
    course.enroll_teacher(teacher, enrollment_state: "active")
    course.enroll_student(student, enrollment_state: "active")
    course.require_assignment_group
    out["#{kind}_#{side}"] = { course: course.id, group: course.assignment_groups.first.id }
  end
end
puts "ACN_FIXTURES=" + JSON.generate(out)
