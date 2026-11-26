# Runs under `rails runner` (test env) for http_diff_originality_attempt.py.
require "json"
require Rails.root.join("spec/support/test_database_utils").to_s

conn = ActiveRecord::Base.connection
probe = TestDatabaseUtils.send(:get_table_names, conn).map do |t|
  "SELECT #{conn.quote(t)} WHERE EXISTS (SELECT 1 FROM #{conn.quote_table_name(t)})"
end
dirty = conn.select_values(probe.join(" UNION ALL "))
conn.transaction do
  conn.execute("SET LOCAL session_replication_role = replica")
  dirty.each { |t| conn.execute("DELETE FROM #{conn.quote_table_name(t)}") }
end
Account.ensure_dummy_root_account
Rails.cache.clear
LocalCache.reset
MultiCache.reset
Setting.reset_cache!
Account.clear_special_account_cache!(force: true)

root = Account.default
course = Course.create!(name: "Orig Course", course_code: "OR1", account: root, workflow_state: "available")
student = User.create!(name: "Student")
course.enroll_user(student, "StudentEnrollment", enrollment_state: "active")

pf = Lti::ProductFamily.create!(vendor_code: "v1", product_code: "p1", vendor_name: "V", root_account: root)
rsp = IMS::LTI::Models::RestServiceProfile.new(
  service: "http://example.com/endpoint#vnd.Canvas.OriginalityReport",
  action: %w[get put delete post]
)
ims_tp = IMS::LTI::Models::ToolProxy.new
ims_tp.security_contract = IMS::LTI::Models::SecurityContract.new(tool_service: rsp)
tp = Lti::ToolProxy.create!(
  context: root,
  guid: SecureRandom.uuid,
  shared_secret: "abc",
  product_family: pf,
  product_version: "1",
  workflow_state: "active",
  raw_data: ims_tp.as_json,
  lti_version: "1"
)
Lti::ToolProxyBinding.create!(context: root, tool_proxy: tp, enabled: true)
rh = Lti::ResourceHandler.create!(tool_proxy: tp, name: "Orig", resource_type_code: "orig")
mh = Lti::MessageHandler.create!(resource_handler: rh, message_type: "basic-lti-launch-request", launch_path: "http://example.com/orig")

# Unassociated tool proxy for refusal test
pf2 = Lti::ProductFamily.create!(vendor_code: "v2", product_code: "p2", vendor_name: "V2", root_account: root)
tp2 = Lti::ToolProxy.create!(
  context: root,
  guid: SecureRandom.uuid,
  shared_secret: "def",
  product_family: pf2,
  product_version: "1",
  workflow_state: "active",
  raw_data: ims_tp.as_json,
  lti_version: "1"
)
Lti::ToolProxyBinding.create!(context: root, tool_proxy: tp2, enabled: true)

a1 = course.assignments.create!(title: "Essay Rails", submission_types: "online_text_entry", points_possible: 10, workflow_state: "published")
AssignmentConfigurationToolLookup.create!(
  assignment: a1,
  context_type: "Account",
  tool_type: "Lti::MessageHandler",
  tool_vendor_code: pf.vendor_code,
  tool_product_code: pf.product_code,
  tool_resource_type_code: rh.resource_type_code
)
sub1 = a1.submit_homework(student, submission_type: "online_text_entry", body: "attempt 1")
sleep 0.02
a1.submit_homework(student, submission_type: "online_text_entry", body: "attempt 2")

a2 = course.assignments.create!(title: "Essay Rust", submission_types: "online_text_entry", points_possible: 10, workflow_state: "published")
AssignmentConfigurationToolLookup.create!(
  assignment: a2,
  context_type: "Account",
  tool_type: "Lti::MessageHandler",
  tool_vendor_code: pf.vendor_code,
  tool_product_code: pf.product_code,
  tool_resource_type_code: rh.resource_type_code
)
sub2 = a2.submit_homework(student, submission_type: "online_text_entry", body: "attempt 1")
sleep 0.02
a2.submit_homework(student, submission_type: "online_text_entry", body: "attempt 2")

# Make both submissions have identical version timestamps so responses match byte-for-byte
v1_1 = sub1.versions.find { |v| v.model.attempt == 1 }.model.submitted_at
v2_1 = sub2.versions.find { |v| v.model.attempt == 1 }.model.submitted_at

jwt_ok = Lti::OAuth2::AccessToken.create_jwt(aud: ["www.example.com"], sub: tp.guid)
jwt_bad = Lti::OAuth2::AccessToken.create_jwt(aud: ["www.example.com"], sub: tp2.guid)

puts({
  root_id: root.id,
  a_rails: a1.id,
  s_rails: sub1.id,
  a_rust: a2.id,
  s_rust: sub2.id,
  jwt_ok:,
  jwt_bad:,
  v1_ts: v1_1.iso8601,
  v2_ts: v2_1.iso8601
}.to_json)
