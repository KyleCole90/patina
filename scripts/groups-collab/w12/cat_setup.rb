# frozen_string_literal: true
# Twin fixtures for wave 12 group_categories create_group_count parity.
require "json"
root = Account.default
tag = "w12cat_#{Time.now.to_i}_#{rand(100_000)}"
out = {}
%w[rails rust].each do |side|
  mk = lambda do |n|
    u = User.create!(name: "#{n} #{side}", short_name: n, sortable_name: n)
    [u, u.pseudonyms.create!(unique_id: "#{tag}_#{n}_#{side}@example.com", account: root)]
  end
  teacher, tp = mk.call("teacher")
  student, sp = mk.call("student")
  course = root.courses.create!(name: "CAT #{side}", workflow_state: "available")
  course.enroll_teacher(teacher, enrollment_state: "active")
  course.enroll_student(student, enrollment_state: "active")
  upd = course.group_categories.create!(name: "Existing Set")
  upd2 = course.group_categories.create!(name: "Other Set")
  out[side] = { "teacher" => tp.id, "student" => sp.id, "course" => course.id, "upd" => upd.id, "upd2" => upd2.id }
end
puts out.to_json
