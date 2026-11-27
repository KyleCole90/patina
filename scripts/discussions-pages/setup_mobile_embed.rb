# frozen_string_literal: true
# Seeds a course, users, graded discussion topic with entry, and announcement
# for mobile_embed parity checks (slot 10).

require "json"
require Rails.root.join("spec/support/test_database_utils").to_s

conn = ActiveRecord::Base.connection
probe = TestDatabaseUtils.send(:get_table_names, conn).map do |t|
  "SELECT #{conn.quote(t)} WHERE EXISTS (SELECT 1 FROM #{conn.quote_table_name(t)})"
end
dirty = conn.select_values(probe.join(" UNION ALL "))
conn.transaction do
  conn.execute("SET LOCAL session_replication_role = replica")
  dirty.each { |t| conn.execute("DELETE FROM #{conn.quote_table_name(t)}") }
end
Account.ensure_dummy_root_account
Rails.cache.clear
LocalCache.reset
MultiCache.reset
Setting.reset_cache!
Account.clear_special_account_cache!(force: true)
RequestCache.clear

now = Time.utc(2026, 11, 23, 12, 0, 0)
root = Account.default

def make_user(root, name)
  u = User.create!(name: name, short_name: name, sortable_name: name)
  p = u.pseudonyms.create!(unique_id: "#{name}@example.com", account: root, workflow_state: "active")
  [u, p.id]
end

course = Course.create!(name: "EmbedCourse", account: root, workflow_state: "available")
teacher, t_ps = make_user(root, "teacher")
student, s_ps = make_user(root, "student")
outsider, o_ps = make_user(root, "outsider")
course.enroll_teacher(teacher, enrollment_state: "active")
course.enroll_student(student, enrollment_state: "active")

topic = nil
graded_topic = nil
entry = nil
announcement = nil
Timecop.freeze(now) do
  topic = course.discussion_topics.create!(title: "Regular Embed Topic", message: "<p>Hi</p>", user: teacher)
  graded_topic = course.discussion_topics.create!(
    title: "Graded Embed Topic",
    message: "<p>Graded</p>",
    user: teacher,
    assignment: Assignment.new(context: course, title: "Graded Embed Topic", points_possible: 10, submission_types: "discussion_topic")
  )
  entry = graded_topic.reply_from(user: student, text: "Student reply")
  announcement = course.announcements.create!(title: "Embed Announcement", message: "<p>Ann</p>", user: teacher)
end

puts JSON.generate(
  now: now.iso8601,
  course_id: course.id,
  topic_id: topic.id,
  graded_topic_id: graded_topic.id,
  entry_id: entry.id,
  announcement_id: announcement.id,
  student_id: student.id,
  teacher: t_ps,
  student: s_ps,
  outsider: o_ps
)
