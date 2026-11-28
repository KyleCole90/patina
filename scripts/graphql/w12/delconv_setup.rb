# frozen_string_literal: true
# Twin fixtures for DeleteConversations (wave 12).
require "json"
tag = "w12dc_#{Time.now.to_i}_#{rand(100_000)}"
root = Account.default

def twin(root, tag, side)
  mk = lambda do |n|
    u = User.create!(name: "#{n} #{side}", short_name: n, sortable_name: n)
    [u, u.pseudonyms.create!(unique_id: "#{tag}_#{n}_#{side}@example.com", account: root)]
  end
  teacher, tp = mk.call("teacher")
  s1, sp1 = mk.call("s1")
  s2, sp2 = mk.call("s2")
  course = root.courses.create!(name: "DC #{side}", workflow_state: "available")
  course.enroll_teacher(teacher, enrollment_state: "active")
  course.enroll_student(s1, enrollment_state: "active")
  course.enroll_student(s2, enrollment_state: "active")
  c1 = Conversation.initiate([teacher, s1, s2], false, context_type: "Course", context_id: course.id)
  c1.add_message(teacher, "first")
  c1.add_message(s2, "second")
  c2 = Conversation.initiate([teacher, s1], true, context_type: "Course", context_id: course.id)
  c2.add_message(teacher, "private")
  c3 = Conversation.initiate([teacher, s2], true, context_type: "Course", context_id: course.id)
  c3.add_message(s2, "other")
  {
    "teacher_pid" => tp.id, "s1_pid" => sp1.id, "s2_pid" => sp2.id,
    "teacher_id" => teacher.id, "s1_id" => s1.id, "s2_id" => s2.id, "course_id" => course.id,
    "c1_id" => c1.id, "c2_id" => c2.id, "c3_id" => c3.id
  }
end

r = twin(root, tag, "r")
u = twin(root, tag, "u")
since = Time.now.utc.iso8601(6)
puts JSON.generate("rails" => r.merge("since" => since), "rust" => u.merge("since" => since))
