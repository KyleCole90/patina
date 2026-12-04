# frozen_string_literal: true
# Gate 1 fixtures for discussion broadcasts: twin sides a (Rails) and b (Rust).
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
Account.clear_special_account_cache!(force: true); RequestCache.clear
now = Time.utc(2026, 11, 23, 12, 0, 0)
root = Account.default
def mk(name, root)
  u = User.create!(name: name, workflow_state: "registered")
  u.pseudonyms.create!(unique_id: "#{name}@example.com", account: root)
  u.communication_channels.create!(path: "#{name}@example.com").confirm!
  u
end
tok = ->(u) { u.access_tokens.create!(purpose: "d", developer_key: DeveloperKey.default).full_token }
sides = %w[a b].to_h do |side|
  course = Course.create!(name: "Course #{side}", account: root, workflow_state: "available")
  teacher = mk("teacher#{side}", root)
  course.enroll_teacher(teacher, enrollment_state: "active")
  s1 = mk("sone#{side}", root)
  course.enroll_student(s1, enrollment_state: "active")
  s2 = mk("stwo#{side}", root)
  course.enroll_student(s2, enrollment_state: "active")
  outsider = mk("outsider#{side}", root)
  unpub = Course.create!(name: "Unpub #{side}", account: root, workflow_state: "claimed")
  unpub.enroll_teacher(teacher, enrollment_state: "active")
  unpub.enroll_student(s1, enrollment_state: "active")
  gc = course.group_categories.create!(name: "Projects #{side}")
  group = course.groups.create!(name: "Group #{side}", group_category: gc)
  group.add_user(s1, "accepted")
  group.add_user(s2, "accepted")
  topic = course.discussion_topics.create!(title: "Topic #{side}", message: "<p>hello</p>", user: teacher, discussion_type: "threaded")
  first = topic.discussion_entries.create!(message: "<p>first</p>", user: s2)
  ann = course.announcements.create!(title: "Ann #{side}", message: "<p>news</p>", user: teacher)
  gtopic = group.discussion_topics.create!(title: "GTopic #{side}", message: "<p>g</p>", user: s1)
  draft = course.discussion_topics.create!(title: "Plan #{side}", message: "<p>plan</p>", user: teacher, workflow_state: "unpublished")
  [side, { draft: draft.id, course: course.id, unpub: unpub.id, group: group.id, topic: topic.id, first: first.id, ann: ann.id, gtopic: gtopic.id,
           teacher: teacher.id, s1: s1.id, s2: s2.id, outsider: outsider.id,
           tok: tok[teacher], s1tok: tok[s1], s2tok: tok[s2], otok: tok[outsider] }]
end
# notifications only after the fixtures, so setup broadcasts nothing
{ "New Discussion Entry" => "Discussion", "Announcement Reply" => "Announcement Reply", "New Discussion Topic" => "Discussion",
  "New Announcement" => "Announcement", "Announcement Created By You" => "Announcement Created By You" }.each do |n, c|
  Notification.create!(name: n, category: c, delay_for: 0)
end
# teachers get entry and reply mail immediately; stwo gets new topics immediately
sides.each_value do |d|
  t = CommunicationChannel.find_by!(path: "#{User.find(d[:teacher]).name}@example.com")
  %w[New\ Discussion\ Entry Announcement\ Reply].each { |n| NotificationPolicy.create!(communication_channel: t, notification: Notification.find_by!(name: n), frequency: "immediately") }
  c2 = CommunicationChannel.find_by!(path: "#{User.find(d[:s2]).name}@example.com")
  NotificationPolicy.create!(communication_channel: c2, notification: Notification.find_by!(name: "New Discussion Topic"), frequency: "immediately")
end
puts({ now: now.iso8601, sides: sides }.to_json)
