# frozen_string_literal: true
# Seeds topics a student can't read, for http_diff_show_redirect.py
# (slot 10). Prints JSON.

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

course = Course.create!(name: "Redir", account: root, workflow_state: "available")
teacher, t_ps = make_user(root, "teacher")
student, s_ps = make_user(root, "student")
course.enroll_teacher(teacher, enrollment_state: "active")
course.enroll_student(student, enrollment_state: "active")
topics = {}
Timecop.freeze(now) do
  topics[:unpublished] = course.discussion_topics.create!(title: "U", message: "m", user: teacher, workflow_state: "unpublished").id
  topics[:published] = course.discussion_topics.create!(title: "P", message: "m", user: teacher).id
  topics[:ann_future] = course.announcements.create!(title: "A", message: "m", user: teacher, unlock_at: now + 3.days).id
  topics[:ann_locked] = course.announcements.create!(title: "L", message: "m", user: teacher, lock_at: now - 1.day).id
end

puts JSON.generate(now: now.iso8601, course_id: course.id, teacher: t_ps, student: s_ps, topics:)
