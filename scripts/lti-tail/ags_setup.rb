# Seeds canvas_test_$SLOT for gate 1 of the LTI Advantage services (AGS line
# items): per server, a registration from Lti::CreateRegistrationService
# (deployed and available in the default account, bound on), a course, an
# assignment launching its tool (so it has a line item),
# a result, an extra line item with a tag, and Advantage access tokens as
# Lti::IMS::AuthorizationController mints them: valid, read-only scope,
# expired, wrong audience, missing claims, and for an inactive key.
require "json"
tag = SecureRandom.hex(4)
now = Time.now.to_i
mint = lambda do |dk, scopes, **over|
  Canvas::Security.create_jwt({ iss: Canvas::Security.config["lti_iss"], sub: dk.global_id, aud: "http://www.example.com/login/oauth2/token",
                                iat: now, exp: now + 3600, jti: SecureRandom.uuid, scopes: scopes.join(" ") }.merge(over).compact)
end
all = TokenScopes::LTI_AGS_SCOPES
ro = ["https://purl.imsglobal.org/spec/lti-ags/scope/lineitem.readonly"]
out = {}
%w[rails rust].each do |side|
  course = Account.default.courses.create!(name: "AGS #{side} #{tag}", workflow_state: "available")
  student = User.create!(name: "AGS Student")
  course.enroll_student(student, enrollment_state: "active")
  admin = User.create!(name: "AGS Admin")
  config = { title: "AGS tool", description: "AGS", target_link_uri: "http://ags.example.com/launch",
             oidc_initiation_url: "http://ags.example.com/login", public_jwk_url: "http://ags.example.com/jwks",
             redirect_uris: ["http://ags.example.com/launch"], scopes: all, domain: "ags.example.com", privacy_level: "anonymous",
             launch_settings: { text: "AGS" }, placements: [{ placement: "link_selection", message_type: "LtiResourceLinkRequest" }] }
  reg = Lti::CreateRegistrationService.call(account: Account.default, created_by: admin,
                                            registration_params: { name: "AGS #{side} #{tag}" }, configuration_params: config, overlay_params: {},
                                            developer_key_params: { is_lti_key: true, public_jwk_url: "http://ags.example.com/jwks", name: "AGS #{side}", scopes: all })
  reg.deployments.first.context_controls.first.update!(available: true)
  Lti::AccountBindingService.call(account: Account.default, registration: reg, user: admin, workflow_state: :on)
  dk = reg.developer_key
  tool = reg.deployments.first
  a = course.assignments.create!(title: "AGS a", points_possible: 10, submission_types: "external_tool",
                                 external_tool_tag_attributes: { url: tool.url, content: tool }, workflow_state: "published")
  li = a.line_items.first
  sub = a.find_or_create_submission(student)
  result = Lti::Result.find_by(line_item: li, user: student) ||
           Lti::Result.new(line_item: li, user: student, submission: sub, created_at: Time.zone.now, updated_at: Time.zone.now)
  result.update!(result_score: 7, result_maximum: 10, comment: "good", extensions: { "https://canvas.instructure.com/lti/submission" => { "x" => 1 } })
  extra = a.line_items.create!(label: "extra", score_maximum: 5, tag: "t1", resource_id: "r1", client_id: dk.global_id, coupled: false)
  off = DeveloperKey.create!(account: Account.default, is_lti_key: true, public_jwk_url: "http://ags.example.com/jwks", scopes: all, name: "AGS off #{side}")
  out[side] = { course: course.id, dk: dk.global_id, tool: tool.id, a: a.id, li: li.id, extra: extra.id, us: student.id, res: result.id,
                tok: mint.call(dk, all), ro: mint.call(dk, ro), expired: mint.call(dk, all, iat: now - 7200, exp: now - 3600),
                aud: mint.call(dk, all, aud: "https://wont/match"), noiss: mint.call(dk, all, iss: nil),
                off: mint.call(off, all) }
end
puts JSON.generate(out)
