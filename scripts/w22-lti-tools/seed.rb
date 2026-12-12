# frozen_string_literal: true

# Seeds canvas_test_<SLOT> for the wave 22 lti-tools gate 1.
# Prints one JSON line with the ids the cases use.
require "json"

conn = ActiveRecord::Base.connection
tables = conn.tables - %w[schema_migrations ar_internal_metadata switchman_shards]
non_empty = tables.select { |t| conn.select_value("SELECT 1 FROM #{conn.quote_table_name(t)} LIMIT 1") }
conn.execute("TRUNCATE #{non_empty.map { |t| conn.quote_table_name(t) }.join(", ")} RESTART IDENTITY CASCADE") unless non_empty.empty?
Rails.cache.clear
Account.clear_special_account_cache!(force: true)
Setting.reset_cache!
RequestStore.clear!

Auditors::ActiveRecord::Partitioner::AUDITOR_CLASSES.each do |cls|
  CanvasPartman::PartitionManager.create(cls).create_partition(Time.utc(2026, 5, 4), graceful: true)
end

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

admin, admin_p = make_user(root, "Admin One")
root.account_users.create!(user: admin)
teacher, teacher_p = make_user(root, "Teacher One")
s1, s1_p = make_user(root, "Student One")
_outsider, outsider_p = make_user(root, "Out Sider")
term = root.enrollment_terms.create!(name: "Term One")
course = root.courses.create!(name: "Course One", workflow_state: "available", enrollment_term: term)
course.enroll_teacher(teacher, enrollment_state: "active")
course.enroll_student(s1, enrollment_state: "active")

sa, sa_p = make_user(root, "Site Admin")
Account.site_admin.account_users.create!(user: sa)

# developer keys
default_key = DeveloperKey.default
DeveloperKeyAccountBinding.create!(account: root, developer_key: default_key, workflow_state: "on")
key = DeveloperKey.create!(name: "Api Key", account: root, scopes: ["url:GET|/api/v1/courses", "url:GET|/api/v1/users/:id"], require_scopes: true)
t1 = AccessToken.create!(user: s1, developer_key: key, purpose: "mine", scopes: ["url:GET|/api/v1/courses"])
t2 = AccessToken.create!(user: teacher, developer_key: key, scopes: ["url:GET|/api/v1/users/:id"])
t2.update_column(:purpose, nil)
key2 = DeveloperKey.create!(name: "Inactive Key", account: root)
key2.update!(workflow_state: "inactive")
key3 = DeveloperKey.create!(name: nil, account: root, scopes: ["url:GET|/api/v1/courses"], require_scopes: true)
t3 = AccessToken.create!(user: s1, developer_key: key3, purpose: "p3", scopes: ["url:GET|/api/v1/courses"])
t3.update_column(:purpose, nil)

# TII LTI 2 tool proxies (asset processor migrations)
sub = root.sub_accounts.create!(name: "Sub One")
sub2 = root.sub_accounts.create!(name: "Sub Two")
sub_course = sub2.courses.create!(name: "Sub Course", workflow_state: "available")
pf = Lti::ProductFamily.create!(vendor_code: "turnitin.com", product_code: "turnitin-lti", vendor_name: "TurnItIn",
                                vendor_description: "TurnItIn LTI", website: "http://www.turnitin.com/",
                                vendor_email: "support@turnitin.com", root_account: root)
[sub, sub_course].each do |ctx|
  tp = Lti::ToolProxy.create!(context: ctx, guid: SecureRandom.uuid, shared_secret: "s", product_version: "1.0",
                              lti_version: "LTI-2p0", product_family: pf, workflow_state: "active",
                              raw_data: { enabled_capability: [] })
  Lti::ToolProxyBinding.create!(context: ctx, tool_proxy: tp, enabled: true)
end
Progress.create!(context: sub, tag: "lti_tii_ap_migration", workflow_state: "completed", completion: 100.0,
                 results: { migration_report_url: "http://r/1" })
Progress.create!(context: root, tag: "lti_tii_ap_migration_coordinator", workflow_state: "completed",
                 results: { consolidated_report_url: "http://r/c" })
root.enable_feature!(:lti_asset_processor_tii_migration)
sub2_teacher, sub2_teacher_p = make_user(root, "Sub Admin")
sub2.account_users.create!(user: sub2_teacher)

Delayed::Job.delete_all

puts JSON.generate(
  root: root.id, course: course.id, default_key: default_key.id, key: key.id, key2: key2.id, key3: key3.id,
  site_admin: Account.site_admin.id, sub: sub.id, sub2: sub2.id, sub2_admin_p: sub2_teacher_p.id,
  admin_p: admin_p.id, sa_p: sa_p.id, teacher_p: teacher_p.id, s1_p: s1_p.id, outsider_p: outsider_p.id
)
