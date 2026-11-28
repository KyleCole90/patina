# frozen_string_literal: true
# Twin courses with an unpublished moderated assignment (one grader, the teacher as
# final grader) for API updates that only toggle published.
require "json"

account = Account.default
tag = "#{Process.pid}_#{rand(100_000)}"
teacher = User.create!(name: "MP Teacher")
teacher.pseudonyms.create!(unique_id: "mp_t_#{tag}@example.com", account:)
student = User.create!(name: "MP Student")
student.pseudonyms.create!(unique_id: "mp_s_#{tag}@example.com", account:)
out = { teacher: teacher.pseudonym.id }
%w[rails rust].each do |side|
  course = account.courses.create!(name: "MP #{side}", workflow_state: "available")
  course.enroll_teacher(teacher, enrollment_state: "active")
  course.enroll_student(student, enrollment_state: "active")
  asg = course.assignments.create!(title: "Moderated", points_possible: 10, submission_types: "online_text_entry",
                                   workflow_state: "unpublished")
  asg.update_attribute(:moderated_grading, true)
  asg.update_attribute(:grader_count, 1)
  asg.update_attribute(:final_grader, teacher)
  out[side] = { course: course.id, asg: asg.id, group: asg.assignment_group_id, teacher_user: teacher.id }
end
puts "GS_FIXTURES=" + JSON.generate(out)
