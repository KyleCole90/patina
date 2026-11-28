# frozen_string_literal: true
# Twin fixtures for UpdateDiscussionTopic on graded topics (wave 12).
require "json"
tag = "w12gt_#{Time.now.to_i}_#{rand(100_000)}"
Account.site_admin(force_create: true)
root = Account.default(force_create: true)

def twin(root, tag, side)
  mk = lambda do |n|
    u = User.create!(name: "#{n} #{side}", short_name: n, sortable_name: n)
    [u, u.pseudonyms.create!(unique_id: "#{tag}_#{n}_#{side}@example.com", account: root)]
  end
  teacher, tp = mk.call("teacher")
  s1, s1p = mk.call("s1")
  course = root.courses.create!(name: "GT #{side}", course_code: "GT", workflow_state: "available")
  course.enroll_teacher(teacher, enrollment_state: "active")
  course.enroll_student(s1, enrollment_state: "active")
  g1 = course.assignment_groups.create!(name: "G1")
  g2 = course.assignment_groups.create!(name: "G2")
  out = { "teacher_pid" => tp.id, "s1_pid" => s1p.id, "teacher_id" => teacher.id, "s1_id" => s1.id,
          "course_id" => course.id, "g1_id" => g1.id, "g2_id" => g2.id }
  (1..9).each do |i|
    a = course.assignments.create!(title: "T#{i}", submission_types: "discussion_topic", points_possible: 10, assignment_group: g1)
    t = a.discussion_topic
    t.update!(message: "<p>T#{i} body</p>", discussion_type: "threaded", user: teacher)
    out["t#{i}_id"] = t.id
    out["a#{i}_id"] = a.id
    if i == 9
      m = course.context_modules.create!(name: "M #{side}")
      m.add_item(type: "discussion_topic", id: t.id)
      out["m9_id"] = m.id
    end
    if i.between?(7, 8)
      a.update!(only_visible_to_overrides: true)
      o = a.assignment_overrides.create!(set_type: "ADHOC", due_at: Time.utc(2027, 1, 15, 12), due_at_overridden: true)
      o.assignment_override_students.create!(user: s1)
    end
  end
  out
end

r = twin(root, tag, "r")
u = twin(root, tag, "u")
since = Time.now.utc.iso8601(6)
puts JSON.generate("rails" => r.merge("since" => since), "rust" => u.merge("since" => since))
