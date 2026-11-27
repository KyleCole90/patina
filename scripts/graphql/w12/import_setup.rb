# frozen_string_literal: true
# Twin fixtures for ImportOutcomes (wave 12 graphql-writes).
require "json"
tag = "w12io_#{Time.now.to_i}_#{rand(100_000)}"
root = Account.default

def twin(root, tag, side)
  mk = lambda do |n|
    u = User.create!(name: n, short_name: n, sortable_name: n)
    [u, u.pseudonyms.create!(unique_id: "#{tag}_#{n}_#{side}@example.com", account: root)]
  end
  admin, ap = mk.call("admin")
  teacher, tp = mk.call("teacher")
  student, sp = mk.call("student")
  sub = root.sub_accounts.create!(name: "IO sub #{side}")
  sub.account_users.create!(user: admin)
  course = sub.courses.create!(name: "IO #{side}", workflow_state: "available")
  course.enroll_teacher(teacher, enrollment_state: "active")
  course.enroll_student(student, enrollment_state: "active")
  course.root_outcome_group
  sub.root_outcome_group
  child = sub.sub_accounts.create!(name: "IO child #{side}")
  child.root_outcome_group
  o1 = sub.created_learning_outcomes.create!(title: "IO1")
  sub.root_outcome_group.add_outcome(o1)
  o2 = sub.created_learning_outcomes.create!(title: "IO2")
  sub.root_outcome_group.add_outcome(o2)
  {
    "admin_pid" => ap.id, "teacher_pid" => tp.id, "student_pid" => sp.id,
    "sub_id" => sub.id, "child_id" => child.id, "course_id" => course.id,
    "o1_id" => o1.id, "o2_id" => o2.id, "since" => Time.now.utc.iso8601(6)
  }
end

puts JSON.generate("rails" => twin(root, tag, "r"), "rust" => twin(root, tag, "u"))
