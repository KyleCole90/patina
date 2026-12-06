# frozen_string_literal: true

# Seeds canvas_test_<SLOT> for helpers-misc Gate 1.
# Prints one JSON line with ids and access tokens.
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
DeveloperKey.instance_variable_set(:@special_keys, {})

def make_user(root, name)
  u = User.create!(name:, workflow_state: "registered")
  p = u.pseudonyms.create!(account: root, unique_id: "#{name.downcase.tr(" ", ".")}@example.com", password: "password123", password_confirmation: "password123")
  u.communication_channels.create!(path: p.unique_id, path_type: "email", workflow_state: "active")
  [u, p]
end

out = { root: root.id }
admin, out[:admin_p] = make_user(root, "Admin One")
root.account_users.create!(user: admin)
teacher, out[:teacher_p] = make_user(root, "Teacher One")
student, out[:student_p] = make_user(root, "Student One")
out[:admin_p] = out[:admin_p].id
out[:teacher_p] = out[:teacher_p].id
out[:student_p] = out[:student_p].id
out[:admin_token] = admin.access_tokens.create!(purpose: "gate").full_token
out[:teacher_token] = teacher.access_tokens.create!(purpose: "gate").full_token
out[:student_token] = student.access_tokens.create!(purpose: "gate").full_token

live = root.courses.create!(name: "Live Course", workflow_state: "available")
live.enroll_teacher(teacher, enrollment_state: "active")
live.enroll_student(student, enrollment_state: "active")
out[:live] = live.id

gone = root.courses.create!(name: "Gone Course", workflow_state: "available")
gone.enroll_teacher(teacher, enrollment_state: "active")
gone.enroll_student(student, enrollment_state: "active")
gone.wiki_pages.create!(title: "Foo Page", body: "x")
topic = gone.discussion_topics.create!(title: "T", message: "m", user: teacher)
out[:gone_entry] = topic.discussion_entries.create!(message: "e", user: teacher).id
gone.destroy
out[:gone] = gone.id

gone_group = live.groups.create!(name: "Gone Group")
gone_group.destroy
out[:gone_group] = gone_group.id

puts out.to_json
