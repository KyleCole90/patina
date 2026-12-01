# frozen_string_literal: true

# Twin fixtures: assignment_overrides_spec "relocks modules when changing overrides".
require "json"
Account.site_admin(force_create: true)
root = Account.default(force_create: true)
tag = "w16rl_#{Time.now.to_i}_#{rand(100_000)}"

def twin(root, tag, side)
  mk = lambda do |n|
    u = User.create!(name: n, short_name: n, sortable_name: n)
    [u, u.pseudonyms.create!(unique_id: "#{tag}_#{n}_#{side}@example.com", account: root)]
  end
  teacher, tp = mk.call("teacher")
  old, = mk.call("old")
  newer, = mk.call("new")
  other, = mk.call("other")
  course = root.courses.create!(name: "RL", course_code: "RL", workflow_state: "available")
  course.enroll_teacher(teacher, enrollment_state: "active")
  [old, newer, other].each { |s| course.enroll_student(s, enrollment_state: "active") }
  asg = course.assignments.create!(title: "A", only_visible_to_overrides: true)
  ov = asg.assignment_overrides.build(title: "adhoc title")
  ov.assignment_override_students.build(user: old)
  ov.save!
  mod = course.context_modules.create!(name: "M1")
  tag2 = mod.add_item({ id: asg.id, type: "assignment" })
  mod.completion_requirements = { tag2.id => { type: "must_submit" } }
  mod.save!
  mod2 = course.context_modules.create!(name: "M2")
  mod2.prerequisites = "module_#{mod.id}"
  mod2.save!
  [old, newer, other].each { |s| mod.evaluate_for(s); mod2.evaluate_for(s) }
  { "teacher_pid" => tp.id, "teacher_id" => teacher.id, "old_id" => old.id, "new_id" => newer.id, "other_id" => other.id,
    "course_id" => course.id, "asg_id" => asg.id, "ov_id" => ov.id, "mod_id" => mod.id, "mod2_id" => mod2.id }
end

r = twin(root, tag, "r")
u = twin(root, tag, "u")
since = (Time.now.utc + 1).iso8601
sleep 1.1
puts "FIXTURES=#{JSON.generate({ "rails" => r.merge("since" => since), "rust" => u.merge("since" => since) })}"
