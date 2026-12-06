# frozen_string_literal: true

# Seeds canvas_test_<SLOT> for the helpers-misc module item url cases.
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
teacher, tp = make_user(root, "Teacher One")
s1, s1p = make_user(root, "Student One")
out.merge!(teacher_p: tp.id, s1_p: s1p.id)
course = root.courses.create!(name: "Url Course", workflow_state: "available")
course.enroll_teacher(teacher, enrollment_state: "active")
course.enroll_student(s1, enrollment_state: "active")
mod = course.context_modules.create!(name: "M1")
link = mod.add_item(type: "external_url", url: "http://old.example.com/x", title: "Old Link")
mod.add_item(type: "context_module_sub_header", title: "Header")
out.merge!(course: course.id, module: mod.id, link: link.id)
puts out.to_json
