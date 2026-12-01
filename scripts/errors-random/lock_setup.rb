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
root = Account.default
sides = %w[a b].to_h do |side|
  course = Course.create!(name: "Course #{side}", account: root, workflow_state: "available")
  t = User.create!(name: "teacher#{side}", workflow_state: "registered")
  tp = t.pseudonyms.create!(unique_id: "teacher#{side}@example.com", account: root)
  t.communication_channels.create!(path: "teacher#{side}@example.com", path_type: "email") { |cc| cc.workflow_state = "active" }
  course.enroll_teacher(t, enrollment_state: "active")
  st = User.create!(name: "student#{side}", workflow_state: "registered")
  sp = st.pseudonyms.create!(unique_id: "student#{side}@example.com", account: root)
  course.enroll_student(st, enrollment_state: "active")
  future = course.assignments.create!(title: "future #{side}", due_at: 1.week.from_now, submission_types: "discussion_topic")
  past = course.assignments.create!(title: "past #{side}", due_at: 1.week.ago, submission_types: "discussion_topic")
  tf = course.discussion_topics.create!(title: "tf #{side}", user: t, assignment: future)
  tpast = course.discussion_topics.create!(title: "tp #{side}", user: t, assignment: past)
  [side, { course: course.id, tp: tp.id, sp: sp.id, user: t.id, future: tf.id, past: tpast.id }]
end
puts({ sides: }.to_json)
