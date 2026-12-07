# frozen_string_literal: true

# Gate 1 seed for notify-c assignments: a course with a teacher, two students
# (confirmed email channels), a pre-registered student and one without a
# channel; published and unpublished assignments created two days ago; then the
# assignment notifications with mixed policies (immediate, daily, default).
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

def make_user(acct, name, state: "registered", channel: true, tz: nil)
  u = User.create!(name:, workflow_state: state, time_zone: tz)
  p = u.pseudonyms.create!(account: acct, unique_id: "#{name.downcase.tr(" ", ".")}@example.com", password: "password123", password_confirmation: "password123")
  u.communication_channels.create!(path: "#{name.downcase.tr(" ", ".")}@example.com").confirm! if channel
  [u, p]
end

teacher, teacher_p = make_user(root, "Teacher One")
s1, s1_p = make_user(root, "Student One", tz: "America/New_York")
s2, s2_p = make_user(root, "Student Two")
s3, _ = make_user(root, "Student Three", state: "pre_registered")
s4, _ = make_user(root, "Student Four", channel: false)
outsider, outsider_p = make_user(root, "Outsider")
course = Course.create!(name: "Biology & <Life>", course_code: "BIO", account: root, workflow_state: "available")
course.enroll_teacher(teacher, enrollment_state: "active")
[s1, s2, s3, s4].each { |s| course.enroll_student(s, enrollment_state: "active") }
due = Time.utc(2026, 12, 20, 23, 59)
pub = course.assignments.create!(title: "Essay \"one\"", due_at: due, points_possible: 10, workflow_state: "published")
draft = course.assignments.create!(title: "Draft lab", due_at: due, points_possible: 5, workflow_state: "unpublished")
unmuted = course.assignments.create!(title: "Quiz prep", points_possible: 3, workflow_state: "published")
[pub, draft, unmuted].each { |a| a.update_columns(created_at: 2.days.ago, updated_at: 2.days.ago) }
unmuted.update_columns(muted: false)
{ "Assignment Created" => "Due Date", "Assignment Changed" => "Course Content", "Assignment Due Date Changed" => "Due Date" }.each do |n, c|
  Notification.create!(name: n, category: c, delay_for: 0)
end
tc = teacher.communication_channels.first
Notification.where(name: ["Assignment Created", "Assignment Changed", "Assignment Due Date Changed"]).each do |n|
  NotificationPolicy.create!(communication_channel: tc, notification: n, frequency: "immediately")
end
NotificationPolicy.create!(communication_channel: s1.communication_channels.first, notification: Notification.find_by!(name: "Assignment Due Date Changed"), frequency: "daily")
NotificationPolicy.create!(communication_channel: s1.communication_channels.first, notification: Notification.find_by!(name: "Assignment Created"), frequency: "immediately")
puts({ root: root.id, course: course.id, pub: pub.id, draft: draft.id, unmuted: unmuted.id,
       teacher_p: teacher_p.id, s1_p: s1_p.id, s2_p: s2_p.id, outsider_p: outsider_p.id }.to_json)
