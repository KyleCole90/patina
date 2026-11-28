# frozen_string_literal: true
# Twin courses for API updates that change an assignment's group category: one
# assignment has only unsubmitted placeholders, another a submitted submission.
require "json"

account = Account.default
tag = "#{Process.pid}_#{rand(100_000)}"
teacher = User.create!(name: "GCU Teacher")
teacher.pseudonyms.create!(unique_id: "gcu_t_#{tag}@example.com", account:)
student = User.create!(name: "GCU Student")
student.pseudonyms.create!(unique_id: "gcu_s_#{tag}@example.com", account:)
out = { teacher: teacher.pseudonym.id }
%w[rails rust].each do |side|
  course = account.courses.create!(name: "GCU #{side}", workflow_state: "available")
  course.enroll_teacher(teacher, enrollment_state: "active")
  course.enroll_student(student, enrollment_state: "active")
  gc1 = course.group_categories.create!(name: "Set One")
  gc2 = course.group_categories.create!(name: "Set Two")
  open = course.assignments.create!(title: "Open", points_possible: 5, submission_types: "online_text_entry",
                                    group_category: gc1, workflow_state: "published")
  done = course.assignments.create!(title: "Done", points_possible: 5, submission_types: "online_text_entry",
                                    group_category: gc1, workflow_state: "published")
  done.submit_homework(student, body: "mine")
  out[side] = { course: course.id, open: open.id, done: done.id, gc1: gc1.id, gc2: gc2.id,
                group: open.assignment_group_id }
end
puts "GS_FIXTURES=" + JSON.generate(out)
