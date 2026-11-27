# frozen_string_literal: true
# Fixture setup for Wave 11 GetStudentSubmissionComments (attachments + media) Gate 1.
require "json"

root = Account.default
course = Course.create!(name: "W11 SubComments", account: root, workflow_state: "available")
teacher = User.create!(name: "W11 SC Teacher", short_name: "SC Teacher")
student = User.create!(name: "W11 SC Student", short_name: "SC Student")
outsider = User.create!(name: "W11 SC Outsider", short_name: "SC Outsider")
tp = teacher.pseudonyms.create!(unique_id: "w11_sc_t_#{Time.now.to_i}_#{rand(9999)}", account: root)
sp = student.pseudonyms.create!(unique_id: "w11_sc_s_#{Time.now.to_i}_#{rand(9999)}", account: root)
op = outsider.pseudonyms.create!(unique_id: "w11_sc_o_#{Time.now.to_i}_#{rand(9999)}", account: root)
course.enroll_teacher(teacher).accept!
course.enroll_student(student).accept!

asgn = course.assignments.create!(
  title: "W11 SC Assignment",
  workflow_state: "published",
  submission_types: "online_text_entry",
  points_possible: 10
)
sub = asgn.submit_homework(student, submission_type: "online_text_entry", body: "my essay")

att = asgn.attachments.create!(
  filename: "feedback.pdf",
  display_name: "feedback.pdf",
  content_type: "application/pdf",
  user: teacher,
  uploaded_data: StringIO.new("%PDF-1.4 test")
)
att2 = asgn.attachments.create!(
  filename: "notes.txt",
  display_name: "notes.txt",
  content_type: "text/plain",
  user: teacher,
  uploaded_data: StringIO.new("hello notes")
)

asgn.add_submission_comment(student, author: teacher, comment: "Plain comment", attempt: 1)
asgn.add_submission_comment(student, author: teacher, comment: "With file", attempt: 1, attachments: [att, att2])
asgn.add_submission_comment(student, author: student, comment: "Student <b>html</b> &amp; <script>x</script> reply", attempt: 1)

File.write(ARGV[0], JSON.pretty_generate({
  course_id: course.id,
  asgn_id: asgn.id,
  sub_id: sub.id,
  teacher_pid: tp.id,
  student_pid: sp.id,
  outsider_pid: op.id
}))
