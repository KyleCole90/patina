# frozen_string_literal: true

# Gate 1 seed for w25 lti (slot 14): asset processors with notice handlers
# on a text/upload assignment and on graded discussions, for the submit,
# entry and bulk resubmit notifiers and the discussion EULA ENV.
require "json"
root = Account.default
tag = SecureRandom.hex(3)
mk = lambda do |n|
  u = User.create!(name: "w25 #{n}", short_name: "w25 #{n}", sortable_name: "#{n}, w25", workflow_state: "registered")
  p = u.pseudonyms.create!(unique_id: "w25lti#{n}#{tag}@example.com", account: root)
  [u, p]
end
admin, admin_p = mk.("admin")
root.account_users.create!(user: admin)
Account.site_admin.account_users.create!(user: admin)
t, tp = mk.("teacher")
s, sp = mk.("student")
s2, s2p = mk.("student2")
root.enable_feature!(:lti_asset_processor)
root.enable_feature!(:lti_asset_processor_discussions)
c = Course.create!(name: "w25 assets", account: root, workflow_state: "available")
c.enroll_teacher(t, enrollment_state: "active")
c.enroll_student(s, enrollment_state: "active")
c.enroll_student(s2, enrollment_state: "active")
c.enable_feature!(:restore_discussion_entry)

eula = "https://purl.imsglobal.org/spec/lti/scope/eula/user"
scopes = ["https://purl.imsglobal.org/spec/lti/scope/noticehandlers", eula]
config = { title: "w25 ap", description: "w25", target_link_uri: "https://ap.example/launch",
           oidc_initiation_url: "https://ap.example/login", public_jwk_url: "https://ap.example/jwks",
           redirect_uris: ["https://ap.example/launch"], scopes:, domain: "ap.example", privacy_level: "public",
           placements: [{ placement: "ActivityAssetProcessor", message_type: "LtiDeepLinkingRequest" }] }
reg = Lti::CreateRegistrationService.call(account: root, created_by: admin, registration_params: { name: "w25 #{tag}" },
                                          configuration_params: config, overlay_params: {},
                                          developer_key_params: { is_lti_key: true, public_jwk_url: "https://ap.example/jwks", name: "w25 #{tag}", scopes: })
Lti::AccountBindingService.call(account: root, registration: reg, user: admin, workflow_state: :on)
tool = reg.deployments.first
tool.context_controls.first&.update!(available: true)
tool.settings[:message_settings] = [{ type: "LtiEulaRequest", enabled: true, target_link_uri: "https://ap.example/eula" }]
tool.save!

ap_for = ->(a) { Lti::AssetProcessor.create!(assignment: a, context_external_tool: tool, url: "https://ap.example/ap", title: "AP") }
text = c.assignments.create!(title: "Essay", submission_types: "online_text_entry,online_upload", points_possible: 10, workflow_state: "published")
ap_for.(text)
prev = c.assignments.create!(title: "Earlier", submission_types: "online_text_entry", points_possible: 10, workflow_state: "published")
ap_for.(prev)
prev.submit_homework(s, submission_type: "online_text_entry", body: "<p>earlier</p>")
prev.submit_homework(s2, submission_type: "online_text_entry", body: "<p>earlier two</p>")
plain = c.assignments.create!(title: "No AP", submission_types: "online_text_entry", points_possible: 10, workflow_state: "published")

file = Tempfile.new(["essay", ".txt"])
file.write("an uploaded essay #{tag}")
file.rewind
att = s.attachments.create!(folder: s.submissions_folder(c), uploaded_data: ActionDispatch::Http::UploadedFile.new(tempfile: file, filename: "essay.txt", type: "text/plain"))

graded = lambda do |title|
  a = c.assignments.create!(title:, submission_types: "discussion_topic", points_possible: 5, workflow_state: "published")
  ap_for.(a)
  a.discussion_topic
end
topic = graded.("Talk")
e1 = topic.discussion_entries.create!(user: s, message: "<p>first</p>")
e2 = topic.discussion_entries.create!(user: s, message: "<p>second</p>")
gone = topic.discussion_entries.create!(user: s, message: "<p>gone</p>")
gone.editor = s
gone.destroy
fresh = graded.("Fresh")
# AGS scores that submit text to an assignment with a processor
ags = c.assignments.create!(title: "AGS", submission_types: "external_tool", points_possible: 10, workflow_state: "published",
                            external_tool_tag_attributes: { url: tool.url, content: tool })
ap_for.(ags)
ags.send(:update_line_items, tool) if ags.line_items.empty?
now = Time.zone.parse("2026-05-04T11:00:00Z").to_i
ags_tok = Canvas::Security.create_jwt({ iss: Canvas::Security.config["lti_iss"], sub: reg.developer_key.global_id,
                                        aud: "http://www.example.com/login/oauth2/token", iat: now, exp: now + 36_000, jti: SecureRandom.uuid,
                                        scopes: "https://purl.imsglobal.org/spec/lti-ags/scope/score" })
Lti::Asset.delete_all
if ENV["CASESET"] == "linked"
  # Replacing a tool preserves its resource link and first line item.
  linked = {}
  %w[online_quiz discussion_topic peer wiki_page].each do |kind|
    assignment = c.assignments.create!(title: kind, submission_types: "external_tool", points_possible: 10, workflow_state: "published",
                                       external_tool_tag_attributes: { url: tool.url, content: tool })
    assignment.send(:update_line_items, tool) if assignment.line_items.empty?
    linked[kind] = assignment.reload.line_items.first.id
    assignment.external_tool_tag.destroy!
    if kind == "peer"
      assignment.reload.update!(submission_types: "online_text_entry", peer_reviews: true)
    else
      c.update!(conditional_release: true) if kind == "wiki_page"
      assignment.reload.update!(submission_types: kind)
    end
  end
  li_tok = Canvas::Security.create_jwt({ iss: Canvas::Security.config["lti_iss"], sub: reg.developer_key.global_id,
                                        aud: "http://www.example.com/login/oauth2/token", iat: now, exp: now + 36_000, jti: SecureRandom.uuid,
                                        scopes: "https://purl.imsglobal.org/spec/lti-ags/scope/lineitem" })
end
# notify_h: with handlers each notice is built and signed (no key here)
if ENV["CASESET"] == "signed"
  Setting.set("dynamic_settings:store/canvas/lti-keys/jwk-present.json", CanvasSecurity::KeyStorage.new_key)
  DynamicSettings.reset_cache!
  jwk = Lti::KeyStorage.present_key.slice("n", "e", "kid")
  token = Canvas::Security.create_jwt({ iss: Canvas::Security.config["lti_iss"], sub: reg.developer_key.global_id,
                                        aud: "http://www.example.com/login/oauth2/token", iat: now, exp: now + 36_000,
                                        jti: SecureRandom.uuid, scopes: scopes.first })
end
if %w[notify_h signed].include?(ENV["CASESET"])
  %w[LtiAssetProcessorSubmissionNotice LtiAssetProcessorContributionNotice].each do |n|
    Lti::NoticeHandler.create!(context_external_tool: tool, notice_type: n, url: "https://ap.example/notice/#{n}", account: root)
  end
end

if ENV["CASESET"] == "linked"
  root.enable_feature!(:quizzes_next)
  c.enable_feature!(:quizzes_next)
  tool.update_columns(tool_id: "Quizzes 2")
  # Discussion submissions keep the tool's webhook metadata, but neither
  # Turnitin nor VeriCite accepts discussion_topic as a submission type.
  Account.site_admin.enable_feature!(:discussion_checkpoints)
  ck = DiscussionTopic.create_graded_topic!(course: c, title: "Checkpoints")
  Checkpoints::DiscussionCheckpointCreatorService.call(discussion_topic: ck, checkpoint_label: CheckpointLabels::REPLY_TO_TOPIC,
                                                      dates: [{ type: "everyone", due_at: 2.days.from_now }], points_possible: 6)
  Checkpoints::DiscussionCheckpointCreatorService.call(discussion_topic: ck, checkpoint_label: CheckpointLabels::REPLY_TO_ENTRY,
                                                      dates: [{ type: "everyone", due_at: 2.days.from_now }], points_possible: 7, replies_required: 2)
  family = Lti::ProductFamily.create!(vendor_code: "test", product_code: "lookup-#{tag}", vendor_name: "Lookup", root_account: root)
  guid = SecureRandom.uuid
  proxy = Lti::ToolProxy.create!(context: root, guid:, shared_secret: "test", product_family: family, product_version: "1",
                                 workflow_state: "active", lti_version: "LTI-2p0",
                                 raw_data: { "tool_proxy_guid" => guid, "security_contract" => { "tool_service" => [] } })
  Lti::ToolProxyBinding.create!(tool_proxy: proxy, context: root, enabled: true)
  handler = proxy.resources.create!(resource_type_code: "lookup", name: "Check")
  handler.message_handlers.create!(tool_proxy_id: proxy.id, message_type: "basic-lti-launch-request", launch_path: "https://tool.example.org/check",
                                   capabilities: ["Canvas.placements.similarityDetection"])
  [fresh.assignment, *ck.reload.assignment.sub_assignments].each do |assignment|
    assignment.update_columns(turnitin_enabled: true)
    AssignmentConfigurationToolLookup.create!(assignment:, context_type: "Account", tool_type: "Lti::MessageHandler",
                                              tool_vendor_code: family.vendor_code, tool_product_code: family.product_code,
                                              tool_resource_type_code: handler.resource_type_code)
  end
  DiscussionTopic::MaterializedView.for(ck)
end

puts JSON.generate(checkpoint: ck&.id, linked:, li_tok:, jwk:, token:, root: root.id, admin_p: admin_p.id, t_p: tp.id, s_p: sp.id, s2_p: s2p.id, c: c.id, tool: tool.id,
                   text: text.id, prev: prev.id, plain: plain.id, att: att.id, topic: topic.id, fresh: fresh.id,
                   e1: e1.id, e2: e2.id, gone: gone.id, line_item: ags.reload.line_items.first.id, ags_tok:, s_lti: s.reload.lti_id)
