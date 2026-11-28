# frozen_string_literal: true
# Seeds a course topic with a few members for http_diff_messageable.py
# (slot 10). Prints one JSON line.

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
  u.pseudonyms.create!(unique_id: "#{name}@example.com", account: root, workflow_state: "active")
  tok = u.access_tokens.create!(purpose: "messageable_diff", developer_key: DeveloperKey.default)
  [u, tok.full_token]
end

course = Course.create!(name: "M", account: root, workflow_state: "available")
teacher, t_tok = make_user(root, "teacher")
student, s_tok = make_user(root, "student")
course.enroll_teacher(teacher, enrollment_state: "active")
course.enroll_student(student, enrollment_state: "active")
%w[Ann John Zed].each do |n|
  u, = make_user(root, n.downcase)
  u.update!(name: "#{n} Smith", short_name: n, sortable_name: "Smith, #{n}")
  course.enroll_student(u, enrollment_state: "active")
end
topic = course.discussion_topics.create!(title: "discussion", user: teacher, workflow_state: "active")
puts({ now: now.iso8601, course_id: course.id, topic_id: topic.id, teacher: t_tok, student: s_tok }.to_json)
