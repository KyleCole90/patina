# frozen_string_literal: true

# Seeds slot's test database with LTI fixtures for HTTP parity diffing and
# bidirectional signed-message differential verification.
# Outputs JSON describing IDs, tokens, and pre-signed artifacts on stdout.
require "json"
require "openssl"
require "base64"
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
sub = root.sub_accounts.create!(name: "LTI Sub", root_account: root)
course = Course.create!(account: sub, root_account: root, name: "LTI Course", workflow_state: "available")
other_course = Course.create!(account: root, root_account: root, name: "Other Course", workflow_state: "available")
group_cat = course.group_categories.create!(name: "LTI Groups")
group = group_cat.groups.create!(name: "Group One", context: course)

def make_user(name)
  u = User.create!(name: name)
  p = u.pseudonyms.create!(unique_id: "#{name.downcase.tr(' ', '_')}@example.com", account: Account.default)
  tok = u.access_tokens.create!(purpose: "lti_diff").full_token
  [u, p, tok]
end

admin, _ap, admin_tok = make_user("LTI Admin")
root.account_users.create!(user: admin)

teacher, _tp, teacher_tok = make_user("LTI Teacher")
course.enroll_teacher(teacher, enrollment_state: "active")

ta, _tap, ta_tok = make_user("LTI TA")
course.enroll_ta(ta, enrollment_state: "active")

designer, _dp, designer_tok = make_user("LTI Designer")
course.enroll_designer(designer, enrollment_state: "active")

student, student_pseudonym, student_tok = make_user("LTI Student")
course.enroll_student(student, enrollment_state: "active")
group.add_user(student)

non_admin, _nap, non_admin_tok = make_user("LTI NonAdmin")

outsider, _op, outsider_tok = make_user("LTI Outsider")
other_course.enroll_student(outsider, enrollment_state: "active")

# LTI 1.1 Course tool with multiple placements
course_tool = course.context_external_tools.create!(
  name: "Course Tool 1.1",
  consumer_key: "course_key",
  shared_secret: "course_secret",
  url: "https://tool.example.com/launch",
  description: "Course level LTI 1.1 tool",
  workflow_state: "public",
  settings: {
    "course_navigation" => {
      "enabled" => true,
      "text" => "Course Nav Tool",
      "visibility" => "public",
      "default" => "enabled",
    },
    "editor_button" => {
      "enabled" => true,
      "text" => "Course Editor Btn",
      "icon_url" => "https://tool.example.com/icon.png",
      "selection_width" => 600,
      "selection_height" => 400,
    },
    "assignment_selection" => {
      "enabled" => true,
      "text" => "Course Assign Sel",
      "url" => "https://tool.example.com/assign",
    },
    "custom_fields" => { "foo" => "bar", "env" => "test" },
  }
)

# LTI 1.1 Account tool with placements (including RCE favorite eligible editor_button)
account_tool = root.context_external_tools.create!(
  name: "Account Tool 1.1",
  consumer_key: "acct_key",
  shared_secret: "acct_secret",
  domain: "acct.example.com",
  url: "https://acct.example.com/launch",
  description: "Account level LTI 1.1 tool",
  workflow_state: "public",
  settings: {
    "account_navigation" => {
      "enabled" => true,
      "text" => "Account Nav Tool",
    },
    "course_navigation" => {
      "enabled" => true,
      "text" => "Inherited Course Nav",
      "visibility" => "admins",
    },
    "editor_button" => {
      "enabled" => true,
      "text" => "Account RCE Tool",
    },
    "global_navigation" => {
      "enabled" => true,
      "text" => "Global Tool",
    },
  }
)

# Tool Proxy (LTI 2) with security_contract for IMS & OriginalityReport services
product_family = Lti::ProductFamily.create!(
  vendor_code: "instructure_test",
  product_code: "plagiarism_tool",
  vendor_name: "Test Vendor",
  root_account: root
)

# Custom ToolConsumerProfile on a developer key
dk = DeveloperKey.create!(
  account: root,
  name: "LTI2 Dev Key",
  redirect_uri: "https://tool2.example.com/callback",
  workflow_state: "active"
)
tcp = Lti::ToolConsumerProfile.create!(
  developer_key: dk,
  services: Lti::OriginalityReportsApiController::SERVICE_DEFINITIONS +
            Lti::UsersApiController::SERVICE_DEFINITIONS +
            Lti::PlagiarismAssignmentsApiController::SERVICE_DEFINITIONS,
  capabilities: ["Canvas.placements.similarityDetection", "vnd.Canvas.OriginalityReport.url"]
)

security_contract = {
  "shared_secret" => "proxy_shared_secret_123",
  "tp_half_shared_secret" => "half1",
  "tool_service" => [
    {
      "@type" => "RestServiceProfile",
      "service" => "http://www.example.com/api/lti/accounts/#{root.id}/tool_consumer_profile/#{tcp.uuid}#vnd.Canvas.OriginalityReport",
      "action" => ["GET", "POST", "PUT"]
    },
    {
      "@type" => "RestServiceProfile",
      "service" => "http://www.example.com/api/lti/accounts/#{root.id}/tool_consumer_profile/#{tcp.uuid}#vnd.Canvas.Assignment",
      "action" => ["GET"]
    },
    {
      "@type" => "RestServiceProfile",
      "service" => "http://www.example.com/api/lti/accounts/#{root.id}/tool_consumer_profile/#{tcp.uuid}#vnd.Canvas.User",
      "action" => ["GET"]
    },
    {
      "@type" => "RestServiceProfile",
      "service" => "http://www.example.com/api/lti/accounts/#{root.id}/tool_consumer_profile/#{tcp.uuid}#vnd.Canvas.GroupIndex",
      "action" => ["GET"]
    },
    {
      "@type" => "RestServiceProfile",
      "service" => "http://www.example.com/api/lti/accounts/#{root.id}/tool_consumer_profile/#{tcp.uuid}#ToolProxy.item",
      "action" => ["GET"]
    },
    {
      "@type" => "RestServiceProfile",
      "service" => "http://www.example.com/api/lti/accounts/#{root.id}/tool_consumer_profile/#{tcp.uuid}#ToolProxy.collection",
      "action" => ["POST"]
    },
  ]
}

raw_tp_data = {
  "@context" => ["http://purl.imsglobal.org/ctx/lti/v2/ToolProxy"],
  "@type" => "ToolProxy",
  "lti_version" => "LTI-2p0",
  "tool_proxy_guid" => "tp-guid-active-001",
  "tool_consumer_profile" => "http://www.example.com/api/lti/accounts/#{root.id}/tool_consumer_profile/#{tcp.uuid}",
  "tool_profile" => {
    "lti_version" => "LTI-2p0",
    "product_instance" => {
      "guid" => "prod-inst-001",
      "product_info" => { "product_name" => { "default_value" => "Plagiarism Check" } }
    },
    "resource_handler" => []
  },
  "enabled_capability" => ["Security.splitSecret"],
  "security_contract" => security_contract
}

tool_proxy = Lti::ToolProxy.create!(
  context: root,
  guid: "tp-guid-active-001",
  shared_secret: "proxy_shared_secret_123",
  product_family: product_family,
  product_version: "1.0",
  lti_version: "LTI-2p0",
  workflow_state: "active",
  raw_data: raw_tp_data
)
Lti::ToolProxyBinding.create!(tool_proxy: tool_proxy, context: root, enabled: true)

# A second tool proxy with NO service grants (for security negative-control tests)
limited_tp = Lti::ToolProxy.create!(
  context: root,
  guid: "tp-guid-limited-002",
  shared_secret: "limited_secret_456",
  product_family: product_family,
  product_version: "1.0",
  lti_version: "LTI-2p0",
  workflow_state: "active",
  raw_data: raw_tp_data.merge("tool_proxy_guid" => "tp-guid-limited-002", "security_contract" => { "shared_secret" => "limited_secret_456", "tool_service" => [] })
)
Lti::ToolProxyBinding.create!(tool_proxy: limited_tp, context: root, enabled: true)

# A deleted/inactive tool proxy (for security negative-control tests)
disabled_tp = Lti::ToolProxy.create!(
  context: root,
  guid: "tp-guid-disabled-003",
  shared_secret: "disabled_secret_789",
  product_family: product_family,
  product_version: "1.0",
  lti_version: "LTI-2p0",
  workflow_state: "disabled",
  raw_data: raw_tp_data.merge("tool_proxy_guid" => "tp-guid-disabled-003")
)

# ResourceHandler + MessageHandler + ResourcePlacement on active tool_proxy
rh = tool_proxy.resources.create!(
  resource_type_code: "similarity_handler",
  name: "Similarity Tool"
)
mh = rh.message_handlers.create!(
  message_type: "basic-lti-launch-request",
  launch_path: "https://tool2.example.com/similarity",
  capabilities: ["Canvas.placements.similarityDetection"]
)
Lti::ResourcePlacement.create!(message_handler: mh, placement: "similarity_detection")

# Assignment + Submission + Attachment + OriginalityReport linked to tool_proxy
assignment = course.assignments.create!(
  title: "Essay 1",
  points_possible: 100,
  submission_types: "online_text_entry,online_upload",
  workflow_state: "published",
  lti_context_id: SecureRandom.uuid
)
AssignmentConfigurationToolLookup.create!(
  assignment: assignment,
  tool_id: mh.id,
  tool_type: "Lti::MessageHandler",
  tool_product_code: product_family.product_code,
  tool_vendor_code: product_family.vendor_code,
  tool_resource_type_code: rh.resource_type_code,
  subscription_id: "sub-001"
)

att = Attachment.create!(
  context: student,
  display_name: "essay.txt",
  filename: "essay.txt",
  content_type: "text/plain",
  uploaded_data: StringIO.new("Hello plagiarism world")
)
submission = assignment.submit_homework(student, submission_type: "online_upload", attachments: [att])

orig_report = OriginalityReport.create!(
  submission: submission,
  attachment: att,
  originality_score: 12.5,
  originality_report_url: "https://tool2.example.com/reports/1",
  workflow_state: "scored"
)
Lti::Link.create!(
  linkable: orig_report,
  resource_type_code: "similarity_handler",
  vendor_code: product_family.vendor_code,
  product_code: product_family.product_code,
  resource_url: "https://tool2.example.com/reports/1"
)

# JWT tokens minted by Rails for LTI 2 services
rails_tp_jwt = Lti::OAuth2::AccessToken.create_jwt(
  sub: tool_proxy.guid,
  aud: "www.example.com",
  reg_key: tool_proxy.guid
).to_s
rails_limited_jwt = Lti::OAuth2::AccessToken.create_jwt(
  sub: limited_tp.guid,
  aud: "www.example.com",
  reg_key: limited_tp.guid
).to_s
rails_disabled_jwt = Lti::OAuth2::AccessToken.create_jwt(
  sub: disabled_tp.guid,
  aud: "www.example.com",
  reg_key: disabled_tp.guid
).to_s
rails_devkey_jwt = Lti::OAuth2::AccessToken.create_jwt(
  sub: dk.global_id.to_s,
  aud: "www.example.com"
).to_s

# Client assertion JWT signed with tool_proxy.shared_secret for POST /api/lti/accounts/:id/authorize
client_assertion = JSON::JWT.new(
  sub: tool_proxy.guid,
  iss: "https://tool2.example.com",
  aud: "http://www.example.com/api/lti/accounts/#{root.id}/authorize",
  iat: Time.now.to_i,
  exp: Time.now.to_i + 300,
  jti: SecureRandom.uuid
).sign(tool_proxy.shared_secret, :HS256).to_s

bad_secret_assertion = JSON::JWT.new(
  sub: tool_proxy.guid,
  iss: "https://tool2.example.com",
  aud: "http://www.example.com/api/lti/accounts/#{root.id}/authorize",
  iat: Time.now.to_i,
  exp: Time.now.to_i + 300,
  jti: SecureRandom.uuid
).sign("wrong_secret", :HS256).to_s

# AnalyticsService & LogoutService tokens created by Rails
analytics_token = Lti::AnalyticsService.create_token(course_tool, student, course)
logout_token = Lti::LogoutService.create_token(course_tool, student_pseudonym)

puts JSON.generate({
  root_id: root.id,
  sub_id: sub.id,
  course_id: course.id,
  other_course_id: other_course.id,
  group_id: group.id,
  admin_id: admin.id,
  teacher_id: teacher.id,
  ta_id: ta.id,
  designer_id: designer.id,
  student_id: student.id,
  non_admin_id: non_admin.id,
  outsider_id: outsider.id,
  tokens: {
    admin: admin_tok,
    teacher: teacher_tok,
    ta: ta_tok,
    designer: designer_tok,
    student: student_tok,
    non_admin: non_admin_tok,
    outsider: outsider_tok,
  },
  course_tool_id: course_tool.id,
  course_tool_key: course_tool.consumer_key,
  course_tool_secret: course_tool.shared_secret,
  account_tool_id: account_tool.id,
  tool_proxy_id: tool_proxy.id,
  tool_proxy_guid: tool_proxy.guid,
  tool_proxy_secret: tool_proxy.shared_secret,
  tcp_uuid: tcp.uuid,
  assignment_id: assignment.id,
  submission_id: submission.id,
  attachment_id: att.id,
  originality_report_id: orig_report.id,
  rails_tp_jwt: rails_tp_jwt,
  rails_limited_jwt: rails_limited_jwt,
  rails_disabled_jwt: rails_disabled_jwt,
  rails_devkey_jwt: rails_devkey_jwt,
  client_assertion: client_assertion,
  bad_secret_assertion: bad_secret_assertion,
  analytics_token: analytics_token,
  logout_token: logout_token,
})
