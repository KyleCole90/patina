# Gate 1 (lti-b): lti-tail/dl_setup.rb with AGS and NRPS scopes on the key,
# so the launch carries those service claims.
# Seeds canvas_test_$SLOT for gate 1 of the LTI 1.3 deep linking
# resource_selection launch (ActivityAssetProcessor with secure_params), as
# platform_notification_service_spec builds it: per server, a registration
# from Lti::CreateRegistrationService (the lti_registration_with_tool
# factory's configuration) deployed in the default account, a course, a
# teacher, and an assignment.
require "json"
tag = SecureRandom.hex(4)
config = {
  title: "LTI 1.3 Tool", description: "1.3 Tool", target_link_uri: "http://lti13testtool.docker/blti_launch",
  custom_fields: { has_expansion: "$Canvas.user.id", no_expansion: "foo" },
  public_jwk_url: "http://www.example.com/test/mock_lti/jwks", oidc_initiation_url: "http://www.example.com/test/mock_lti/login",
  oidc_initiation_urls: { "us-east-1": "http://example.com" }, redirect_uris: ["http://www.example.com/test/mock_lti/ui"],
  scopes: ["https://purl.imsglobal.org/spec/lti/scope/noticehandlers", "https://purl.imsglobal.org/spec/lti-ags/scope/score", "https://purl.imsglobal.org/spec/lti-ags/scope/lineitem", "https://purl.imsglobal.org/spec/lti-nrps/scope/contextmembership.readonly"], domain: "www.example.com", tool_id: "LTI 1.3 Test Tool",
  privacy_level: "public",
  launch_settings: { icon_url: "https://static.thenounproject.com/png/131630-200.png", selection_height: 500, selection_width: 500,
                     text: "LTI 1.3 Test Tool Extension text" },
  placements: [{ placement: "ActivityAssetProcessor", message_type: "LtiDeepLinkingRequest" }]
}.with_indifferent_access
out = {}
%w[rails rust].each do |side|
  root = Account.default
  teacher = User.create!(name: "Dl Teacher")
  teacher.pseudonyms.create!(unique_id: "dl_t_#{side}_#{tag}@example.com", account: root)
  admin = User.create!(name: "A User")
  root.account_users.create!(user: admin)
  course = root.courses.create!(name: "DL #{tag}", course_code: "DL-#{tag}", workflow_state: "available")
  course.enroll_teacher(teacher, enrollment_state: "active")
  student = User.create!(name: "Dl Student")
  student.pseudonyms.create!(unique_id: "dl_s_#{side}_#{tag}@example.com", account: root)
  course.enroll_student(student, enrollment_state: "active")
  outsider = User.create!(name: "Dl Outsider")
  outsider.pseudonyms.create!(unique_id: "dl_o_#{side}_#{tag}@example.com", account: root)
  registration = Lti::CreateRegistrationService.call(
    account: root, created_by: admin,
    registration_params: { name: "Test Registration", admin_nickname: "Test Admin", description: "A test LTI registration", vendor: "Test Vendor", lock_deploying: false },
    configuration_params: config, overlay_params: {},
    developer_key_params: { is_lti_key: true, public_jwk_url: "http://example.com/jwks", name: "A Random Dev Key", email: "test@example.com",
                            scopes: ["https://purl.imsglobal.org/spec/lti/scope/noticehandlers", "https://purl.imsglobal.org/spec/lti-ags/scope/score", "https://purl.imsglobal.org/spec/lti-ags/scope/lineitem", "https://purl.imsglobal.org/spec/lti-nrps/scope/contextmembership.readonly"] }
  )
  registration.deployments.first.context_controls.first.update!(available: true)
  Lti::AccountBindingService.call(account: root, registration:, user: teacher, workflow_state: :on)
  tool = registration.deployments.first
  a = course.assignments.create!(title: "DL asg", submission_types: "online_text_entry", workflow_state: "published")
  out[side] = { lc: a.lti_context_id, root: root.id, course: course.id, tool: tool.id, key: registration.developer_key.global_id, t: teacher.pseudonyms.first.id,
                ut: teacher.id, s: student.pseudonyms.first.id, us: student.id, o: outsider.pseudonyms.first.id, uo: outsider.id, a: a.id, reg: registration.id,
                sp_new: Canvas::Security.create_jwt({ lti_assignment_id: SecureRandom.uuid }),
                sp_existing: Canvas::Security.create_jwt({ lti_assignment_id: a.lti_context_id }) }
end
puts JSON.generate(out)
