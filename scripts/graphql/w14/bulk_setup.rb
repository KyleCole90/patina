# frozen_string_literal: true
# Twin fixtures for CreateConversation / AddConversationMessage bulkMessage (wave 14).
require "json"
tag = "w14bulk_#{Time.now.to_i}_#{rand(100_000)}"
root = Account.default

def twin(root, tag, side)
  mk = lambda do |n|
    u = User.create!(name: "#{n} #{side}", short_name: n, sortable_name: n)
    [u, u.pseudonyms.create!(unique_id: "#{tag}_#{n}_#{side}@example.com", account: root)]
  end
  teacher, tp = mk.call("teacher")
  s1, sp1 = mk.call("s1")
  s2, = mk.call("s2")
  admin, ap = mk.call("admin")
  root.account_users.find_or_create_by!(user: admin)
  outsider, op = mk.call("outsider")
  course = root.courses.create!(name: "CV #{side}", workflow_state: "available")
  course.enroll_teacher(teacher, enrollment_state: "active")
  course.enroll_student(s1, enrollment_state: "active")
  course.enroll_student(s2, enrollment_state: "active")
  # two more students push course_N_students past max_group_conversation_size (3)
  2.times { |i| course.enroll_student(mk.call("x#{i}")[0], enrollment_state: "active") }
  group = course.groups.create!(name: "G #{side}")
  group.add_user(s1, "accepted")
  group.add_user(s2, "accepted")
  conv = Conversation.initiate([teacher, s1, s2], false, context_type: "Course", context_id: course.id)
  conv.add_message(teacher, "first")
  conv.add_message(s1, "second")
  msgs = conv.conversation_messages.order(:id).pluck(:id)
  {
    "teacher_pid" => tp.id, "s1_pid" => sp1.id, "admin_pid" => ap.id, "outsider_pid" => op.id,
    "teacher_id" => teacher.id, "s1_id" => s1.id, "s2_id" => s2.id, "admin_id" => admin.id,
    "course_id" => course.id, "group_id" => group.id, "conv_id" => conv.id,
    "m1_id" => msgs[0], "m2_id" => msgs[1], "root_id" => root.id,
    "since" => Time.now.utc.iso8601(6)
  }
end

Setting.set("max_group_conversation_size", 3)
puts JSON.generate("rails" => twin(root, tag, "r"), "rust" => twin(root, tag, "u"))
