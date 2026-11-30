# frozen_string_literal: true
# Seeds graded topics in pairs (Rails gets a, Rust gets b) for
# http_diff_graded_update.py (slot 10). Prints one JSON line.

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
  [u, u.access_tokens.create!(purpose: "pin", developer_key: DeveloperKey.default).full_token]
end
course = Course.create!(name: "C", account: root, workflow_state: "available")
teacher, t_tok = make_user(root, "teacher")
student, s_tok = make_user(root, "student")
course.enroll_teacher(teacher, enrollment_state: "active")
course.enroll_student(student, enrollment_state: "active")
sides = %w[a b].to_h do |side|
  cat = course.group_categories.create!(name: "cat #{side}")
  g = cat.groups.create!(name: "g1", context: course)
  g.add_user(student)
  cat.groups.create!(name: "g2", context: course)
  rt = course.discussion_topics.create!(title: "R", message: "<p>m</p>", user: teacher, group_category: cat)
  rt.refresh_subtopics
  ct = rt.child_topics.where(context: g).first
  [side, { group: g.id, root: rt.id, child: ct.id }]
end
puts({ now: now.iso8601, teacher: t_tok, student: s_tok, sides: sides }.to_json)
