# frozen_string_literal: true

# Seeds canvas_test_<SLOT> for Batch 2A HTML/session routes:
# - GET /accounts/:account_id/developer_keys/:key_id
# - GET /asset_processors/:asset_processor_id/launch
# - POST /test/mock_lti/subscription_handler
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
root.enable_feature!(:lti_asset_processor)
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
course = root.courses.create!(name: "B2A Course", workflow_state: "available", enrollment_term: term)
course.enroll_teacher(teacher, enrollment_state: "active")
course.enroll_student(s1, enrollment_state: "active")

dk = DeveloperKey.create!(account: root, name: "B2A Key", redirect_uris: ["http://ap.example.com/launch"], is_lti_key: true, oidc_initiation_url: "http://ap.example.com/login", public_jwk_url: "http://ap.example.com/jwks")
config = {
  title: "B2A AP Tool", description: "AP", target_link_uri: "http://ap.example.com/launch",
  oidc_initiation_url: "http://ap.example.com/login", public_jwk_url: "http://ap.example.com/jwks",
  redirect_uris: ["http://ap.example.com/launch"], scopes: [], domain: "ap.example.com", privacy_level: "public",
  launch_settings: { text: "AP" }, placements: [{ placement: "link_selection", message_type: "LtiResourceLinkRequest" }]
}
reg = Lti::CreateRegistrationService.call(
  account: root, created_by: admin, registration_params: { name: "B2A AP Tool" },
  configuration_params: config, overlay_params: {},
  developer_key_params: { is_lti_key: true, public_jwk_url: "http://ap.example.com/jwks", name: "B2A AP Tool", scopes: [] }
)
reg.deployments.first.context_controls.first.update!(available: true)
Lti::AccountBindingService.call(account: root, registration: reg, user: admin, workflow_state: :on)
tool = reg.deployments.first

asg = course.assignments.create!(title: "AP Asg", points_possible: 10, submission_types: "online_text_entry", workflow_state: "published")
ap = Lti::AssetProcessor.create!(assignment: asg, context_external_tool: tool, url: "http://ap.example.com/settings", title: "AP Settings")

[course, root].each { |c| c.update_columns(lti_context_id: nil) }
Delayed::Job.delete_all

puts JSON.generate(
  root: root.id, course: course.id, dk: dk.id, ap: ap.id,
  admin_p: admin_p.id, teacher_p: teacher_p.id, s1_p: s1_p.id, outsider_p: outsider_p.id,
  s1_id: s1.id, teacher_id: teacher.id, admin_id: admin.id
)
