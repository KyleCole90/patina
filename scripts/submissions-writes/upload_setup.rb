# Seeds canvas_test_$SLOT like assignments_student_spec "allows student to
# submit valid file upload": the file already uploaded to the student's files,
# one twin per server.
require "json"
root = Account.default
tag = SecureRandom.hex(4)
out = { root: root.id }
%w[a b].each do |side|
  student = User.create!(name: "Stu #{side}", workflow_state: "registered")
  sp = root.pseudonyms.create!(user: student, unique_id: "stu-#{side}-#{tag}").id
  course = root.courses.create!(name: "UP #{side} #{tag}", workflow_state: "available")
  course.enroll_student(student, enrollment_state: "active")
  a = course.assignments.create!(title: "up", points_possible: 10, submission_types: "online_upload",
                                 allowed_extensions: ".txt", workflow_state: "published")
  att = student.attachments.create!(uploaded_data: StringIO.new("hello"), filename: "testfile4.txt", display_name: "testfile4.txt")
  out[side] = { course: course.id, a: a.id, u: student.id, p: sp, att: att.id }
end
puts out.to_json
