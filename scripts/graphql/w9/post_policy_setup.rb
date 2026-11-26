# frozen_string_literal: true
# Twin fixtures (rails/rust) for SetAssignmentPostPolicy scheduled release.
require "json"

Account.site_admin.enable_feature!(:scheduled_feedback_releases)
tag = "w9pp_#{Time.now.to_i}_#{rand(100_000)}"
root = Account.default

def twin(root, tag, side)
  mk = lambda do |n|
    u = User.create!(name: n, short_name: n, sortable_name: n)
    [u, u.pseudonyms.create!(unique_id: "#{tag}_#{n}_#{side}@example.com", account: root)]
  end
  teacher, tp = mk.call("teacher")
  student, sp = mk.call("student")
  course = root.courses.create!(name: "PP #{side}", workflow_state: "available")
  course.enroll_teacher(teacher, enrollment_state: "active")
  course.enroll_student(student, enrollment_state: "active")
  a = course.assignments.create!(title: "A", points_possible: 10)
  b = course.assignments.create!(title: "B", points_possible: 10)
  { "teacher_pid" => tp.id, "student_pid" => sp.id, "a_id" => a.id, "b_id" => b.id }
end

puts JSON.generate("rails" => twin(root, tag, "r"), "rust" => twin(root, tag, "u"))
