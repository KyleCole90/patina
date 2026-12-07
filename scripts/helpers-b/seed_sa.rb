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

# Site Admin pages (`AccountShell::load_or_site_admin`).
sa = Account.site_admin
out[:sa] = sa.id
sa_admin, out[:sa_admin_p] = make_user(root, "Site Admin")
sa.account_users.create!(user: sa_admin)
out[:sa_admin_p] = out[:sa_admin_p].id
role = custom_role = sa.roles.create!(name: "Limited Admin", base_role_type: "AccountMembership")
limited, out[:limited_p] = make_user(root, "Limited Admin")
sa.account_users.create!(user: limited, role:)
out[:limited_p] = out[:limited_p].id
perms, out[:perms_p] = make_user(root, "Perms Admin")
prole = sa.roles.create!(name: "Perms Admin", base_role_type: "AccountMembership")
sa.account_users.create!(user: perms, role: prole)
%i[manage_role_overrides manage_account_settings view_statistics read_reports allow_course_admin_actions read_course_list read_roster].each do |p|
  sa.role_overrides.create!(permission: p.to_s, role: prole, enabled: true)
end
out[:perms_p] = out[:perms_p].id
c = root.courses.create!(name: "Some Course", workflow_state: "available")
c.enroll_student(student, enrollment_state: "active")
puts out.to_json
