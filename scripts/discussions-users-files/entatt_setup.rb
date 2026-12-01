# frozen_string_literal: true
# Gate 1 fixtures for discussion entries with a multipart `attachment` (twin sides a and b).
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
now = Time.now.utc.change(usec: 0)
mkuser = lambda do |name, root|
  u = User.create!(name:, workflow_state: "registered")
  u.pseudonyms.create!(unique_id: "#{name}@example.com", account: root)
  [u, u.access_tokens.create!(purpose: "c", developer_key: DeveloperKey.default).full_token]
end
sides = %w[a b].to_h do |side|
  # a root account per side: attachments dedupe on md5 within a namespace
  root = Account.create!(name: "Root #{side}")
  course = Course.create!(name: "Course #{side}", account: root, workflow_state: "available")
  closed = Course.create!(name: "Closed #{side}", account: root, workflow_state: "available")
  closed.update!(allow_student_forum_attachments: false)
  t, ttok = mkuser.call("teacher#{side}", root)
  s, stok = mkuser.call("student#{side}", root)
  _o, otok = mkuser.call("outsider#{side}", root)
  [course, closed].each do |c|
    c.enroll_teacher(t, enrollment_state: "active")
    c.enroll_student(s, enrollment_state: "active")
  end
  mk = lambda do |c, title|
    topic = c.discussion_topics.create!(title:, message: "m", user: t, discussion_type: "threaded")
    DiscussionTopic::MaterializedView.for(topic).update_materialized_view
    topic
  end
  topic = mk.call(course, "open")
  top = topic.discussion_entries.create!(message: "top", user: t)
  ctopic = mk.call(closed, "closed")
  graded = course.assignments.create!(title: "graded", points_possible: 10, submission_types: "discussion_topic").discussion_topic
  DiscussionTopic::MaterializedView.for(graded).update_materialized_view
  [side, { root: root.id, course: course.id, closed: closed.id, topic: topic.id, top: top.id, ctopic: ctopic.id, graded: graded.id,
           teacher: t.id, student: s.id, ttok:, stok:, otok: }]
end
Delayed::Job.delete_all
puts({ now: now.iso8601, sides: }.to_json)
