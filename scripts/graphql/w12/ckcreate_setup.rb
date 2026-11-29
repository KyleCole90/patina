# frozen_string_literal: true
# Twin fixtures for CreateDiscussionTopic with an assignment (wave 12).
require "json"
Account.site_admin(force_create: true)
root = Account.default(force_create: true)
root.enable_feature!(:discussion_checkpoints)
tag = "w12gc_#{Time.now.to_i}_#{rand(100_000)}"

def twin(root, tag, side)
  mk = lambda do |n|
    u = User.create!(name: "#{n} #{side}", short_name: n, sortable_name: n)
    [u, u.pseudonyms.create!(unique_id: "#{tag}_#{n}_#{side}@example.com", account: root)]
  end
  teacher, tp = mk.call("teacher")
  s1, s1p = mk.call("s1")
  course = root.courses.create!(name: "GC #{side}", course_code: "GC", workflow_state: "available")
  course.enroll_teacher(teacher, enrollment_state: "active")
  course.enroll_student(s1, enrollment_state: "active")
  g1 = course.assignment_groups.create!(name: "G1")
  sec1 = course.course_sections.create!(name: "Sec One")
  s2 = User.create!(name: "s2 #{side}", short_name: "s2", sortable_name: "s2")
  course.enroll_student(s2, enrollment_state: "active", section: sec1)
  { "sec1_id" => sec1.id, "s2_id" => s2.id, "teacher_pid" => tp.id, "s1_pid" => s1p.id, "teacher_id" => teacher.id, "s1_id" => s1.id,
    "course_id" => course.id, "g1_id" => g1.id }
end

r = twin(root, tag, "r")
u = twin(root, tag, "u")
since = Time.now.utc.iso8601(6)
puts JSON.generate("rails" => r.merge("since" => since), "rust" => u.merge("since" => since))
