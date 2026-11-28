# frozen_string_literal: true
# Fixtures for student annotation assignments on assignments#show and #edit.
require "json"

account = Account.default
tag = "#{Process.pid}_#{rand(100_000)}"
def mk(account, name, key, tag)
  u = User.create!(name:)
  u.pseudonyms.create!(unique_id: "ann_#{key}_#{tag}@example.com", account:)
  u
end
course = account.courses.create!(name: "ANN Course", workflow_state: "available")
teacher = mk(account, "ANN Teacher", "t", tag)
student = mk(account, "ANN Student", "s", tag)
submitter = mk(account, "ANN Submitter", "u", tag)
course.enroll_teacher(teacher, enrollment_state: "active")
[student, submitter].each { |s| course.enroll_student(s, enrollment_state: "active") }
attachment = course.attachments.create!(uploaded_data: StringIO.new("doc"), filename: "annotate me.pdf", display_name: "annotate me.pdf")
asg = course.assignments.create!(title: "Annotate", points_possible: 5, submission_types: "student_annotation,online_text_entry",
                                 annotatable_attachment_id: attachment.id, workflow_state: "published")
only = course.assignments.create!(title: "Annotate Only", points_possible: 5, submission_types: "student_annotation",
                                  annotatable_attachment_id: attachment.id, workflow_state: "published")
asg.submit_homework(submitter, submission_type: "online_text_entry", body: "done")
puts "ANN_FIXTURES=" + JSON.generate(course: course.id, asg: asg.id, only: only.id, teacher: teacher.pseudonym.id,
                                     student: student.pseudonym.id, submitter: submitter.pseudonym.id)
