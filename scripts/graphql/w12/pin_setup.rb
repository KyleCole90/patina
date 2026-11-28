# frozen_string_literal: true
# Twin fixtures for UpdateDiscussionEntry / DeleteDiscussionEntry / RestoreDeletedDiscussionEntry.
require "json"

Account.site_admin.enable_feature!(:restore_discussion_entry)
Account.site_admin.enable_feature!(:discussion_pin_post)
tag = "w10em_#{Time.now.to_i}_#{rand(100_000)}"
root = Account.default

def twin(root, tag, side)
  mk = lambda do |n|
    u = User.create!(name: n, short_name: n, sortable_name: n)
    [u, u.pseudonyms.create!(unique_id: "#{tag}_#{n}_#{side}@example.com", account: root)]
  end
  teacher, tp = mk.call("teacher")
  student, sp = mk.call("student")
  outsider, op = mk.call("outsider")

  course = root.courses.create!(
    name: "EM #{side}",
    workflow_state: "available",
    allow_student_discussion_editing: true
  )
  course.enroll_teacher(teacher, enrollment_state: "active")
  course.enroll_student(student, enrollment_state: "active")

  topic = course.discussion_topics.create!(
    title: "EM Topic #{side}",
    message: "<p>Body</p>",
    user: teacher,
    discussion_type: "threaded"
  )
  e1 = topic.discussion_entries.create!(user: teacher, message: "<p>Root entry</p>")
  e2 = topic.discussion_entries.create!(user: student, message: "<p>Student reply</p>", parent_entry: e1)
  e3 = topic.discussion_entries.create!(user: student, message: "<p>To delete</p>", parent_entry: e1)
  DiscussionTopic::MaterializedView.for(topic)

  s_att = Attachment.create!(
    context: student, user: student,
    display_name: "edit.txt", filename: "edit.txt",
    content_type: "text/plain", file_state: "available"
  )

  {
    "teacher_pid" => tp.id, "teacher_id" => teacher.id,
    "student_pid" => sp.id, "student_id" => student.id,
    "outsider_pid" => op.id, "outsider_id" => outsider.id,
    "course_id" => course.id, "topic_id" => topic.id,
    "e1_id" => e1.id, "e2_id" => e2.id, "e3_id" => e3.id,
    "s_att_id" => s_att.id
  }
end

puts JSON.generate("rails" => twin(root, tag, "r"), "rust" => twin(root, tag, "u"))
