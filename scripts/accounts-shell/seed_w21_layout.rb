# frozen_string_literal: true

# Seeds canvas_test_<SLOT> for Wave 21 layout settings:
# deferred_js_bundles, non-numeric rce_auto_save_max_age_ms, custom brand favicons.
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
bc = BrandConfig.create!(variables: {
  "ic-brand-favicon" => "https://example.com/custom.ico",
  "ic-brand-apple-touch-icon" => "/custom-apple.png"
})
root.update!(default_time_zone: "UTC", brand_config_md5: bc.md5)
Setting.set("deferred_js_bundles", "*,!navigation_header")
Setting.set("rce_auto_save_max_age_ms", "12345abc")
Account.clear_special_account_cache!(force: true)
DeveloperKey.instance_variable_set(:@special_keys, {})

def make_user(root, name)
  u = User.create!(name:, workflow_state: "registered")
  p = u.pseudonyms.create!(account: root, unique_id: "#{name.downcase.tr(" ", ".")}@example.com", password: "password123", password_confirmation: "password123")
  u.communication_channels.create!(path: p.unique_id, path_type: "email", workflow_state: "active")
  [u, p.id]
end

out = { root: root.id }
admin, out[:admin_p] = make_user(root, "Admin One")
root.account_users.create!(user: admin)
teacher, out[:teacher_p] = make_user(root, "Teacher One")
student, out[:student_p] = make_user(root, "Student One")

c = root.courses.create!(name: "Layout Course", workflow_state: "available")
out[:course] = c.id
c.enroll_teacher(teacher, enrollment_state: "active")
c.enroll_student(student, enrollment_state: "active")

puts out.to_json
