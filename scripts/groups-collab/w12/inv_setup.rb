# frozen_string_literal: true
# Twin fixtures for wave 12 groups#create with invitees parity.
require "json"
root = Account.default
tag = "w12inv_#{Time.now.to_i}_#{rand(100_000)}"
out = {}
%w[rails rust].each do |side|
  mk = lambda do |n|
    u = User.create!(name: "#{n} #{side}", short_name: n, sortable_name: n)
    [u, u.pseudonyms.create!(unique_id: "#{tag}_#{n}_#{side}@example.com", account: root)]
  end
  teacher, tp = mk.call("teacher")
  sa, sap = mk.call("sa")
  sb, = mk.call("sb")
  sc, = mk.call("sc")
  sd, = mk.call("sd")
  outsider, = mk.call("outsider")
  course = root.courses.create!(name: "INV #{side}", workflow_state: "available", allow_student_organized_groups: true)
  course.enroll_teacher(teacher, enrollment_state: "active")
  [sa, sb, sc, sd].each { |u| course.enroll_student(u, enrollment_state: "active") }
  cat = course.group_categories.create!(name: "Set #{side}", auto_leader: "first")
  other = cat.groups.create!(name: "Other", context: course)
  other.add_user(sd, "accepted")
  out[side] = { "teacher" => tp.id, "sa" => sap.id, "course" => course.id, "cat" => cat.id,
                "sb_id" => sb.id, "sc_id" => sc.id, "sd_id" => sd.id, "outsider_id" => outsider.id, "sa_id" => sa.id,
                "teacher_id" => teacher.id }
end
puts out.to_json
