# frozen_string_literal: true

# Gate 1 seed for notify-c discussions: a course with a teacher and two
# students (confirmed email channels), a group, a threaded topic with one
# entry, an announcement, a group topic and a draft. The broadcast
# notifications are created last, so the seed itself sends nothing.
require "json"
conn = ActiveRecord::Base.connection
tables = conn.tables - %w[schema_migrations ar_internal_metadata switchman_shards]
non_empty = tables.select { |t| conn.select_value("SELECT 1 FROM #{conn.quote_table_name(t)} LIMIT 1") }
conn.execute("TRUNCATE #{non_empty.map { |t| conn.quote_table_name(t) }.join(", ")} RESTART IDENTITY CASCADE") unless non_empty.empty?
Rails.cache.clear
Setting.reset_cache!
RequestStore.clear!
Account.clear_special_account_cache!(force: true)
root = Account.default(force_create: true)
Account.site_admin(force_create: true)
Account.clear_special_account_cache!(force: true)
DeveloperKey.instance_variable_set(:@special_keys, {})

def make_user(acct, name)
  u = User.create!(name:, workflow_state: "registered")
  p = u.pseudonyms.create!(account: acct, unique_id: "#{name.downcase.tr(" ", ".")}@example.com", password: "password123", password_confirmation: "password123")
  u.communication_channels.create!(path: "#{name.downcase.tr(" ", ".")}@example.com").confirm!
  [u, p]
end

teacher, teacher_p = make_user(root, "Teacher One")
s1, s1_p = make_user(root, "Student One")
s2, s2_p = make_user(root, "Student Two")
outsider, outsider_p = make_user(root, "Outsider")
course = Course.create!(name: "Biology", course_code: "BIO", account: root, workflow_state: "available")
course.enroll_teacher(teacher, enrollment_state: "active")
course.enroll_student(s1, enrollment_state: "active")
course.enroll_student(s2, enrollment_state: "active")
gc = course.group_categories.create!(name: "Projects")
group = course.groups.create!(name: "Team", group_category: gc)
group.add_user(s1, "accepted")
group.add_user(s2, "accepted")
topic = course.discussion_topics.create!(title: "Cells", message: "<p>hello</p>", user: teacher, discussion_type: "threaded")
first = topic.discussion_entries.create!(message: "<p>first</p>", user: s2)
ann = course.announcements.create!(title: "Exam", message: "<p>news</p>", user: teacher)
gtopic = group.discussion_topics.create!(title: "Plan", message: "<p>g</p>", user: s1, discussion_type: "threaded")
draft = course.discussion_topics.create!(title: "Draft", message: "<p>plan</p>", user: teacher, workflow_state: "unpublished")
{ "New Discussion Entry" => "Discussion", "Announcement Reply" => "Announcement Reply", "New Discussion Topic" => "Discussion",
  "New Announcement" => "Announcement", "Announcement Created By You" => "Announcement Created By You" }.each do |n, c|
  Notification.create!(name: n, category: c, delay_for: 0)
end
# the teacher gets entry and reply mail immediately; Student Two gets new topics immediately
%w[New\ Discussion\ Entry Announcement\ Reply].each do |n|
  NotificationPolicy.create!(communication_channel: teacher.communication_channels.first, notification: Notification.find_by!(name: n), frequency: "immediately")
end
NotificationPolicy.create!(communication_channel: s2.communication_channels.first, notification: Notification.find_by!(name: "New Discussion Topic"), frequency: "immediately")
puts({ root: root.id, course: course.id, group: group.id, topic: topic.id, first: first.id, ann: ann.id, gtopic: gtopic.id, draft: draft.id,
       teacher_p: teacher_p.id, s1_p: s1_p.id, s2_p: s2_p.id, outsider_p: outsider_p.id }.to_json)
