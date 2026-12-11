# frozen_string_literal: true

# Seeds canvas_test_<SLOT> for Batch 2B gate 1:
# - GET /external_content/retrieve/oembed
# - GET /api/v1/support_helpers/asset_processor/submission_details (JSON + DOT)
# - POST /api/v1/support_helpers/asset_processor/bulk_resubmit
# - POST /api/v1/support_helpers/asset_processor_discussion/bulk_resubmit
# - POST /api/lti/asset_processors/:ap_id/notices/:student_id/attempts/:attempt
# - POST /api/lti/asset_processors/discussion_notices/:asg_id/:student_id/resubmit_all
# - GET/POST/PUT/DELETE tool_configurations_api
# - POST /{accounts,courses,groups}/:id/deep_linking_response
require "json"
require "openssl"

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
sa = Account.site_admin(force_create: true)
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
sa.account_users.create!(user: admin)
teacher, teacher_p = make_user(root, "Teacher One")
s1, s1_p = make_user(root, "Student One")
_outsider, outsider_p = make_user(root, "Out Sider")

term = root.enrollment_terms.create!(name: "Term One")
course = root.courses.create!(name: "B2B Course", workflow_state: "available", enrollment_term: term)
course.enroll_teacher(teacher, enrollment_state: "active")
course.enroll_student(s1, enrollment_state: "active")

gc = course.group_categories.create!(name: "B2B Cat")
group = course.groups.create!(name: "B2B Group", group_category: gc, workflow_state: "available")
group.add_user(s1)

# 1.1 tool for oembed_retrieve
oembed_tool = root.context_external_tools.create!(
  name: "OEmbed Tool", consumer_key: "oembed-key", shared_secret: "oembed-secret",
  url: "http://oembed.example.com/launch", workflow_state: "anonymous"
)

# RSA keypair for deep_linking_response JWT + LTI 1.3 registration
rsa_key = OpenSSL::PKey::RSA.new(2048)
pub_jwk = JSON::JWK.new(rsa_key.public_key).merge("alg" => "RS256", "use" => "sig")
config = {
  title: "B2B LTI13", description: "B2B", target_link_uri: "http://b2b.example.com/launch",
  oidc_initiation_url: "http://b2b.example.com/login", public_jwk: pub_jwk,
  redirect_uris: ["http://b2b.example.com/launch"], scopes: [], domain: "b2b.example.com", privacy_level: "public",
  launch_settings: { text: "B2B" }, placements: [{ placement: "link_selection", message_type: "LtiResourceLinkRequest" }]
}
reg = Lti::CreateRegistrationService.call(
  account: root, created_by: admin, registration_params: { name: "B2B LTI13" },
  configuration_params: config, overlay_params: {},
  developer_key_params: { is_lti_key: true, public_jwk: pub_jwk, name: "B2B LTI13", scopes: [] }
)
reg.deployments.first.context_controls.first.update!(available: true)
Lti::AccountBindingService.call(account: root, registration: reg, user: admin, workflow_state: :on)
tool13 = reg.deployments.first
dk13 = reg.developer_key

# Second manual registration for DELETE /tool_configuration
reg2 = Lti::CreateRegistrationService.call(
  account: root, created_by: admin, registration_params: { name: "B2B Del" },
  configuration_params: config, overlay_params: {},
  developer_key_params: { is_lti_key: true, public_jwk: pub_jwk, name: "B2B Del", scopes: [] }
)
Lti::AccountBindingService.call(account: root, registration: reg2, user: admin, workflow_state: :on)
dk_del = reg2.developer_key
plain_dk = DeveloperKey.create!(account: root, name: "Plain DK")

# Asset processor + submission + asset + report + notice handler
fixed = Time.utc(2026, 12, 1, 12, 0, 0)
asg = course.assignments.create!(title: "B2B Asg", points_possible: 10, submission_types: "online_text_entry", workflow_state: "published")
ext_asg = course.assignments.create!(title: "B2B Ext", points_possible: 10, submission_types: "external_tool", external_tool_tag_attributes: { url: tool13.url, content: tool13 }, workflow_state: "published")
empty_asg = course.assignments.create!(title: "B2B Empty", points_possible: 10, submission_types: "online_text_entry", workflow_state: "published")
disc_asg = course.assignments.create!(title: "B2B Disc Asg", points_possible: 10, submission_types: "discussion_topic", workflow_state: "published")
disc_topic = course.discussion_topics.create!(title: "B2B Graded Disc", assignment: disc_asg)
ungraded_topic = course.discussion_topics.create!(title: "B2B Ungraded Disc")

ap = Lti::AssetProcessor.create!(assignment: asg, context_external_tool: tool13, url: "http://b2b.example.com/ap", title: "AP1")
ap_ext = Lti::AssetProcessor.create!(assignment: ext_asg, context_external_tool: tool13, url: "http://b2b.example.com/ap2", title: "AP2")
sub = asg.submit_homework(s1, submission_type: "online_text_entry", body: "<p>hello</p>")
tool13.lti_notice_handlers.create!(notice_type: "LtiAssetProcessorSubmissionNotice", url: "http://b2b.example.com/pns", account: root, max_batch_size: 10)
ext_asg.submission_for_student(s1).save!
disc_asg.submission_for_student(s1).save!
asset = Lti::Asset.find_or_create_by!(submission: sub, submission_attempt: sub.attempt)
Lti::AssetReport.create!(
  asset: asset, asset_processor: ap, processing_progress: "Processed",
  report_type: "originality", title: "Rep", result: "10%", priority: 1, timestamp: fixed
)

# Pre-compute opaque ids so oembed_retrieve doesn't mutate user on first hit
Lti::V1p1::Asset.opaque_identifier_for(s1)
s1.reload
now = Time.utc(2026, 5, 4, 12, 0, 0).to_i
lti_iss = Canvas::Security.config["lti_iss"]
mk_oembed = lambda do |claims, secret = "oembed-secret"|
  JSON::JWT.new({
    iss: "oembed-key", sub: s1.lti_context_id, aud: lti_iss,
    iat: now, exp: now + 300, jti: SecureRandom.uuid,
    endpoint: "http://127.0.0.1:1/oembed", url: "http://example.com/photo.png"
  }.merge(claims)).sign(secret, :HS256).to_s
end

mk_dl_jwt = lambda do |items, extra = {}|
  JSON::JWT.new({
    iss: dk13.global_id.to_s, aud: lti_iss, iat: now, exp: now + 300, nonce: SecureRandom.uuid,
    "https://purl.imsglobal.org/spec/lti/claim/message_type" => "LtiDeepLinkingResponse",
    "https://purl.imsglobal.org/spec/lti/claim/version" => "1.3.0",
    "https://purl.imsglobal.org/spec/lti-dl/claim/content_items" => items,
  }.merge(extra)).sign(rsa_key, :RS256).to_s
end

dl_item = [{ "type" => "ltiResourceLink", "title" => "One Link", "url" => "http://b2b.example.com/item1" }]
dl_ap_items = [
  { "type" => "ltiAssetProcessor", "title" => "AP Item", "url" => "http://b2b.example.com/ap-item" },
  { "type" => "ltiResourceLink", "title" => "Ignored", "url" => "http://b2b.example.com/ig" },
]

Delayed::Job.delete_all

puts JSON.generate(
  root: root.id, course: course.id, group: group.id,
  asg: asg.id, ext_asg: ext_asg.id, empty_asg: empty_asg.id,
  disc_asg: disc_asg.id, disc_topic: disc_topic.id, ungraded_topic: ungraded_topic.id,
  ap: ap.id, ap_ext: ap_ext.id,
  dk13: dk13.id, dk13_g: dk13.global_id, dk_del: dk_del.id, plain_dk: plain_dk.id,
  oembed_ok: mk_oembed.call({}),
  oembed_bad_sig: mk_oembed.call({}, "wrong-secret"),
  oembed_expired: mk_oembed.call({ exp: now - 60 }),
  oembed_wrong_sub: mk_oembed.call({ sub: "other-user" }),
  oembed_bad_iss: mk_oembed.call({ iss: "no-such-key" }),
  dl_jwt_link: mk_dl_jwt.call(dl_item),
  dl_jwt_ap: mk_dl_jwt.call(dl_ap_items, { "https://purl.imsglobal.org/spec/lti-dl/claim/msg" => "hi" }),
  dl_jwt_expired: mk_dl_jwt.call(dl_item, { exp: now - 60 }),
  dl_data_link: Lti::DeepLinkingData.jwt_from(placement: "link_selection", content_item_id: "ci1"),
  dl_data_ap: Lti::DeepLinkingData.jwt_from(placement: "ActivityAssetProcessor", content_item_id: "ci2"),
  dl_data_asg: Lti::DeepLinkingData.jwt_from(placement: "assignment_selection", content_item_id: "ci3"),
  admin_p: admin_p.id, teacher_p: teacher_p.id, s1_p: s1_p.id, outsider_p: outsider_p.id,
  s1_id: s1.id, teacher_id: teacher.id, admin_id: admin.id
)
