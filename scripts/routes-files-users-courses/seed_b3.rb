# Frozen-clock seed for Batch 3 Atom public_feed Gate 1 parity tests.
require "json"

conn = ActiveRecord::Base.connection
tables = conn.tables - %w[schema_migrations ar_internal_metadata switchman_shards]
non_empty = tables.select { |t| conn.select_value("SELECT 1 FROM #{conn.quote_table_name(t)} LIMIT 1") }
conn.execute("TRUNCATE #{non_empty.map { |t| conn.quote_table_name(t) }.join(", ")} RESTART IDENTITY CASCADE") unless non_empty.empty?
Rails.cache.clear
Account.clear_special_account_cache!(force: true)
Setting.reset_cache!
RequestStore.clear!

root = Account.default(force_create: true)
Account.site_admin(force_create: true)
root.update!(default_time_zone: "UTC")
Account.clear_special_account_cache!(force: true)

def make_user(root, name)
  u = User.create!(name:, workflow_state: "registered")
  p = u.pseudonyms.create!(account: root, unique_id: "#{name.downcase.tr(" ", ".")}@example.com", password: "password123", password_confirmation: "password123")
  u.communication_channels.create!(path: p.unique_id, path_type: "email", workflow_state: "active")
  [u, p]
end

teacher, teacher_p = make_user(root, "Teacher One")
s1, s1_p = make_user(root, "Student One")

course = root.courses.create!(name: "Feed Course", course_code: "FC101", workflow_state: "available")
e_t = course.enroll_teacher(teacher, enrollment_state: "active")
e_s1 = course.enroll_student(s1, enrollment_state: "active")

group = course.groups.create!(name: "Feed Team", group_category: course.group_categories.create!(name: "Teams"))
gm_s1 = group.add_user(s1, "accepted")

topic = course.discussion_topics.create!(title: "Feed Topic", message: "<p>Hello feed</p>", user: teacher)
topic.discussion_entries.create!(user: s1, message: "Feed reply")
grp_topic = group.discussion_topics.create!(title: "Group Feed Topic", message: "<p>Grp feed</p>", user: s1)
grp_topic.discussion_entries.create!(user: s1, message: "Group feed reply")

puts({
  root: root.id,
  teacher_p: teacher_p.id, s1_p: s1_p.id,
  e_s1_uuid: e_s1.uuid, e_teacher_uuid: e_t.uuid,
  gm_s1_uuid: gm_s1.uuid, s1_uuid: s1.uuid,
  topic: topic.id, grp_topic: grp_topic.id,
}.to_json)
