# grading-callbacks/ags_setup.rb with the tool assignment in a module (min_score 5)
# and a second module that needs it. Seeds canvas_test_$SLOT for gate 1 of the AGS writes. Per server: a
# registration from Lti::CreateRegistrationService (deployed, available and
# bound on in the default account), a course with two students, a published
# tool assignment (its coupled line item, a result), an unpublished one, an
# uncoupled extra line item, a student outside the course, and Advantage
# tokens as Lti::IMS::AuthorizationController mints them: every scope, read
# only, expired, and one for another root account's key.
require "json"
tag = SecureRandom.hex(4)
now = Time.now.to_i
mint = lambda do |dk, scopes, **over|
  Canvas::Security.create_jwt({ iss: Canvas::Security.config["lti_iss"], sub: dk.global_id, aud: "http://www.example.com/login/oauth2/token",
                                iat: now, exp: now + 3600, jti: SecureRandom.uuid, scopes: scopes.join(" ") }.merge(over).compact)
end
all = TokenScopes::LTI_AGS_SCOPES + [TokenScopes::LTI_NRPS_V2_SCOPE, TokenScopes::LTI_AGS_SHOW_PROGRESS_SCOPE]
ro = ["https://purl.imsglobal.org/spec/lti-ags/scope/lineitem.readonly", "https://purl.imsglobal.org/spec/lti-ags/scope/result.readonly"]
registration = lambda do |account, name, admin|
  config = { title: "AGS tool", description: "AGS", target_link_uri: "http://ags.example.com/launch",
             oidc_initiation_url: "http://ags.example.com/login", public_jwk_url: "http://ags.example.com/jwks",
             redirect_uris: ["http://ags.example.com/launch"], scopes: all, domain: "ags.example.com", privacy_level: "public",
             launch_settings: { text: "AGS" }, placements: [{ placement: "link_selection", message_type: "LtiResourceLinkRequest" }] }
  reg = Lti::CreateRegistrationService.call(account:, created_by: admin, registration_params: { name: },
                                            configuration_params: config, overlay_params: {},
                                            developer_key_params: { is_lti_key: true, public_jwk_url: "http://ags.example.com/jwks", name:, scopes: all })
  reg.deployments.first.context_controls.first.update!(available: true)
  Lti::AccountBindingService.call(account:, registration: reg, user: admin, workflow_state: :on)
  reg
end
out = {}
%w[rails rust].each do |side|
  course = Account.default.courses.create!(name: "AGS #{side} #{tag}", workflow_state: "available")
  students = (1..2).map { |i| User.create!(name: "AGS Student #{i}").tap { |u| course.enroll_student(u, enrollment_state: "active") } }
  stranger = User.create!(name: "AGS Stranger")
  teacher = User.create!(name: "AGS Teacher")
  course.enroll_teacher(teacher, enrollment_state: "active")
  admin = User.create!(name: "AGS Admin")
  reg = registration.call(Account.default, "AGS #{side} #{tag}", admin)
  dk = reg.developer_key
  tool = reg.deployments.first
  a = course.assignments.create!(title: "AGS a", points_possible: 10, submission_types: "external_tool",
                                 external_tool_tag_attributes: { url: tool.url, content: tool }, workflow_state: "published")
  li = a.line_items.first
  mod = course.context_modules.create!(name: "AGS mod")
  tag_a = mod.add_item(type: "assignment", id: a.id)
  mod.completion_requirements = [{ id: tag_a.id, type: "min_score", min_score: 5 }]
  mod.save!
  page = course.wiki_pages.create!(title: "AGS page", body: "x")
  mod2 = course.context_modules.create!(name: "AGS mod 2")
  mod2.add_item(type: "wiki_page", id: page.id)
  mod2.prerequisites = "module_#{mod.id}"
  mod2.save!
  sub = a.find_or_create_submission(students[0])
  result = Lti::Result.find_by(line_item: li, user: students[0]) ||
           Lti::Result.new(line_item: li, user: students[0], submission: sub, created_at: Time.zone.now, updated_at: Time.zone.now)
  fixed = Time.zone.parse("2026-12-01T12:00:00.123Z")
  result.update!(result_score: 7, result_maximum: 10, comment: "good", created_at: fixed, updated_at: fixed)
  extra = a.line_items.create!(label: "extra", score_maximum: 5, tag: "t1", resource_id: "r1", client_id: dk.global_id, coupled: false)
  xres = Lti::Result.create!(line_item: extra, user: students[1], result_score: 1, result_maximum: 5, created_at: 1.hour.ago, updated_at: 1.hour.ago)
  un = course.assignments.create!(title: "AGS unpublished", points_possible: 5, submission_types: "external_tool",
                                  external_tool_tag_attributes: { url: tool.url, content: tool }, workflow_state: "unpublished")
  other_root = Account.create!(name: "AGS other root #{side} #{tag}")
  other = registration.call(other_root, "AGS other #{side} #{tag}", admin)
  course.wiki
  out[side] = { wiki: course.wiki_id, mod: mod.id, mod2: mod2.id, tag_a: tag_a.id, xres: xres.id, res: result.id, unli: un.line_items.first.id, course: course.id, dk: dk.global_id, tool: tool.id, a: a.id, li: li.id, extra: extra.id,
                un: un.id, us: students[0].id, us2: students[1].id, stranger: stranger.id,
                teacher: teacher.id, sub2: a.find_or_create_submission(students[1]).id, enr: students[0].enrollments.first.id, enr2: students[1].enrollments.first.id,
                tenr: teacher.enrollments.first.id, sub: sub.id, group: a.assignment_group_id,
                lti: students[0].lti_id, lti2: students[1].lti_id, lti_stranger: stranger.lti_id, rl: li.resource_link.resource_link_uuid,
                tok: mint.call(dk, all), ro: mint.call(dk, ro), expired: mint.call(dk, all, iat: now - 7200, exp: now - 3600),
                acct: mint.call(other.developer_key, all), aud: mint.call(dk, all, aud: "https://wont/match"),
                badsig: JSON::JWT.new({ iss: Canvas::Security.config["lti_iss"], sub: dk.global_id, aud: "http://www.example.com/login/oauth2/token",
                                        iat: now, exp: now + 3600, jti: SecureRandom.uuid, scopes: all.join(" ") }).sign("not the key" * 4, :HS256).to_s }
end
puts JSON.generate(out)
