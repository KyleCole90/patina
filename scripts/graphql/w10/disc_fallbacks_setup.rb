# frozen_string_literal: true
# Fixtures for GetDiscussionQuery/GetStudentEntriesDiscussionQuery fallback fixes.
require "json"

tag = "w10df_#{Time.now.to_i}_#{rand(100_000)}"
root = Account.default

mk = lambda do |n|
  u = User.create!(name: n, short_name: n, sortable_name: n)
  [u, u.pseudonyms.create!(unique_id: "#{tag}_#{n}@example.com", account: root)]
end
teacher, tp = mk.call("teacher")
s1, sp1 = mk.call("student1")
s2, sp2 = mk.call("student2")
outsider, op = mk.call("outsider")

course = root.courses.create!(name: "DF #{tag}", workflow_state: "available")
sec1 = course.default_section
sec2 = course.course_sections.create!(name: "Sec 2")
course.enroll_teacher(teacher, enrollment_state: "active", course_section: sec1)
course.enroll_student(s1, enrollment_state: "active", course_section: sec1)
course.enroll_student(s2, enrollment_state: "active", course_section: sec2)

# 1. Topic with a student-owned User attachment in an unlocked folder (hits !known_ctx for teacher)
user_folder = Folder.root_folders(s1).first || Folder.create!(name: "my files", context: s1)
s_att = Attachment.create!(
  context: s1, user: s1, folder: user_folder,
  display_name: "reply_file.txt", filename: "reply_file.txt",
  content_type: "text/plain", file_state: "available"
)
att_topic = course.discussion_topics.create!(
  title: "Attachment Topic", message: "<p>With student file</p>",
  user: teacher, workflow_state: "active"
)
att_topic.discussion_entries.create!(user: s1, message: "<p>See file</p>", attachment: s_att)

# 2. Ungraded topic with section unlock/lock overrides:
#    sec1 unlocked & open; sec2 unlock_at in future (locked for s2)
ov_topic = course.discussion_topics.create!(
  title: "Override Topic", message: "<p>Override body</p>",
  user: teacher, workflow_state: "active",
  delayed_post_at: 2.days.from_now
)
ov_topic.assignment_overrides.create!(
  set_type: "CourseSection", set_id: sec1.id, title: sec1.name,
  unlock_at: 1.day.ago, unlock_at_overridden: true,
  lock_at: 10.days.from_now, lock_at_overridden: true
)
ov_topic.assignment_overrides.create!(
  set_type: "CourseSection", set_id: sec2.id, title: sec2.name,
  unlock_at: 5.days.from_now, unlock_at_overridden: true
)
ov_topic.discussion_entries.create!(user: s1, message: "<p>S1 post</p>")

# 3. Ungraded topic with past lock_at override for sec1
locked_ov_topic = course.discussion_topics.create!(
  title: "Past Lock Override", message: "<p>Closed for sec1</p>",
  user: teacher, workflow_state: "active"
)
locked_ov_topic.assignment_overrides.create!(
  set_type: "CourseSection", set_id: sec1.id, title: sec1.name,
  lock_at: 1.day.ago, lock_at_overridden: true
)

puts JSON.generate(
  "teacher_pid" => tp.id,
  "s1_pid" => sp1.id, "s1_id" => s1.id,
  "s2_pid" => sp2.id, "s2_id" => s2.id,
  "outsider_pid" => op.id,
  "att_topic_id" => att_topic.id,
  "ov_topic_id" => ov_topic.id,
  "locked_ov_topic_id" => locked_ov_topic.id
)
