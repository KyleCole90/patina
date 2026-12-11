# frozen_string_literal: true

# Seeds canvas_test_$SLOT for Batch 2A Advantage/API gate 1:
# - PUT /api/lti/asset_processor_eulas/:tool_id/deployment
# - GET /api/lti/courses/:course_id/tool_consumer_profile(/:id)
# - GET /api/lti/groups/:group_id/names_and_roles
# - POST /api/lti/accounts/:account_id/external_tools (locked/missing/unauth)
# - DELETE /api/lti/accounts/:account_id/external_tools/:tool_id
require "json"
tag = SecureRandom.hex(4)
now = Time.now.to_i
nrps = TokenScopes::LTI_NRPS_V2_SCOPE
eula_dep = TokenScopes::LTI_EULA_DEPLOYMENT_SCOPE
aet = [
  TokenScopes::LTI_LIST_ACCOUNT_EXTERNAL_TOOLS_SCOPE,
  TokenScopes::LTI_SHOW_ACCOUNT_EXTERNAL_TOOLS_SCOPE,
  TokenScopes::LTI_CREATE_ACCOUNT_EXTERNAL_TOOLS_SCOPE,
  TokenScopes::LTI_DESTROY_ACCOUNT_EXTERNAL_TOOLS_SCOPE,
]
scopes = [nrps, eula_dep, *aet]
Account.default.enable_feature!(:lti_asset_processor)
Account.default.enable_feature!(:lock_lti_registrations)
[["courses", 1000], ["groups", 2000], ["context_external_tools", 3000], ["developer_keys", 4000], ["lti_registrations", 5000]].each do |tbl, floor|
  seq = ActiveRecord::Base.connection.select_value("SELECT pg_get_serial_sequence('public.#{tbl}', 'id')")
  next unless seq
  cur = ActiveRecord::Base.connection.select_value("SELECT last_value FROM #{seq}").to_i
  ActiveRecord::Base.connection.execute("SELECT setval('#{seq}', #{[cur, floor].max})")
end

mint = lambda do |dk, sc, **over|
  Canvas::Security.create_jwt({ iss: Canvas::Security.config["lti_iss"], sub: dk.global_id,
                                aud: "http://www.example.com/login/oauth2/token",
                                iat: now, exp: now + 3600, jti: SecureRandom.uuid,
                                scopes: sc.join(" ") }.merge(over).compact)
end

registration = lambda do |account, name, admin, privacy|
  config = { title: name, description: "B2A", target_link_uri: "http://b2a.example.com/launch",
             oidc_initiation_url: "http://b2a.example.com/login", public_jwk_url: "http://b2a.example.com/jwks",
             redirect_uris: ["http://b2a.example.com/launch"], scopes:, domain: "b2a.example.com", privacy_level: privacy,
             launch_settings: { text: "B2A" }, placements: [{ placement: "link_selection", message_type: "LtiResourceLinkRequest" }] }
  reg = Lti::CreateRegistrationService.call(account:, created_by: admin, registration_params: { name: },
                                            configuration_params: config, overlay_params: {},
                                            developer_key_params: { is_lti_key: true, public_jwk_url: "http://b2a.example.com/jwks", name:, scopes: })
  reg.deployments.first.context_controls.first.update!(available: true)
  Lti::AccountBindingService.call(account:, registration: reg, user: admin, workflow_state: :on)
  reg
end

out = {}
%w[rails rust].each do |side|
  course = Account.default.courses.create!(name: "B2A #{tag}", course_code: "B2A", workflow_state: "available")
  gc = course.group_categories.create!(name: "B2A Cat #{tag}")
  group = course.groups.create!(name: "B2A Group #{tag}", group_category: gc, workflow_state: "available")
  s1 = User.create!(name: "Grp Member1")
  s2 = User.create!(name: "Grp Leader2")
  s3 = User.create!(name: "Grp Inactive3")
  [s1, s2, s3].each { |u| course.enroll_student(u, enrollment_state: "active") }
  s1.communication_channels.create!(path: "grp1-#{side}-#{tag}@example.com", path_type: "email").confirm!
  group.add_user(s1)
  group.add_user(s2)
  group.update!(leader: s2)
  gm3 = group.group_memberships.create!(user: s3, workflow_state: "deleted")
  admin = User.create!(name: "B2A Admin")
  pub = registration.call(Account.default, "B2A pub #{tag}", admin, "public")
  anon = registration.call(Account.default, "B2A anon #{tag}", admin, "anonymous")
  locked = registration.call(Account.default, "B2A locked #{tag}", admin, "public")
  locked.update!(lock_deploying: true)
  other_acct = Account.create!(name: "B2A other #{tag}")
  other_reg = registration.call(other_acct, "B2A other #{tag}", admin, "public")
  # A plain 1.1 tool on Account.default to delete via DELETE /api/lti/accounts/:account_id/external_tools/:id
  del_tool = Account.default.context_external_tools.create!(
    name: "B2A Del #{tag}", consumer_key: "k-#{side}-#{tag}", shared_secret: "sec",
    url: "http://del.example.com/#{side}/#{tag}", workflow_state: "anonymous"
  )
  [course, group, Account.default, s1, s2, s3].each { |x| Lti::V1p1::Asset.opaque_identifier_for(x) }
  [s1, s2, s3].each { |u| u.update_root_account_ids; u.save! }
  h = {
    root: Account.default.id,
    acctx: Account.default.reload.lti_context_id,
    course: course.id,
    group: group.id,
    gctx: group.reload.lti_context_id,
    tool: pub.deployments.first.id,
    pub_reg: pub.id,
    pub_dk: pub.developer_key.id,
    anon_tool: anon.deployments.first.id,
    del_tool: del_tool.id,
    del_key: del_tool.consumer_key,
    del_url: del_tool.url,
    email1: "grp1-#{side}-#{tag}@example.com",
    locked_dk: locked.developer_key.global_id,
    other_dk: other_reg.developer_key.global_id,
    nrps: mint.call(pub.developer_key, [nrps]),
    nrps_anon: mint.call(anon.developer_key, [nrps]),
    eula: mint.call(pub.developer_key, [eula_dep]),
    eula_anon: mint.call(anon.developer_key, [eula_dep]),
    aet: mint.call(pub.developer_key, aet),
    aet_ro: mint.call(pub.developer_key, [TokenScopes::LTI_SHOW_ACCOUNT_EXTERNAL_TOOLS_SCOPE]),
    u1: s1.id, lti1: s1.reload.lti_id, opq1: s1.lti_context_id,
    u2: s2.id, lti2: s2.reload.lti_id, opq2: s2.lti_context_id,
    u3: s3.id, lti3: s3.reload.lti_id, opq3: s3.lti_context_id,
    gm3: gm3.id,
  }
  out[side] = h
end
puts JSON.generate(out)
