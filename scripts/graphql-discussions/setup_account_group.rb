# frozen_string_literal: true
# A group in an account, with a topic and an announcement.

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

now = Time.utc(2026, 11, 23, 12, 0, 0)
root = Account.default

def make_user(root, name)
  u = User.create!(name: name, short_name: name, sortable_name: name)
  p = u.pseudonyms.create!(unique_id: "#{name}@example.com", account: root, workflow_state: "active")
  [u, p.id]
end

course = Course.create!(name: "AGCourse", account: root, workflow_state: "available")
teacher, t_ps = make_user(root, "teacher")
student, s_ps = make_user(root, "student")
outsider, o_ps = make_user(root, "outsider")
course.enroll_teacher(teacher, enrollment_state: "active")
course.enroll_student(student, enrollment_state: "active")
gc = root.group_categories.create!(name: "Account GC")
group = root.groups.create!(name: "Account Group", group_category: gc)
group.add_user(teacher, "accepted")
group.add_user(student, "accepted")
topic = ann = nil
Timecop.freeze(now) do
  topic = group.discussion_topics.create!(title: "AG Topic", message: "<p>ag</p>", user: teacher)
  topic.reply_from(user: student, text: "ag reply")
  ann = group.announcements.create!(title: "AG Ann", message: "<p>an</p>", user: teacher)
end
puts JSON.generate(now: now.iso8601, group_id: group.id, topic_id: topic.id, ann_id: ann.id,
                   teacher: t_ps, student: s_ps, outsider: o_ps)
