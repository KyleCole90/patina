# frozen_string_literal: true
# Twin fixtures for CreateConversation / AddConversationMessage concluded courses and context recipients (wave 14).
require "json"
tag = "w14ctx_#{Time.now.to_i}_#{rand(100_000)}"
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
  cat = course.group_categories.create!(name: "tag #{side}", non_collaborative: true)
  tag_group = course.groups.create!(name: "tag group #{side}", group_category: cat)
  tag_group.add_user(s1)
  tag_group.add_user(s2)
  section = course.course_sections.create!(name: "sec #{side}")
  section.enroll_user(s2, "StudentEnrollment", "active")
  enroll_all = lambda do |c|
    c.enroll_teacher(teacher, enrollment_state: "active")
    c.enroll_student(s1, enrollment_state: "active")
    c.enroll_student(s2, enrollment_state: "active")
    c
  end
  soft = enroll_all.call(root.courses.create!(name: "soft #{side}", workflow_state: "available",
                                              restrict_enrollments_to_course_dates: true,
                                              start_at: 2.days.ago, conclude_at: 1.day.ago))
  done = enroll_all.call(root.courses.create!(name: "done #{side}", workflow_state: "available"))
  done.update_columns(workflow_state: "completed")
  term = root.enrollment_terms.create!(name: "past #{side}", start_at: 10.days.ago, end_at: 1.day.ago)
  term.enrollment_dates_overrides.create!(enrollment_type: "TeacherEnrollment", end_at: 5.days.from_now, context: root)
  termc = enroll_all.call(root.courses.create!(name: "term #{side}", workflow_state: "available", enrollment_term: term))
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
    "course_id" => course.id, "group_id" => group.id, "tag_id" => tag_group.id, "section_id" => section.id,
    "soft_id" => soft.id, "done_id" => done.id, "term_course_id" => termc.id, "conv_id" => conv.id,
    "m1_id" => msgs[0], "m2_id" => msgs[1], "root_id" => root.id,
    "since" => Time.now.utc.iso8601(6)
  }
end

root.settings[:allow_assign_to_differentiation_tags] = { value: true }
root.save!
puts JSON.generate("rails" => twin(root, tag, "r"), "rust" => twin(root, tag, "u"))
