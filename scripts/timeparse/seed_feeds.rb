# frozen_string_literal: true

# Gate 1 seed for the Atom feeds in non-UTC zones. root has no default zone;
# root2 defaults to America/New_York. Viewers: a UTC user and an Auckland user.
# Content is timestamped on both sides of a UTC day boundary.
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
root2 = Account.create!(name: "Root Two", default_time_zone: "America/New_York")

def make_user(acct, name, tz = nil)
  u = User.create!(name:, workflow_state: "registered", time_zone: tz)
  p = u.pseudonyms.create!(account: acct, unique_id: "#{name.downcase.tr(" ", ".")}@example.com", password: "password123", password_confirmation: "password123")
  [u, p]
end

out = { root: root.id, root2: root2.id }
[[root, "r1"], [root2, "r2"]].each do |acct, tag|
  teacher, tp = make_user(acct, "Teacher #{tag}")
  student, sp = make_user(acct, "Student #{tag}")
  tzu, tzp = make_user(acct, "Auckland #{tag}", "Pacific/Auckland")
  course = acct.courses.create!(name: "Course #{tag}", workflow_state: "available")
  course.enroll_teacher(teacher, enrollment_state: "active")
  se = course.enroll_student(student, enrollment_state: "active")
  course.enroll_student(tzu, enrollment_state: "active")
  t1 = Time.utc(2026, 3, 8, 3, 30)
  t2 = Time.utc(2026, 11, 1, 23, 45)
  ann = course.announcements.create!(title: "Ann #{tag}", message: "hello", user: teacher)
  ann.update_columns(created_at: t1, updated_at: t2, posted_at: t1)
  topic = course.discussion_topics.create!(title: "Topic #{tag}", message: "talk", user: teacher)
  topic.update_columns(created_at: t2, updated_at: t1)
  entry = topic.discussion_entries.create!(message: "reply", user: student)
  entry.update_columns(created_at: t1, updated_at: t2)
  group = course.groups.create!(name: "Group #{tag}")
  gm = group.add_user(student, "accepted")
  ev = group.calendar_events.create!(title: "Ev #{tag}", start_at: Time.utc(2026, 3, 8, 6, 30), end_at: Time.utc(2026, 3, 8, 7, 30))
  ev.update_columns(created_at: t1, updated_at: t2)
  wp = group.wiki_pages.create!(title: "Page #{tag}", body: "body")
  wp.update_columns(created_at: t2, updated_at: t1)
  conv = teacher.initiate_conversation([student])
  msg = conv.add_message("hi there")
  msg.update_columns(created_at: t1)
  out.merge!("#{tag}_t_p" => tp.id, "#{tag}_s_p" => sp.id, "#{tag}_tz_p" => tzp.id, "#{tag}_enr" => se.uuid,
             "#{tag}_gm" => gm.uuid, "#{tag}_group" => group.uuid, "#{tag}_topic" => topic.id,
             "#{tag}_teacher_uuid" => teacher.uuid, "#{tag}_student_uuid" => student.uuid)
end
puts out.to_json
