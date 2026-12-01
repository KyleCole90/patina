# frozen_string_literal: true
require "json"
require Rails.root.join("spec/support/test_database_utils").to_s
conn = ActiveRecord::Base.connection
probe = TestDatabaseUtils.send(:get_table_names, conn).map { |t| "SELECT #{conn.quote(t)} WHERE EXISTS (SELECT 1 FROM #{conn.quote_table_name(t)})" }
dirty = conn.select_values(probe.join(" UNION ALL "))
conn.transaction do
  conn.execute("SET LOCAL session_replication_role = replica")
  dirty.each { |t| conn.execute("DELETE FROM #{conn.quote_table_name(t)}") }
end
Account.ensure_dummy_root_account
Rails.cache.clear; LocalCache.reset; MultiCache.reset; Setting.reset_cache!
now = Time.utc(2026, 11, 23, 12, 0, 0)
root = Account.default
sides = %w[a b].to_h do |side|
  course = Course.create!(name: "Course #{side}", account: root, workflow_state: "available")
  t = User.create!(name: "teacher#{side}", workflow_state: "registered")
  t.pseudonyms.create!(unique_id: "teacher#{side}@example.com", account: root)
  course.enroll_teacher(t, enrollment_state: "active")
  course.assignments.create!(title: "graded #{side}", points_possible: 10, due_at: now + 2.days, submission_types: "online_text_entry")
  course.assignments.create!(title: "disc #{side}", points_possible: 10, submission_types: "discussion_topic")
  st = User.create!(name: "student#{side}", workflow_state: "registered")
  st.pseudonyms.create!(unique_id: "student#{side}@example.com", account: root)
  e = course.enroll_student(st, enrollment_state: "invited")
  other = User.create!(name: "other#{side}", workflow_state: "registered")
  other.pseudonyms.create!(unique_id: "other#{side}@example.com", account: root)
  e2 = course.enroll_student(other, enrollment_state: "invited")
  course.groups.create!(name: "g#{side}").add_user(other)
  acc = User.create!(name: "acc#{side}", workflow_state: "registered")
  acc.pseudonyms.create!(unique_id: "acc#{side}@example.com", account: root)
  e3 = course.enroll_student(acc, enrollment_state: "invited")
  fav = User.create!(name: "fav#{side}", workflow_state: "registered")
  fav.pseudonyms.create!(unique_id: "fav#{side}@example.com", account: root)
  e4 = course.enroll_student(fav, enrollment_state: "invited")
  fav.favorites.create!(context: course)
  [side, { course: course.id, e: e.id, e2: e2.id, e3: e3.id, e4: e4.id,
           tok3: acc.access_tokens.create!(purpose: "c", developer_key: DeveloperKey.default).full_token,
           tok4: fav.access_tokens.create!(purpose: "c", developer_key: DeveloperKey.default).full_token,
           tok: st.access_tokens.create!(purpose: "c", developer_key: DeveloperKey.default).full_token,
           tok2: other.access_tokens.create!(purpose: "c", developer_key: DeveloperKey.default).full_token,
           ttok: t.access_tokens.create!(purpose: "c", developer_key: DeveloperKey.default).full_token }]
end
puts({ now: now.iso8601, sides: sides }.to_json)
