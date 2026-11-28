# frozen_string_literal: true
# Twin fixtures for InboxUpdateSubmissionsReadState (wave 12).
require "json"
tag = "w12rs_#{Time.now.to_i}_#{rand(100_000)}"
root = Account.default

def twin(root, tag, side)
  mk = lambda do |n|
    u = User.create!(name: n, short_name: n, sortable_name: n)
    [u, u.pseudonyms.create!(unique_id: "#{tag}_#{n}_#{side}@example.com", account: root)]
  end
  teacher, tp = mk.call("teacher")
  student, sp = mk.call("student")
  _outsider, op = mk.call("outsider")
  course = root.courses.create!(name: "RS #{side}", workflow_state: "available")
  course.enroll_teacher(teacher, enrollment_state: "active")
  course.enroll_student(student, enrollment_state: "active")
  a = course.assignments.create!(title: "A", points_possible: 10, submission_types: "online_text_entry")
  sub = a.submit_homework(student, body: "hi")
  sub.add_comment(author: teacher, comment: "nice")
  { "teacher_pid" => tp.id, "student_pid" => sp.id, "outsider_pid" => op.id, "student_id" => student.id, "sub_id" => sub.id, "a_id" => a.id }
end

puts JSON.generate("rails" => twin(root, tag, "r"), "rust" => twin(root, tag, "u"))
